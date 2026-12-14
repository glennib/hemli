use std::fs;
use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::path::PathBuf;

use age::pq;
use age::secrecy::ExposeSecret;
use clap::ValueEnum;
use fd_lock::RwLock;
use tracing::debug;

use crate::cache::Cache;
use crate::error::HemliError;
use crate::fsutil;

const KEYRING_SERVICE: &str = "hemli";
const KEYRING_ACCOUNT: &str = "age-identity";

/// Where hemli keeps the private key that encrypts the cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum KeyStoreKind {
    /// The OS keystore: Keychain on macOS, Credential Manager on Windows,
    /// Secret Service (D-Bus) on Linux
    Keyring,
    /// A file: the one given by --key-file, or key.txt in the cache directory
    File,
}

/// The age identity that encrypts and decrypts cache files.
pub struct Key {
    pub identity: pq::Identity,
    pub recipient: pq::Recipient,
}

impl Key {
    pub fn generate() -> Self {
        Self::from_identity(pq::Identity::generate())
    }

    fn from_identity(identity: pq::Identity) -> Self {
        let recipient = identity.to_public();
        Self {
            identity,
            recipient,
        }
    }

    /// Accepts the identity alone or in an age-keygen style file, where
    /// comment lines start with `#`.
    fn parse(text: &str) -> Option<Self> {
        let line = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#'))?;
        line.parse::<pq::Identity>().ok().map(Self::from_identity)
    }
}

#[derive(Debug)]
pub enum KeyStore {
    Keyring,
    /// `owned` is false for a path the user chose: hemli creates the file if
    /// it is missing but never overwrites it.
    File {
        path: PathBuf,
        owned: bool,
    },
}

impl KeyStore {
    pub fn resolve(
        kind: Option<KeyStoreKind>,
        key_file: Option<PathBuf>,
        cache: &Cache,
    ) -> Result<Self, HemliError> {
        match (kind, key_file) {
            (None | Some(KeyStoreKind::File), Some(path)) => Ok(Self::File { path, owned: false }),
            (Some(KeyStoreKind::File), None) => Ok(Self::File {
                path: cache.dir().join("key.txt"),
                owned: true,
            }),
            (Some(kind), Some(_)) => Err(HemliError::KeyFileConflict(
                kind.to_possible_value()
                    .map(|v| v.get_name().to_string())
                    .unwrap_or_default(),
            )),
            (None | Some(KeyStoreKind::Keyring), None) => Ok(Self::Keyring),
        }
    }

    fn owned(&self) -> bool {
        match self {
            Self::File { owned, .. } => *owned,
            _ => true,
        }
    }

    fn describe(&self) -> String {
        match self {
            Self::Keyring => "OS keyring".to_string(),
            Self::File { path, .. } => format!("key file {}", path.display()),
        }
    }

    fn read(&self) -> Result<Option<String>, HemliError> {
        match self {
            Self::Keyring => match keyring_entry()?.get_password() {
                Ok(text) => Ok(Some(text)),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(e) => Err(e.into()),
            },
            Self::File { path, .. } => match fs::read_to_string(path) {
                Ok(text) => Ok(Some(text)),
                Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.into()),
            },
        }
    }

    fn write(&self, identity: &str) -> Result<(), HemliError> {
        match self {
            Self::Keyring => keyring_entry()?.set_password(identity)?,
            Self::File { path, owned } => {
                if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                    fsutil::create_private_dir(parent)?;
                }
                let contents = format!(
                    "# age identity created by hemli at {}\n{identity}\n",
                    jiff::Timestamp::now()
                );
                if *owned {
                    fsutil::write_private_atomic(path, contents.as_bytes())?;
                } else {
                    fsutil::write_private_new(path, contents.as_bytes())?;
                }
            }
        }
        Ok(())
    }

    /// Returns the stored key, or `None` if there is none yet. Content that is
    /// not a key counts as none in a store hemli owns, and is an error in a
    /// key file the user chose.
    pub fn load(&self) -> Result<Option<Key>, HemliError> {
        let Some(text) = self.read()? else {
            return Ok(None);
        };
        match Key::parse(&text) {
            Some(key) => Ok(Some(key)),
            None if self.owned() => {
                debug!(store = %self.describe(), "stored key is invalid and will be replaced");
                Ok(None)
            }
            None => match self {
                Self::File { path, .. } => Err(HemliError::InvalidKeyFile(path.clone())),
                _ => unreachable!("only key files can be foreign"),
            },
        }
    }

    /// Returns the stored key, creating one if there is none. A new key cannot
    /// decrypt anything already cached, so creating one also clears the cache.
    pub fn load_or_create(&self, cache: &Cache) -> Result<Key, HemliError> {
        if let Some(key) = self.load()? {
            return Ok(key);
        }

        cache.ensure_dir()?;
        let lock_file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(cache.dir().join("key.lock"))
            .map_err(HemliError::LockFailed)?;
        let mut lock = RwLock::new(lock_file);
        let _guard = lock.write().map_err(HemliError::LockFailed)?;

        // Another hemli process may have created the key while we waited.
        if let Some(key) = self.load()? {
            return Ok(key);
        }
        let key = Key::generate();
        self.write(key.identity.to_string().expose_secret())?;
        cache.clear()?;
        debug!(store = %self.describe(), "created a new key and cleared the cache");
        Ok(key)
    }
}

