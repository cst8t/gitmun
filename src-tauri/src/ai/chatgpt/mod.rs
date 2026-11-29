mod oauth;
mod storage;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::Client;
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use super::AiError;
use storage::Storage;

pub(super) const ISSUER: &str = "https://auth.openai.com";
pub(super) const RESOURCE: &str = "https://api.openai.com/v1";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatGptAccountView {
    pub id: String,
    pub label: String,
    pub email: Option<String>,
    pub signed_in: bool,
    pub plan_enabled: bool,
    pub plan_notice_acknowledged: bool,
}

pub(crate) struct ChatGptAccounts {
    storage: Arc<Storage>,
    /// Cached model catalogues keyed by account, filled only by explicit discovery
    /// and dropped on sign-out. In-memory only: a restart re-fetches `/v1/models`,
    /// so a stale entry can never outlive the process that observed it.
    catalogues: Arc<std::sync::Mutex<HashMap<String, Vec<String>>>>,
}

impl ChatGptAccounts {
    pub fn new(directory: PathBuf) -> Self {
        Self {
            storage: Arc::new(Storage::new(directory)),
            catalogues: Arc::new(std::sync::Mutex::new(HashMap::new())),
        }
    }

    pub(crate) fn cache_catalogue(&self, account_id: &str, models: Vec<String>) {
        let mut catalogues = self
            .catalogues
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        catalogues.insert(account_id.to_string(), models);
    }

    pub(crate) fn cached_catalogue(&self, account_id: &str) -> Option<Vec<String>> {
        let catalogues = self
            .catalogues
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        catalogues.get(account_id).cloned()
    }

    pub(crate) fn forget_catalogue(&self, account_id: &str) {
        let mut catalogues = self
            .catalogues
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        catalogues.remove(account_id);
    }

    pub async fn accounts(&self) -> Result<Vec<ChatGptAccountView>, AiError> {
        let storage = self.storage.clone();
        blocking(move || {
            let guard = storage.lock()?;
            let views = storage
                .registry()?
                .accounts
                .iter()
                .map(|account| storage.view(account))
                .collect();
            drop(guard);
            views
        })
        .await
    }

    pub async fn session_revision(&self, account_id: &str) -> Result<u64, AiError> {
        let storage = self.storage.clone();
        let account_id = account_id.to_string();
        blocking(move || {
            let registry = storage.registry()?;
            let account = registry
                .accounts
                .iter()
                .find(|account| account.id == account_id)
                .ok_or_else(|| AiError::new("chatGptSignInRequired"))?;
            if !account.signed_in {
                return Err(AiError::new("chatGptSignInRequired"));
            }
            Ok(account.session_revision)
        })
        .await
    }

    pub async fn access_token(&self, client: &Client, account_id: &str) -> Result<String, AiError> {
        let accounts = Self {
            storage: self.storage.clone(),
            catalogues: self.catalogues.clone(),
        };
        let client = client.clone();
        let id = account_id.to_string();
        // Finish rotating-token persistence even when the requesting operation is cancelled.
        tauri::async_runtime::spawn(async move { accounts.access_token_inner(&client, &id).await })
            .await
            .map_err(|_| AiError::new("chatGptStorageFailed"))?
    }

    async fn access_token_inner(
        &self,
        client: &Client,
        account_id: &str,
    ) -> Result<String, AiError> {
        let storage = self.storage.clone();
        let account_id = account_id.to_string();
        let lookup_id = account_id.clone();
        let (registration, tokens) = blocking(move || {
            let guard = storage.lock()?;
            let registry = storage.registry()?;
            let registration = registry
                .accounts
                .iter()
                .find(|account| account.id == lookup_id && account.signed_in)
                .cloned()
                .ok_or_else(|| AiError::new("chatGptSignInRequired"))?;
            let tokens = storage
                .tokens(&lookup_id)?
                .ok_or_else(|| AiError::new("chatGptSignInRequired"))?;
            drop(guard);
            Ok((registration, tokens))
        })
        .await?;
        if !tokens.plan_enabled() {
            return Err(AiError::new("chatGptPlanDisabled"));
        }
        if tokens.expires_at > now().saturating_add(60)
            || tokens
                .earliest_refresh_at
                .is_some_and(|earliest| earliest > now() && tokens.expires_at > now())
        {
            return Ok(tokens.access_token);
        }
        let renewed = if let Some(refresh_token) = tokens.refresh_token.as_deref() {
            oauth::refresh(client, &registration.client_id, refresh_token, &tokens).await
        } else {
            Err(AiError::new("chatGptSignInRequired"))
        };
        let storage = self.storage.clone();
        let id = registration.id.clone();
        match renewed {
            Ok(renewed) => {
                let token = renewed.access_token.clone();
                let enabled = renewed.plan_enabled();
                blocking(move || {
                    let guard = storage.lock()?;
                    let result = storage.save_tokens(&id, &renewed);
                    drop(guard);
                    result
                })
                .await?;
                if !enabled {
                    return Err(AiError::new("chatGptPlanDisabled"));
                }
                Ok(token)
            }
            Err(error) if error.code == "chatGptSignInRequired" => {
                blocking(move || {
                    let guard = storage.lock()?;
                    let mut registry = storage.registry()?;
                    if let Some(account) = registry
                        .accounts
                        .iter_mut()
                        .find(|account| account.id == id)
                    {
                        account.signed_in = false;
                        account.session_revision = account.session_revision.saturating_add(1);
                    }
                    let result = storage
                        .save_registry(&registry)
                        .and_then(|()| storage.clear_tokens(&id));
                    drop(guard);
                    result
                })
                .await?;
                self.forget_catalogue(&account_id);
                Err(error)
            }
            Err(error) => Err(error),
        }
    }

