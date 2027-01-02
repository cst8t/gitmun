use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::{Duration, Instant};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, DecodingKey, Validation, decode, decode_header, jwk::JwkSet};
use reqwest::Client;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tauri_plugin_opener::OpenerExt;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::{
    AiError, ISSUER, RESOURCE, now,
    storage::{Registration, Tokens},
};

const AUTHORISE: &str = "https://auth.openai.com/api/accounts/authorize";
const TOKEN: &str = "https://auth.openai.com/api/accounts/oauth/token";
const SCOPES: &str =
    "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct";
const DYNAMIC_CLIENT: &str = "dynamic_agent_client";
const MAX_AUTH_BYTES: usize = 64 * 1024;

pub(super) struct Authorised {
    pub registration: Registration,
    pub tokens: Tokens,
}

#[derive(Deserialize)]
struct Discovery {
    issuer: String,
    jwks_uri: String,
    revocation_endpoint: Option<String>,
}

#[derive(Deserialize)]
struct Identity {
    iat: u64,
    aud: serde_json::Value,
    azp: Option<String>,
    sub: String,
    nonce: String,
    email: Option<String>,
}

#[derive(Deserialize)]
struct TokenResponse {
    #[serde(default)]
    access_token: String,
    refresh_token: Option<String>,
    id_token: Option<String>,
    #[serde(default)]
    token_type: String,
    #[serde(default)]
    expires_in: u64,
    scope: Option<String>,
    earliest_refresh_at: Option<u64>,
}

struct Attempt {
    state: String,
    nonce: String,
    verifier: String,
    redirect: String,
    client_id: String,
}

fn random_value() -> Result<String, AiError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| AiError::new("chatGptOAuthFailed"))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn authorisation_url(
    attempt: &Attempt,
    host: &str,
    returning: Option<&Registration>,
    tokens: Option<&Tokens>,
    reconsent: bool,
) -> Result<Url, AiError> {
    let mut url = Url::parse(AUTHORISE).map_err(|_| AiError::new("chatGptOAuthFailed"))?;
    url.query_pairs_mut()
        .append_pair("client_id", &attempt.client_id)
        .append_pair("ext_agent_host_id", host)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", &attempt.redirect)
        .append_pair("scope", SCOPES)
        .append_pair("resource", RESOURCE)
        .append_pair("state", &attempt.state)
        .append_pair("nonce", &attempt.nonce)
        .append_pair("code_challenge_method", "S256")
        .append_pair(
            "code_challenge",
            &URL_SAFE_NO_PAD.encode(Sha256::digest(attempt.verifier.as_bytes())),
        );
    if attempt.client_id == DYNAMIC_CLIENT {
        url.query_pairs_mut()
            .append_pair("agent_name_hint", "Gitmun");
    }
    if let Some(token) = tokens.and_then(|tokens| tokens.id_token.as_deref()) {
        url.query_pairs_mut().append_pair("id_token_hint", token);
    }
    if let Some(email) = returning.and_then(|account| account.email.as_deref()) {
        url.query_pairs_mut().append_pair("login_hint", email);
    }
    if reconsent {
        url.query_pairs_mut().append_pair("prompt", "consent");
    }
    Ok(url)
}

