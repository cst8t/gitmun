use super::{AiError, ChatGptAccountView};
use aes_gcm::{
    Aes256Gcm, Nonce,
    aead::{Aead, KeyInit, Payload},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use keyring::{Entry, Error as KeyringError};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::PathBuf,
};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Registration {
    pub id: String,
    pub label: String,
    pub email: Option<String>,
    pub issuer: String,
    pub subject: String,
    pub client_id: String,
    #[serde(default)]
    pub plan_notice_acknowledged: bool,
    pub signed_in: bool,
    pub session_revision: u64,
}
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Registry {
    pub host_id: String,
    pub accounts: Vec<Registration>,
}
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Tokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub id_token: Option<String>,
    pub scopes: String,
    pub expires_at: u64,
    pub earliest_refresh_at: Option<u64>,
}
impl Tokens {
    pub fn plan_enabled(&self) -> bool {
        self.scopes
            .split_whitespace()
            .any(|s| s == "chatgpt.tokens.use.direct")
    }
}

pub(super) struct Storage {
    directory: PathBuf,
    #[cfg(test)]
    test_key: Option<[u8; 32]>,
}
impl Storage {
    #[cfg(test)]
    pub(super) fn with_test_key(directory: PathBuf) -> Self {
        Self {
            directory,
            test_key: Some([7; 32]),
        }
    }