    pub async fn connect(
        &self,
        client: &Client,
        app: &tauri::AppHandle,
        account_id: Option<&str>,
        reconsent: bool,
        callback_message: String,
        cancellation: CancellationToken,
    ) -> Result<ChatGptAccountView, AiError> {
        let storage = self.storage.clone();
        let id = account_id.map(str::to_string);
        let (host_id, returning, tokens) = blocking(move || {
            let guard = storage.lock()?;
            let mut registry = storage.registry()?;
            if registry.host_id.is_empty() {
                registry.host_id = host_id()?;
                storage.save_registry(&registry)?;
            }
            let returning = id
                .as_ref()
                .map(|id| {
                    registry
                        .accounts
                        .iter()
                        .find(|account| &account.id == id)
                        .cloned()
                        .ok_or_else(|| AiError::new("chatGptSignInRequired"))
                })
                .transpose()?;
            let tokens = returning
                .as_ref()
                .map(|account| storage.tokens(&account.id))
                .transpose()?
                .flatten();
            drop(guard);
            Ok((registry.host_id, returning, tokens))
        })
        .await?;
        let result = oauth::authorise(
            client,
            app,
            &host_id,
            returning.as_ref(),
            tokens.as_ref(),
            reconsent,
            callback_message,
            cancellation.clone(),
        )
        .await?;
        if cancellation.is_cancelled() {
            return Err(AiError::new("operationCancelled"));
        }
        let storage = self.storage.clone();
        blocking(move || {
            let guard = storage.lock()?;
            let mut registry = storage.registry()?;
            if cancellation.is_cancelled() {
                return Err(AiError::new("operationCancelled"));
            }
            let mut registration = result.registration;
            if let Some(previous) = returning {
                let current = registry
                    .accounts
                    .iter()
                    .find(|account| account.id == previous.id)
                    .ok_or_else(|| AiError::new("chatGptSignInRequired"))?;
                if current.session_revision != previous.session_revision {
                    return Err(AiError::new("operationCancelled"));
                }
                registration.plan_notice_acknowledged = current.plan_notice_acknowledged;
            }
            if let Some(current) = registry
                .accounts
                .iter_mut()
                .find(|account| account.id == registration.id)
            {
                registration.session_revision = current.session_revision.saturating_add(1);
                registration.plan_notice_acknowledged = current.plan_notice_acknowledged;
                *current = registration.clone();
            } else {
                registry.accounts.push(registration.clone());
            }
            storage.save_tokens(&registration.id, &result.tokens)?;
            storage.save_registry(&registry)?;
            let view = storage.view(&registration);
            drop(guard);
            view
        })
        .await
    }

    pub async fn sign_out(&self, client: &Client, account_id: &str) -> Result<bool, AiError> {
        let storage = self.storage.clone();
        let id = account_id.to_string();
        let (registration, tokens) = blocking(move || {
            let guard = storage.lock()?;
            let mut registry = storage.registry()?;
            let registration = registry
                .accounts
                .iter_mut()
                .find(|account| account.id == id)
                .ok_or_else(|| AiError::new("chatGptSignInRequired"))?;
            let tokens = storage.tokens(&id);
            registration.signed_in = false;
            registration.session_revision = registration.session_revision.saturating_add(1);
            let registration = registration.clone();
            let result = storage.save_registry(&registry);
            drop(guard);
            result.map(|()| (registration, tokens))
        })
        .await?;
        let confirmed = match tokens {
            Ok(Some(tokens)) => match tokens.refresh_token {
                Some(refresh_token) => {
                    oauth::revoke(client, &registration.client_id, &refresh_token)
                        .await
                        .unwrap_or(false)
                }
                None => false,
            },
            Ok(None) => false,
            Err(error) => {
                drop(error);
                false
            }
        };
        let storage = self.storage.clone();
        let id = registration.id.clone();
        blocking(move || {
            let guard = storage.lock()?;
            let result = storage.clear_tokens(&id);
            drop(guard);
            result
        })
        .await?;
        self.forget_catalogue(account_id);
        Ok(confirmed)
    }