pub(super) async fn authorise(
    client: &Client,
    app: &tauri::AppHandle,
    host: &str,
    returning: Option<&Registration>,
    tokens: Option<&Tokens>,
    reconsent: bool,
    callback_message: String,
    cancellation: CancellationToken,
) -> Result<Authorised, AiError> {
    if callback_message.trim().is_empty() || callback_message.len() > 1024 {
        return Err(AiError::new("chatGptOAuthFailed"));
    }
    let mut registered_client = returning
        .map(|account| account.client_id.clone())
        .unwrap_or_else(|| DYNAMIC_CLIENT.to_string());
    for exchange_attempt in 0..2 {
        let listener =
            TcpListener::bind(("127.0.0.1", 0)).map_err(|_| AiError::new("chatGptOAuthFailed"))?;
        listener
            .set_nonblocking(true)
            .map_err(|_| AiError::new("chatGptOAuthFailed"))?;
        let port = listener
            .local_addr()
            .map_err(|_| AiError::new("chatGptOAuthFailed"))?
            .port();
        let attempt = Attempt {
            state: random_value()?,
            nonce: random_value()?,
            verifier: random_value()?,
            redirect: format!("http://127.0.0.1:{port}/auth/callback"),
            client_id: registered_client.clone(),
        };
        let url = authorisation_url(&attempt, host, returning, tokens, reconsent)?;
        app.opener()
            .open_url(url.as_str(), None::<&str>)
            .map_err(|_| AiError::new("chatGptOAuthFailed"))?;
        let expected_state = attempt.state.clone();
        let expected_client = attempt.client_id.clone();
        let callback_cancellation = cancellation.clone();
        let message = callback_message.clone();
        let (code, client_id) = super::blocking(move || {
            wait_for_callback(
                listener,
                &expected_state,
                &expected_client,
                &message,
                &callback_cancellation,
            )
        })
        .await?;
        if cancellation.is_cancelled() {
            return Err(AiError::new("operationCancelled"));
        }
        let form = [
            ("grant_type", "authorization_code"),
            ("client_id", &client_id),
            ("code", &code),
            ("code_verifier", &attempt.verifier),
            ("redirect_uri", &attempt.redirect),
            ("resource", RESOURCE),
        ];
        let exchange = token_request(client, TOKEN, &form);
        let response = tokio::select! {
            response = exchange => match response {
                Ok(response) => response,
                Err(error) if error.code == "chatGptSignInRequired" && exchange_attempt == 0 => {
                    registered_client = client_id;
                    continue;
                }
                Err(error) => return Err(error),
            },
            _ = cancellation.cancelled() => return Err(AiError::new("operationCancelled")),
        };
        let id_token = response
            .id_token
            .as_deref()
            .ok_or_else(|| AiError::new("chatGptIdentityInvalid"))?;
        let identity = verify_identity(client, id_token, &client_id, &attempt.nonce).await?;
        if returning.is_some_and(|account| {
            account.subject != identity.sub
                || account.issuer != ISSUER
                || account.client_id != client_id
        }) {
            return Err(AiError::new("chatGptIdentityInvalid"));
        }
        let id = format!(
            "{:x}",
            Sha256::digest(format!("{ISSUER}\n{}\n{client_id}", identity.sub))
        );
        let display = identity.email.as_deref().unwrap_or("ChatGPT");
        let registration = Registration {
            label: format!("{display} ({})", &id[..8]),
            id,
            email: identity.email,
            issuer: ISSUER.to_string(),
            subject: identity.sub,
            client_id,
            plan_notice_acknowledged: false,
            signed_in: true,
            session_revision: 1,
        };
        return Ok(Authorised {
            registration,
            tokens: into_tokens(response, None)?,
        });
    }
    Err(AiError::new("chatGptOAuthFailed"))
}

fn parse_callback(
    target: &str,
    state: &str,
    expected_client: &str,
) -> Result<(String, String), AiError> {
    let invalid = || AiError::new("chatGptInvalidCallback");
    if !target.starts_with("/auth/callback?") || target.len() > 16 * 1024 {
        return Err(invalid());
    }
    let url = Url::parse(&format!("http://127.0.0.1{target}")).map_err(|_| invalid())?;
    if url.path() != "/auth/callback" || url.fragment().is_some() {
        return Err(invalid());
    }
    let field = |name: &str| -> Result<Option<String>, AiError> {
        let values = url
            .query_pairs()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
            .collect::<Vec<_>>();
        if values.len() > 1 {
            return Err(invalid());
        }
        Ok(values.into_iter().next())
    };
    if field("state")?.as_deref() != Some(state) {
        return Err(invalid());
    }
    if let Some(error) = field("error")? {
        return Err(AiError::new(if error == "access_denied" {
            "chatGptOAuthDenied"
        } else {
            "chatGptOAuthFailed"
        }));
    }
    let code = field("code")?
        .filter(|code| {
            !code.is_empty() && code.len() <= 4096 && !code.chars().any(char::is_control)
        })
        .ok_or_else(invalid)?;
    let client_id = field("client_id")?;
    let client_id = if expected_client == DYNAMIC_CLIENT {
        client_id
            .filter(|id| {
                !id.is_empty()
                    && id != DYNAMIC_CLIENT
                    && id.len() <= 256
                    && !id.chars().any(char::is_control)
            })
            .ok_or_else(invalid)?
    } else {
        if client_id.as_deref().is_some_and(|id| id != expected_client) {
            return Err(invalid());
        }
        expected_client.to_string()
    };
    Ok((code, client_id))
}