/// keyring reports a failed store initialization only as `NoDefaultStore`;
/// the cause (e.g. no D-Bus session) is kept in `Entry::store_status`.
fn keyring_entry() -> Result<keyring::Entry, HemliError> {
    keyring::Entry::new(KEYRING_SERVICE, KEYRING_ACCOUNT).map_err(|e| {
        match (e, keyring::Entry::store_status()) {
            (keyring::Error::NoDefaultStore, Err(cause)) => {
                HemliError::KeyringUnavailable(cause.to_string())
            }
            (e, _) => e.into(),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::StoredSecret;

    fn file_store(dir: &std::path::Path, owned: bool) -> KeyStore {
        KeyStore::File {
            path: dir.join("keys").join("key.txt"),
            owned,
        }
    }

    #[test]
    fn parse_accepts_comments_and_rejects_other_keys() {
        let key = Key::generate();
        let text = format!(
            "# created: now\n\n{}\n",
            key.identity.to_string().expose_secret()
        );
        assert!(Key::parse(&text).is_some());
        assert!(Key::parse("").is_none());
        assert!(
            Key::parse("AGE-SECRET-KEY-1QQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQQ")
                .is_none()
        );
        assert!(Key::parse("-----BEGIN OPENSSH PRIVATE KEY-----").is_none());
    }

    #[test]
    fn creates_once_and_reuses() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("cache"));
        let store = file_store(dir.path(), false);
        assert!(store.load().unwrap().is_none());
        let created = store.load_or_create(&cache).unwrap();
        let loaded = store.load_or_create(&cache).unwrap();
        assert_eq!(created.recipient.to_string(), loaded.recipient.to_string());
    }

    #[test]
    fn creating_a_key_clears_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("cache"));
        let old = Key::generate();
        let stored = StoredSecret::new("v".into(), None, None, None);
        cache.set(&old, "ns", "sec", &stored).unwrap();
        let store = file_store(dir.path(), true);
        let new = store.load_or_create(&cache).unwrap();
        assert!(cache.list(&new).unwrap().is_empty());
        assert!(cache.list(&old).unwrap().is_empty());
    }

    #[test]
    fn owned_file_with_garbage_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("cache"));
        let store = file_store(dir.path(), true);
        let KeyStore::File { path, .. } = &store else {
            unreachable!()
        };
        fsutil::create_private_dir(path.parent().unwrap()).unwrap();
        fs::write(path, "garbage").unwrap();
        assert!(store.load().unwrap().is_none());
        store.load_or_create(&cache).unwrap();
        assert!(Key::parse(&fs::read_to_string(path).unwrap()).is_some());
    }

    #[test]
    fn user_file_with_garbage_is_an_error_and_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("cache"));
        let store = file_store(dir.path(), false);
        let KeyStore::File { path, .. } = &store else {
            unreachable!()
        };
        fsutil::create_private_dir(path.parent().unwrap()).unwrap();
        fs::write(path, "not a key").unwrap();
        assert!(matches!(store.load(), Err(HemliError::InvalidKeyFile(_))));
        assert!(matches!(
            store.load_or_create(&cache),
            Err(HemliError::InvalidKeyFile(_))
        ));
        assert_eq!(fs::read_to_string(path).unwrap(), "not a key");
    }

    #[test]
    fn resolve_rules() {
        let cache = Cache::new(PathBuf::from("/c"));
        let path = PathBuf::from("/k");
        assert!(matches!(
            KeyStore::resolve(None, Some(path.clone()), &cache).unwrap(),
            KeyStore::File { owned: false, .. }
        ));
        assert!(matches!(
            KeyStore::resolve(Some(KeyStoreKind::File), None, &cache).unwrap(),
            KeyStore::File { owned: true, .. }
        ));
        assert!(matches!(
            KeyStore::resolve(Some(KeyStoreKind::Keyring), Some(path), &cache),
            Err(HemliError::KeyFileConflict(_))
        ));
    }
}