    pub async fn acknowledge_plan(&self, account_id: &str) -> Result<(), AiError> {
        let storage = self.storage.clone();
        let id = account_id.to_string();
        blocking(move || {
            let guard = storage.lock()?;
            let mut registry = storage.registry()?;
            let account = registry
                .accounts
                .iter_mut()
                .find(|account| account.id == id)
                .ok_or_else(|| AiError::new("chatGptSignInRequired"))?;
            account.plan_notice_acknowledged = true;
            let result = storage.save_registry(&registry);
            drop(guard);
            result
        })
        .await
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, AiError> + Send + 'static,
) -> Result<T, AiError> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|_| AiError::new("chatGptStorageFailed"))?
}

pub(super) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn host_id() -> Result<String, AiError> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| AiError::new("chatGptStorageFailed"))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex = bytes
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok(format!(
        "urn:uuid:{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use storage::{Registration, Registry, Tokens};

    #[tokio::test]
    async fn accounts_with_the_same_email_remain_separate_and_sign_out_invalidates_requests() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(Storage::with_test_key(directory.path().into()));
        let initial_storage = storage.clone();
        blocking(move || {
            let guard = initial_storage.lock()?;
            let accounts = ["one", "two"]
                .into_iter()
                .map(|id| Registration {
                    id: id.into(),
                    label: format!("Account {id}"),
                    email: Some("same@example.test".into()),
                    issuer: ISSUER.into(),
                    subject: "subject".into(),
                    client_id: format!("client-{id}"),
                    plan_notice_acknowledged: false,
                    signed_in: true,
                    session_revision: 1,
                })
                .collect();
            initial_storage.save_registry(&Registry {
                host_id: "urn:uuid:saved-host".into(),
                accounts,
            })?;
            for id in ["one", "two"] {
                initial_storage.save_tokens(
                    id,
                    &Tokens {
                        access_token: format!("access-{id}"),
                        refresh_token: None,
                        id_token: None,
                        scopes: "chatgpt.tokens.use.direct".into(),
                        expires_at: now() + 3600,
                        earliest_refresh_at: None,
                    },
                )?;
            }
            drop(guard);
            Ok(())
        })
        .await
        .unwrap();
        let accounts = ChatGptAccounts {
            storage,
            catalogues: Arc::new(std::sync::Mutex::new(HashMap::new())),
        };
        let client = Client::new();
        assert_eq!(accounts.accounts().await.unwrap().len(), 2);
        assert_eq!(
            accounts.access_token(&client, "one").await.unwrap(),
            "access-one"
        );
        let revision = accounts.session_revision("one").await.unwrap();
        accounts.acknowledge_plan("one").await.unwrap();
        assert!(!accounts.sign_out(&client, "one").await.unwrap());
        assert!(accounts.session_revision("one").await.is_err());
        assert_eq!(
            accounts
                .access_token(&client, "one")
                .await
                .unwrap_err()
                .code,
            "chatGptSignInRequired"
        );
        assert_eq!(
            accounts.access_token(&client, "two").await.unwrap(),
            "access-two"
        );
        let views = accounts.accounts().await.unwrap();
        assert!(!views[0].signed_in);
        assert!(views[0].plan_notice_acknowledged);
        assert!(views[1].signed_in);
        assert!(!views[1].plan_notice_acknowledged);
        let registry = accounts.storage.registry().unwrap();
        assert!(registry.accounts[0].session_revision > revision);
        assert_eq!(registry.host_id, "urn:uuid:saved-host");
    }

    #[tokio::test]
    async fn expired_nonrenewable_tokens_are_cleared_without_losing_the_registration() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Arc::new(Storage::with_test_key(directory.path().into()));
        let prepared = storage.clone();
        blocking(move || {
            let guard = prepared.lock()?;
            prepared.save_registry(&Registry {
                host_id: "host".into(),
                accounts: vec![Registration {
                    id: "account".into(),
                    label: "Account".into(),
                    email: None,
                    issuer: ISSUER.into(),
                    subject: "subject".into(),
                    client_id: "client".into(),
                    plan_notice_acknowledged: false,
                    signed_in: true,
                    session_revision: 1,
                }],
            })?;
            prepared.save_tokens(
                "account",
                &Tokens {
                    access_token: "expired".into(),
                    refresh_token: None,
                    id_token: None,
                    scopes: "chatgpt.tokens.use.direct".into(),
                    expires_at: 1,
                    earliest_refresh_at: None,
                },
            )?;
            drop(guard);
            Ok(())
        })
        .await
        .unwrap();
        let accounts = ChatGptAccounts {
            storage,
            catalogues: Arc::new(std::sync::Mutex::new(HashMap::new())),
        };
        assert_eq!(
            accounts
                .access_token(&Client::new(), "account")
                .await
                .unwrap_err()
                .code,
            "chatGptSignInRequired"
        );
        let views = accounts.accounts().await.unwrap();
        assert_eq!(views.len(), 1);
        assert!(!views[0].signed_in);
    }
}