fn wait_for_callback(
    listener: TcpListener,
    state: &str,
    client: &str,
    message: &str,
    cancellation: &CancellationToken,
) -> Result<(String, String), AiError> {
    let deadline = Instant::now() + Duration::from_secs(600);
    while Instant::now() < deadline {
        if cancellation.is_cancelled() {
            return Err(AiError::new("operationCancelled"));
        }
        match listener.accept() {
            Ok((mut stream, address)) => {
                if !address.ip().is_loopback() {
                    continue;
                }
                stream
                    .set_read_timeout(Some(Duration::from_secs(1)))
                    .map_err(|_| AiError::new("chatGptInvalidCallback"))?;
                stream
                    .set_write_timeout(Some(Duration::from_secs(1)))
                    .map_err(|_| AiError::new("chatGptInvalidCallback"))?;
                let mut request = Vec::new();
                let mut buffer = [0u8; 1024];
                while request.len() <= 16 * 1024 {
                    match stream.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(count) => request.extend_from_slice(&buffer[..count]),
                    }
                    if request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                        break;
                    }
                }
                let target = std::str::from_utf8(&request)
                    .ok()
                    .and_then(|text| text.lines().next())
                    .and_then(|line| line.strip_prefix("GET "))
                    .and_then(|line| line.split_once(" HTTP/1."))
                    .map(|(target, _)| target);
                let Some(target) = target.filter(|target| target.starts_with("/auth/callback?"))
                else {
                    drop(stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    ));
                    continue;
                };
                let result = parse_callback(target, state, client);
                let status = if result.is_ok() {
                    "200 OK"
                } else {
                    "400 Bad Request"
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-store\r\nContent-Security-Policy: default-src 'none'\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{message}",
                    message.len()
                );
                drop(stream.write_all(response.as_bytes()));
                return result;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(25))
            }
            Err(_) => return Err(AiError::new("chatGptOAuthFailed")),
        }
    }
    Err(AiError::new("chatGptOAuthTimedOut"))
}

async fn json_response<T: serde::de::DeserializeOwned>(
    response: reqwest::Response,
) -> Result<T, AiError> {
    let (status, _, bytes) = crate::ai::api::read_response(response, MAX_AUTH_BYTES).await?;
    if !status.is_success() {
        return Err(AiError::new("chatGptUnavailable"));
    }
    serde_json::from_slice(&bytes).map_err(|_| AiError::new("chatGptOAuthFailed"))
}

async fn discovery(client: &Client) -> Result<Discovery, AiError> {
    let response = client
        .get(format!("{ISSUER}/.well-known/openid-configuration"))
        .send()
        .await
        .map_err(|_| AiError::new("chatGptUnavailable"))?;
    let discovery: Discovery = json_response(response).await?;
    if discovery.issuer != ISSUER || !official_auth_url(&discovery.jwks_uri) {
        return Err(AiError::new("chatGptIdentityInvalid"));
    }
    Ok(discovery)
}

fn official_auth_url(value: &str) -> bool {
    Url::parse(value).is_ok_and(|url| {
        url.origin().ascii_serialization() == ISSUER
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
    })
}

fn validate_identity(
    token: &str,
    jwks: &JwkSet,
    client_id: &str,
    nonce: &str,
) -> Result<Identity, AiError> {
    let invalid = || AiError::new("chatGptIdentityInvalid");
    let header = decode_header(token).map_err(|_| invalid())?;
    if !matches!(header.alg, Algorithm::RS256 | Algorithm::ES256) {
        return Err(invalid());
    }
    let key = jwks
        .find(header.kid.as_deref().ok_or_else(invalid)?)
        .ok_or_else(invalid)?;
    let key = DecodingKey::from_jwk(key).map_err(|_| invalid())?;
    let mut validation = Validation::new(header.alg);
    validation.set_issuer(&[ISSUER]);
    validation.set_audience(&[client_id]);
    validation.set_required_spec_claims(&["exp", "iat", "iss", "aud", "sub"]);
    validation.leeway = 5;
    validation.validate_nbf = true;
    let identity = decode::<Identity>(token, &key, &validation)
        .map_err(|_| invalid())?
        .claims;
    if identity.nonce != nonce
        || identity.sub.is_empty()
        || identity.iat > now().saturating_add(5)
        || identity
            .azp
            .as_deref()
            .is_some_and(|party| party != client_id)
        || (identity
            .aud
            .as_array()
            .is_some_and(|audiences| audiences.len() > 1)
            && identity.azp.as_deref() != Some(client_id))
    {
        return Err(invalid());
    }
    Ok(identity)
}