    pub fn new(directory: PathBuf) -> Self {
        Self {
            directory,
            #[cfg(test)]
            test_key: None,
        }
    }
    pub fn lock(&self) -> Result<File, AiError> {
        fs::create_dir_all(&self.directory).map_err(|_| err())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&self.directory, fs::Permissions::from_mode(0o700))
                .map_err(|_| err())?;
        }
        let mut options = OpenOptions::new();
        options.create(true).read(true).write(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let file = options
            .open(self.directory.join("chatgpt.lock"))
            .map_err(|_| err())?;
        file.lock().map_err(|_| err())?;
        Ok(file)
    }
    pub fn registry(&self) -> Result<Registry, AiError> {
        match self.read("chatgpt-accounts.json", 1024 * 1024) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| err()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Registry::default()),
            Err(_) => Err(err()),
        }
    }
    pub fn save_registry(&self, registry: &Registry) -> Result<(), AiError> {
        self.write(
            "chatgpt-accounts.json",
            &serde_json::to_vec(registry).map_err(|_| err())?,
        )
    }
    fn filename(id: &str) -> Result<String, AiError> {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
            return Err(AiError::new("chatGptStorageFailed"));
        }
        Ok(format!("chatgpt-{id}.bin"))
    }
    fn key(&self, create: bool) -> Result<Option<Aes256Gcm>, AiError> {
        #[cfg(test)]
        if let Some(key) = self.test_key {
            return Aes256Gcm::new_from_slice(&key).map(Some).map_err(|_| err());
        }
        let key_name = format!(
            "chatgpt-encryption-{:x}",
            md5::compute(self.directory.to_string_lossy().as_bytes())
        );
        let entry = Entry::new("com.cst8t.gitmun.ai", &key_name).map_err(|_| err())?;
        let encoded = match entry.get_password() {
            Ok(encoded) => encoded,
            Err(KeyringError::NoEntry) if create => {
                if fs::read_dir(&self.directory)
                    .map_err(|_| err())?
                    .any(|entry| {
                        entry.is_ok_and(|entry| {
                            entry
                                .path()
                                .extension()
                                .is_some_and(|extension| extension == "bin")
                        })
                    })
                {
                    return Err(err());
                }
                let mut bytes = [0u8; 32];
                getrandom::fill(&mut bytes).map_err(|_| err())?;
                let encoded = URL_SAFE_NO_PAD.encode(bytes);
                entry.set_password(&encoded).map_err(|_| err())?;
                encoded
            }
            Err(KeyringError::NoEntry) => return Ok(None),
            Err(_) => return Err(err()),
        };
        let bytes = URL_SAFE_NO_PAD.decode(encoded).map_err(|_| err())?;
        Aes256Gcm::new_from_slice(&bytes)
            .map(Some)
            .map_err(|_| err())
    }
    pub fn tokens(&self, id: &str) -> Result<Option<Tokens>, AiError> {
        let bytes = match self.read(&Self::filename(id)?, 64 * 1024) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(err()),
        };
        if bytes.len() < 12 {
            return Err(err());
        }
        let key = self.key(false)?.ok_or_else(err)?;
        let plain = key
            .decrypt(
                Nonce::from_slice(&bytes[..12]),
                Payload {
                    msg: &bytes[12..],
                    aad: id.as_bytes(),
                },
            )
            .map_err(|_| err())?;
        serde_json::from_slice(&plain).map(Some).map_err(|_| err())
    }
    pub fn save_tokens(&self, id: &str, tokens: &Tokens) -> Result<(), AiError> {
        let key = self.key(true)?.ok_or_else(err)?;
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).map_err(|_| err())?;
        let plain = serde_json::to_vec(tokens).map_err(|_| err())?;
        let cipher = key
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &plain,
                    aad: id.as_bytes(),
                },
            )
            .map_err(|_| err())?;
        let mut bytes = nonce.to_vec();
        bytes.extend_from_slice(&cipher);
        self.write(&Self::filename(id)?, &bytes)
    }
    pub fn clear_tokens(&self, id: &str) -> Result<(), AiError> {
        match fs::remove_file(self.directory.join(Self::filename(id)?)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(err()),
        }
    }
    fn read(&self, name: &str, limit: u64) -> std::io::Result<Vec<u8>> {
        let file = File::open(self.directory.join(name))?;
        let mut bytes = Vec::new();
        file.take(limit + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > limit {
            return Err(std::io::Error::other("oversized credential record"));
        }
        Ok(bytes)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), AiError> {
        let mut file = tempfile::NamedTempFile::new_in(&self.directory).map_err(|_| err())?;
        file.write_all(bytes)
            .and_then(|_| file.as_file().sync_all())
            .map_err(|_| err())?;
        file.persist(self.directory.join(name)).map_err(|_| err())?;
        Ok(())
    }
    pub fn view(&self, account: &Registration) -> Result<ChatGptAccountView, AiError> {
        let tokens = if account.signed_in {
            self.tokens(&account.id)?
        } else {
            None
        };
        Ok(ChatGptAccountView {
            id: account.id.clone(),
            label: account.label.clone(),
            email: account.email.clone(),
            signed_in: account.signed_in && tokens.is_some(),
            plan_enabled: account.signed_in && tokens.as_ref().is_some_and(Tokens::plan_enabled),
            plan_notice_acknowledged: account.plan_notice_acknowledged,
        })
    }
}
fn err() -> AiError {
    AiError::new("credentialStoreUnavailable")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokens() -> Tokens {
        Tokens {
            access_token: "private-access".into(),
            refresh_token: Some("private-refresh".into()),
            id_token: Some("private-identity".into()),
            scopes: "chatgpt.tokens.use.direct".into(),
            expires_at: 1234,
            earliest_refresh_at: None,
        }
    }

    #[test]
    fn encrypted_tokens_are_bound_to_the_registration_and_fail_closed() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Storage {
            directory: directory.path().into(),
            test_key: Some([7; 32]),
        };
        let guard = storage.lock().unwrap();
        storage.save_tokens("account-a", &tokens()).unwrap();
        let bytes = fs::read(directory.path().join("chatgpt-account-a.bin")).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("private"));
        assert_eq!(
            storage.tokens("account-a").unwrap().unwrap().access_token,
            "private-access"
        );
        fs::write(directory.path().join("chatgpt-account-b.bin"), &bytes).unwrap();
        assert!(storage.tokens("account-b").is_err());
        let wrong_key = Storage {
            directory: directory.path().into(),
            test_key: Some([8; 32]),
        };
        assert!(wrong_key.tokens("account-a").is_err());
        fs::write(directory.path().join("chatgpt-account-a.bin"), b"truncated").unwrap();
        assert!(storage.tokens("account-a").is_err());
        assert!(storage.tokens("../outside").is_err());
        drop(guard);
    }

    #[test]
    fn failed_atomic_replacement_preserves_previous_record() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Storage {
            directory: directory.path().into(),
            test_key: Some([7; 32]),
        };
        let guard = storage.lock().unwrap();
        storage.save_tokens("account", &tokens()).unwrap();
        fs::create_dir(directory.path().join("directory.bin")).unwrap();
        assert!(storage.write("directory.bin", b"replacement").is_err());
        assert_eq!(
            storage.tokens("account").unwrap().unwrap().access_token,
            "private-access"
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(directory.path().join("chatgpt-account.bin"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        drop(guard);
    }

    #[test]
    fn separate_store_handles_serialise_registration_changes() {
        let directory = tempfile::tempdir().unwrap();
        let storage = Storage::new(directory.path().into());
        let guard = storage.lock().unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let path = directory.path().to_path_buf();
        let worker = std::thread::spawn(move || {
            let storage = Storage::new(path);
            let guard = storage.lock().unwrap();
            sender.send(storage.registry().unwrap().host_id).unwrap();
            drop(guard);
        });
        storage
            .save_registry(&Registry {
                host_id: "saved-host".into(),
                accounts: vec![],
            })
            .unwrap();
        assert!(receiver.try_recv().is_err());
        drop(guard);
        assert_eq!(
            receiver
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
            "saved-host"
        );
        worker.join().unwrap();
    }

    #[test]
    fn credentials_are_locked_between_processes() {
        const MARKER: &str = "GITMUN_CHATGPT_LOCK_TEST";
        if let Some(directory) = std::env::var_os(MARKER) {
            let storage = Storage::new(PathBuf::from(directory));
            fs::write(storage.directory.join("started"), b"started").unwrap();
            let guard = storage.lock().unwrap();
            assert_eq!(storage.registry().unwrap().host_id, "saved-host");
            fs::write(storage.directory.join("acquired"), b"acquired").unwrap();
            drop(guard);
            return;
        }
        let directory = tempfile::tempdir().unwrap();
        let storage = Storage::new(directory.path().into());
        let guard = storage.lock().unwrap();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "ai::chatgpt::storage::tests::credentials_are_locked_between_processes",
            ])
            .env(MARKER, directory.path())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !directory.path().join("started").exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let started = directory.path().join("started").exists();
        let blocked = !directory.path().join("acquired").exists();
        storage
            .save_registry(&Registry {
                host_id: "saved-host".into(),
                accounts: vec![],
            })
            .unwrap();
        drop(guard);
        let result = child.wait_with_output().unwrap();
        assert!(started && blocked);
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stdout)
        );
        assert!(directory.path().join("acquired").exists());
    }
}