async fn verify_identity(
    client: &Client,
    token: &str,
    client_id: &str,
    nonce: &str,
) -> Result<Identity, AiError> {
    let discovery = discovery(client).await?;
    for attempt in 0..2 {
        let response = client
            .get(&discovery.jwks_uri)
            .send()
            .await
            .map_err(|_| AiError::new("chatGptUnavailable"))?;
        let jwks: JwkSet = json_response(response).await?;
        let header = decode_header(token).map_err(|_| AiError::new("chatGptIdentityInvalid"))?;
        if attempt == 0
            && header
                .kid
                .as_deref()
                .is_some_and(|kid| jwks.find(kid).is_none())
        {
            continue;
        }
        return validate_identity(token, &jwks, client_id, nonce);
    }
    Err(AiError::new("chatGptIdentityInvalid"))
}

async fn token_request(
    client: &Client,
    endpoint: &str,
    form: &[(&str, &str)],
) -> Result<TokenResponse, AiError> {
    let response = client
        .post(endpoint)
        .form(form)
        .send()
        .await
        .map_err(|_| AiError::new("chatGptUnavailable"))?;
    let (status, headers, bytes) = crate::ai::api::read_response(response, MAX_AUTH_BYTES).await?;
    if !status.is_success() {
        let value: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
        let code = value
            .get("error")
            .and_then(serde_json::Value::as_str)
            .or_else(|| {
                value
                    .pointer("/error/code")
                    .and_then(serde_json::Value::as_str)
            })
            .unwrap_or("");
        let terminal = matches!(
            code,
            "invalid_grant"
                | "invalid_refresh_token"
                | "token_expired"
                | "refresh_token_expired"
                | "refresh_token_invalidated"
                | "refresh_token_reused"
        );
        let request_id = headers
            .get("x-request-id")
            .and_then(|value| value.to_str().ok())
            .and_then(crate::ai::api::redacted_diagnostic_value)
            .unwrap_or_default();
        let safe_code = crate::ai::api::redacted_diagnostic_value(code).unwrap_or_default();
        return Err(AiError::with_detail(
            if terminal {
                "chatGptSignInRequired"
            } else if code == "invalid_client" {
                "chatGptConfigurationInvalid"
            } else {
                "chatGptUnavailable"
            },
            format!(
                "status={}; code={safe_code}; request={request_id}",
                status.as_u16()
            ),
        ));
    }
    serde_json::from_slice(&bytes).map_err(|_| AiError::new("chatGptOAuthFailed"))
}

fn into_tokens(response: TokenResponse, previous: Option<&Tokens>) -> Result<Tokens, AiError> {
    let identity_only = previous.is_none()
        && response.access_token.is_empty()
        && response.id_token.is_some()
        && !response
            .scope
            .as_deref()
            .unwrap_or_default()
            .split_whitespace()
            .any(|scope| scope == "chatgpt.tokens.use.direct");
    if !identity_only
        && (!response.token_type.eq_ignore_ascii_case("Bearer")
            || response.access_token.is_empty()
            || response.expires_in == 0)
    {
        return Err(AiError::new("chatGptOAuthFailed"));
    }
    Ok(Tokens {
        access_token: response.access_token,
        refresh_token: response
            .refresh_token
            .or_else(|| previous.and_then(|tokens| tokens.refresh_token.clone())),
        id_token: response
            .id_token
            .or_else(|| previous.and_then(|tokens| tokens.id_token.clone())),
        scopes: response
            .scope
            .or_else(|| previous.map(|tokens| tokens.scopes.clone()))
            .unwrap_or_default(),
        expires_at: now().saturating_add(response.expires_in),
        earliest_refresh_at: response.earliest_refresh_at,
    })
}

pub(super) async fn refresh(
    client: &Client,
    client_id: &str,
    refresh_token: &str,
    previous: &Tokens,
) -> Result<Tokens, AiError> {
    let response = token_request(
        client,
        TOKEN,
        &[
            ("grant_type", "refresh_token"),
            ("client_id", client_id),
            ("refresh_token", refresh_token),
            ("resource", RESOURCE),
        ],
    )
    .await?;
    if response.refresh_token.as_deref().is_none_or(str::is_empty) {
        return Err(AiError::new("chatGptOAuthFailed"));
    }
    into_tokens(response, Some(previous))
}

pub(super) async fn revoke(
    client: &Client,
    client_id: &str,
    refresh_token: &str,
) -> Result<bool, AiError> {
    let discovery = discovery(client).await?;
    let endpoint = discovery
        .revocation_endpoint
        .filter(|url| official_auth_url(url))
        .ok_or_else(|| AiError::new("chatGptOAuthFailed"))?;
    for attempt in 0..3 {
        let response = client
            .post(&endpoint)
            .timeout(Duration::from_secs(10))
            .form(&[
                ("token", refresh_token),
                ("token_type_hint", "refresh_token"),
                ("client_id", client_id),
            ])
            .send()
            .await;
        match response {
            Ok(response) if response.status() == reqwest::StatusCode::OK => return Ok(true),
            Ok(response) if !response.status().is_server_error() => return Ok(false),
            _ => {}
        }
        if attempt < 2 {
            tokio::time::sleep(Duration::from_millis(200 << attempt)).await;
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_only_sign_in_is_retained_without_enabling_inference() {
        let response = serde_json::from_value(serde_json::json!({"id_token":"validated-by-authorisation","scope":"openid profile email"})).unwrap();
        let tokens = into_tokens(response, None).unwrap();
        assert!(!tokens.plan_enabled());
        assert!(tokens.access_token.is_empty());
        assert!(tokens.id_token.is_some());
        let invalid = serde_json::from_value(serde_json::json!({"id_token":"validated-by-authorisation","scope":"chatgpt.tokens.use.direct"})).unwrap();
        assert!(into_tokens(invalid, None).is_err());
    }

    #[tokio::test]
    async fn token_exchange_is_form_encoded_and_rotation_replaces_the_complete_token_set() {
        let (endpoint, requests) = crate::ai::providers::test_helpers::mock_provider(vec![("200 OK", serde_json::json!({"access_token":"new-access","refresh_token":"new-refresh","token_type":"Bearer","expires_in":3600,"scope":"openid chatgpt.tokens.use.direct","earliest_refresh_at":now()+60}).to_string())]);
        let response = token_request(
            &Client::new(),
            &endpoint,
            &[
                ("grant_type", "refresh_token"),
                ("client_id", "oaiapp_saved"),
                ("refresh_token", "old-refresh"),
                ("resource", RESOURCE),
            ],
        )
        .await
        .unwrap();
        let previous = Tokens {
            access_token: "old-access".into(),
            refresh_token: Some("old-refresh".into()),
            id_token: Some("retained-id-token".into()),
            scopes: "old-scope".into(),
            expires_at: 1,
            earliest_refresh_at: None,
        };
        let renewed = into_tokens(response, Some(&previous)).unwrap();
        assert_eq!(renewed.access_token, "new-access");
        assert_eq!(renewed.refresh_token.as_deref(), Some("new-refresh"));
        assert_eq!(renewed.id_token.as_deref(), Some("retained-id-token"));
        assert!(renewed.plan_enabled());
        assert!(renewed.expires_at > now());
        let requests = requests.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(requests.len(), 1);
        let request = requests[0].to_ascii_lowercase();
        assert!(request.contains("content-type: application/x-www-form-urlencoded"));
        assert!(request.contains("client_id=oaiapp_saved"));
        assert!(request.contains("resource=https%3a%2f%2fapi.openai.com%2fv1"));
        assert!(!request.contains("client_secret"));
        assert!(!request.contains("scope="));
    }

    #[tokio::test]
    async fn terminal_refresh_errors_are_distinct_from_temporary_failures() {
        for (code, expected) in [
            ("invalid_grant", "chatGptSignInRequired"),
            ("refresh_token_reused", "chatGptSignInRequired"),
            ("invalid_client", "chatGptConfigurationInvalid"),
            ("temporarily_unavailable", "chatGptUnavailable"),
        ] {
            let (endpoint, requests) = crate::ai::providers::test_helpers::mock_provider(vec![(
                "400 Bad Request",
                serde_json::json!({"error":code,"error_description":"sensitive details"})
                    .to_string(),
            )]);
            let result = token_request(
                &Client::new(),
                &endpoint,
                &[("grant_type", "refresh_token")],
            )
            .await;
            let error = match result {
                Err(error) => error,
                Ok(response) => {
                    drop(response);
                    panic!("refresh unexpectedly succeeded");
                }
            };
            assert_eq!(error.code, expected);
            assert!(!error.detail.unwrap().contains("sensitive"));
            assert_eq!(
                requests.recv_timeout(Duration::from_secs(2)).unwrap().len(),
                1
            );
        }
    }

    #[test]
    fn callback_listener_cancellation_closes_the_attempt() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        let error = wait_for_callback(
            listener,
            "state",
            DYNAMIC_CLIENT,
            "Return to Gitmun.",
            &cancellation,
        )
        .unwrap_err();
        assert_eq!(error.code, "operationCancelled");
    }

    #[test]
    fn callback_rejects_missing_duplicate_or_mismatched_state_and_client() {
        for query in [
            "code=x&client_id=oaiapp_test",
            "code=x&state=wrong&client_id=oaiapp_test",
            "code=x&state=state&state=state&client_id=oaiapp_test",
            "code=x&state=state&client_id=dynamic_agent_client",
        ] {
            assert!(
                parse_callback(&format!("/auth/callback?{query}"), "state", DYNAMIC_CLIENT)
                    .is_err()
            );
        }
        assert!(
            parse_callback(
                "/auth/callback?state=state&code=x&client_id=oaiapp_other",
                "state",
                "oaiapp_saved"
            )
            .is_err()
        );
        let result =
            parse_callback("/auth/callback?state=state&code=x", "state", "oaiapp_saved").unwrap();
        assert_eq!(result.1, "oaiapp_saved");
    }

    #[test]
    fn callback_validates_state_before_permission_denial() {
        assert_eq!(
            parse_callback(
                "/auth/callback?state=wrong&error=access_denied",
                "state",
                DYNAMIC_CLIENT
            )
            .unwrap_err()
            .code,
            "chatGptInvalidCallback"
        );
        assert_eq!(
            parse_callback(
                "/auth/callback?state=state&error=access_denied",
                "state",
                DYNAMIC_CLIENT
            )
            .unwrap_err()
            .code,
            "chatGptOAuthDenied"
        );
    }

    #[test]
    fn initial_authorisation_has_complete_scope_and_pkce() {
        let attempt = Attempt {
            state: "state".into(),
            nonce: "nonce".into(),
            verifier: "verifier".into(),
            redirect: "http://127.0.0.1:12345/auth/callback".into(),
            client_id: DYNAMIC_CLIENT.into(),
        };
        let url = authorisation_url(&attempt, "urn:uuid:test", None, None, false).unwrap();
        let query = url
            .query_pairs()
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(query["scope"], SCOPES);
        assert_eq!(query["agent_name_hint"], "Gitmun");
        assert_eq!(query["resource"], RESOURCE);
        assert_eq!(query["nonce"], "nonce");
        assert!(!query.contains_key("prompt"));
        assert!(!query.contains_key("client_secret"));
    }

    #[test]
    fn identity_validation_rejects_wrong_claims_expiry_nonce_and_signatures() {
        const TEST_PRIVATE_KEY: &[u8] = b"-----BEGIN PRIVATE KEY-----
MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQgBCOcEA8SjlEWaRHd
1OkWTInCPNvsmerIChU3O85wk/+hRANCAASUsYVcsKUcDmlhEOOM84yOd7fVwnUN
IEaQMYUzAyadDD1ss6Yp6liVWdQdxQFoECcdsnzx2UcOPOph0HCQ5RQy
-----END PRIVATE KEY-----
";
        let key = jsonwebtoken::EncodingKey::from_ec_pem(TEST_PRIVATE_KEY).unwrap();
        let jwks: JwkSet = serde_json::from_value(serde_json::json!({"keys":[{"kty":"EC","crv":"P-256","kid":"test","alg":"ES256","use":"sig","x":"lLGFXLClHA5pYRDjjPOMjne31cJ1DSBGkDGFMwMmnQw","y":"PWyzpinqWJVZ1B3FAWgQJx2yfPHZRw486mHQcJDlFDI"}]})).unwrap();
        let mut header = jsonwebtoken::Header::new(Algorithm::ES256);
        header.kid = Some("test".into());
        let claims = serde_json::json!({"sub":"subject","nonce":"nonce","aud":["oaiapp_client"],"iss":ISSUER,"iat":now(),"exp":now()+3600});
        let token = jsonwebtoken::encode(&header, &claims, &key).unwrap();
        assert!(validate_identity(&token, &jwks, "oaiapp_client", "nonce").is_ok());
        assert!(validate_identity(&token, &jwks, "oaiapp_other", "nonce").is_err());
        assert!(validate_identity(&token, &jwks, "oaiapp_client", "wrong").is_err());
        for (field, value) in [
            ("iss", serde_json::json!("https://other.example")),
            ("exp", serde_json::json!(now() - 30)),
            ("sub", serde_json::json!("")),
        ] {
            let mut invalid = claims.clone();
            invalid[field] = value;
            let token = jsonwebtoken::encode(&header, &invalid, &key).unwrap();
            assert!(validate_identity(&token, &jwks, "oaiapp_client", "nonce").is_err());
        }
        for field in ["exp", "iat", "iss", "aud", "sub", "nonce"] {
            let mut invalid = claims.clone();
            invalid.as_object_mut().unwrap().remove(field);
            let token = jsonwebtoken::encode(&header, &invalid, &key).unwrap();
            assert!(validate_identity(&token, &jwks, "oaiapp_client", "nonce").is_err());
        }
        let (claims, signature) = token.rsplit_once('.').unwrap();
        let mut signature = URL_SAFE_NO_PAD.decode(signature).unwrap();
        signature[0] ^= 1;
        let tampered = format!("{claims}.{}", URL_SAFE_NO_PAD.encode(signature));
        assert!(validate_identity(&tampered, &jwks, "oaiapp_client", "nonce").is_err());
    }

    #[test]
    fn rs256_identity_tokens_are_verified() {
        const TEST_PRIVATE_KEY: &[u8] = b"-----BEGIN PRIVATE KEY-----
MIIEvQIBADANBgkqhkiG9w0BAQEFAASCBKcwggSjAgEAAoIBAQCeBudDOaETAKgP
76KSh5P+1fxZTZYkNsm/fhK2PSPZED7rddB1MuPYkn1EfnQq5krxqk8h+gYKKebh
HHQ1/CcFyTkTAXcOdBgXRSGN0I+4oY5bjzPCsrXmZqJ0TgN2Zl231pbww4PtI18o
HEmeDGWs9X1q853S6c912+4vN1TmIvIUFhGdyN8iwV0HSalr6PQ0s0GyzesJuVND
bR0isPKwZGO0TFMo4Cq6VoPXd/dYOh1kwYN8WUCOsccEvqtZEbWpc14h2Qf/wE5/
GPxtR4iKUWs6HkHIq7UuOYnvhBG2sAF8OXQHX1/aQbfxiHRDNZnsSJtoCACX37Cc
afvAa0xhAgMBAAECggEADaeFjIi6ewCbxPK9DqGx3ztgqFu8nSjxwj7TwZTjV9Jg
SWqe5j2NM+2mbshpY7qN37dKSqKGqpKnzSwu+2or+gNCz/pYrfJIkZwq08zhWj/1
Y8JqI8ja0EtufpOuF2ktcGDVnnyaVd9wTbAyCTrDf1Af8+GUccC7qRClkkVa696W
1J19OginI/jlC+EVFXd1xlRLWv60P3Dl7mY9g+xbGUr1VEWesmnhUqW1LOt8zAZZ
mway7EOLAvYAaYIQhfbgN+CbCTnHApOTDOJWDlrpezFaoz6wZs6tMolpvx7My0B7
tqz8SCe/KSwMGX44fn3TLSBcgU9HpeB6VgDRmY7ppQKBgQDTVJrasZ+6Oc4kZHIH
6FNCFJ79Qv+wPW+huBZ/klGGCRgtBOMBYcLk6cBEFeRLHnpYOPhDxQvFJVgZGOWW
343BjEtV3sbN31U8S4SNZD+p4IffSBAJVCIgq4/5tS79JteuPBc+5DnuC2LdqBQk
6CurBYVFzFkYvNSn2PzpHZXgBQKBgQC/bff47i2LRvU7bTV2ETIo/GVWyg9iuJ2s
MkKUvbXqxryyOjw8yeE8y2uo+49HHjMcnqJFVbNj8tONxzVKfyAxydLr3i0O+J7O
O8pHYSRbqGeT8VzXZ91LFVs9UL3xiO1Qfzkp6HoGdGlp0dH7H8HO2fHnWZ8yqtWt
9AdW58CVrQKBgBpYT723qvviPOqYgwatVcPFIlTcR1fHMOVuN4/Lw9H7zEHAfDQt
5cf3w/o46G7c68+XuotoQyFemG74hZabY+afAL1BunLrxopvt6SQvMcGsKmLKESh
cme0O4ybo7H3Z6fW4eb7OKWOUdLkIy6+qsL1OzoKUYkd8TzDdjPxdj+pAoGASkqJ
Q+hbcIP3RDrb1phR2SoqwgXk9rEjL+LJiCQf5599N8X1/rlyWj+v5oLKVhVYTLEb
1MCvwAhLJei7u8+eVPQ4kSVGY1sFdpApro36qD+xAu9W0poSfcMqB5/AN26meukE
7Ei2oq6nAlRVo5ntgzN9+AUGDYnTJ5FfD9EdInkCgYEAh1BnQj2TrKjHTGo6cuMK
uAS/ZR5/J1O5gxVRgOWN9GKG5biIWvf7BnWTFJIl5L+mmFLT1pd8ntbKBllDefJI
lJlhgzNYjwjnP40+u87cmUD/1VBiDp4xTj6espnoLAMb11jJY15u6yOYQL3RhaRU
K+q2Yjgx0TZQ9gNkToZwmKQ=
-----END PRIVATE KEY-----
";
        let key = jsonwebtoken::EncodingKey::from_rsa_pem(TEST_PRIVATE_KEY).unwrap();
        let jwks: JwkSet = serde_json::from_value(serde_json::json!({"keys":[{"kty":"RSA","kid":"test","alg":"RS256","use":"sig","n":"ngbnQzmhEwCoD--ikoeT_tX8WU2WJDbJv34Stj0j2RA-63XQdTLj2JJ9RH50KuZK8apPIfoGCinm4Rx0NfwnBck5EwF3DnQYF0UhjdCPuKGOW48zwrK15maidE4DdmZdt9aW8MOD7SNfKBxJngxlrPV9avOd0unPddvuLzdU5iLyFBYRncjfIsFdB0mpa-j0NLNBss3rCblTQ20dIrDysGRjtExTKOAqulaD13f3WDodZMGDfFlAjrHHBL6rWRG1qXNeIdkH_8BOfxj8bUeIilFrOh5ByKu1LjmJ74QRtrABfDl0B19f2kG38Yh0QzWZ7EibaAgAl9-wnGn7wGtMYQ","e":"AQAB"}]})).unwrap();
        let mut header = jsonwebtoken::Header::new(Algorithm::RS256);
        header.kid = Some("test".into());
        let claims = serde_json::json!({"sub":"subject","nonce":"nonce","aud":"client","iss":ISSUER,"iat":now(),"exp":now()+3600});
        let token = jsonwebtoken::encode(&header, &claims, &key).unwrap();
        assert!(validate_identity(&token, &jwks, "client", "nonce").is_ok());
        let (claims, signature) = token.rsplit_once('.').unwrap();
        let mut signature = URL_SAFE_NO_PAD.decode(signature).unwrap();
        signature[0] ^= 1;
        let tampered = format!("{claims}.{}", URL_SAFE_NO_PAD.encode(signature));
        assert!(validate_identity(&tampered, &jwks, "client", "nonce").is_err());
    }

    #[test]
    fn untrusted_identity_signatures_and_algorithms_are_rejected() {
        let token = jsonwebtoken::encode(&jsonwebtoken::Header::new(Algorithm::HS256), &serde_json::json!({"sub":"subject","nonce":"nonce","aud":"client","iss":ISSUER,"exp":now()+3600,"iat":now()}), &jsonwebtoken::EncodingKey::from_secret(b"untrusted").unwrap()).unwrap();
        let jwks = JwkSet { keys: vec![] };
        assert!(validate_identity(&token, &jwks, "client", "nonce").is_err());
    }
}
