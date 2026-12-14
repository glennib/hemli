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
    /// kernel on Linux, falling back to runtime if the kernel keyring is
    /// unavailable (e.g. in a container); keyring on macOS and Windows
    Auto,
    /// The Linux kernel's per-user keyring: in memory, shared by the user's
    /// processes, gone after a reboot
    Kernel,
    /// key.txt under $XDG_RUNTIME_DIR/hemli: in memory (tmpfs), gone after
    /// logout or reboot
    Runtime,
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
    #[cfg(target_os = "linux")]
    Kernel {
        description: String,
    },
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
        kind: KeyStoreKind,
        key_file: Option<PathBuf>,
        cache: &Cache,
    ) -> Result<Self, HemliError> {
        match (kind, key_file) {
            (KeyStoreKind::Auto | KeyStoreKind::File, Some(path)) => {
                Ok(Self::File { path, owned: false })
            }
            (KeyStoreKind::File, None) => Ok(Self::File {
                path: cache.dir().join("key.txt"),
                owned: true,
            }),
            (kind, Some(_)) => Err(HemliError::KeyFileConflict(
                kind.to_possible_value()
                    .map(|v| v.get_name().to_string())
                    .unwrap_or_default(),
            )),
            (KeyStoreKind::Auto, None) => Self::auto(),
            (KeyStoreKind::Kernel, None) => Self::kernel(),
            (KeyStoreKind::Runtime, None) => Self::runtime(),
            (KeyStoreKind::Keyring, None) => Ok(Self::Keyring),
        }
    }

    #[cfg(target_os = "linux")]
    fn auto() -> Result<Self, HemliError> {
        match kernel::probe() {
            Ok(()) => Self::kernel(),
            Err(e) => {
                debug!(error = %e, "kernel keyring unavailable, using the runtime directory");
                Self::runtime()
            }
        }
    }

    #[cfg(any(target_os = "macos", windows))]
    fn auto() -> Result<Self, HemliError> {
        Ok(Self::Keyring)
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    fn auto() -> Result<Self, HemliError> {
        Self::runtime()
    }

    #[cfg(target_os = "linux")]
    fn kernel() -> Result<Self, HemliError> {
        Ok(Self::Kernel {
            description: kernel::DESCRIPTION.to_string(),
        })
    }

    #[cfg(not(target_os = "linux"))]
    fn kernel() -> Result<Self, HemliError> {
        Err(HemliError::KernelKeyringUnsupported)
    }

    fn runtime() -> Result<Self, HemliError> {
        let dir = dirs::runtime_dir().ok_or(HemliError::NoRuntimeDir)?;
        Ok(Self::File {
            path: dir.join("hemli").join("key.txt"),
            owned: true,
        })
    }

    fn owned(&self) -> bool {
        match self {
            Self::File { owned, .. } => *owned,
            _ => true,
        }
    }

    fn describe(&self) -> String {
        match self {
            #[cfg(target_os = "linux")]
            Self::Kernel { description } => format!("kernel keyring key {description}"),
            Self::Keyring => "OS keyring".to_string(),
            Self::File { path, .. } => format!("key file {}", path.display()),
        }
    }

    fn read(&self) -> Result<Option<String>, HemliError> {
        match self {
            #[cfg(target_os = "linux")]
            Self::Kernel { description } => Ok(kernel::read(description)?
                .map(|payload| String::from_utf8_lossy(&payload).into_owned())),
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
            #[cfg(target_os = "linux")]
            Self::Kernel { description } => kernel::write(description, identity)?,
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

/// The key lives in the user keyring (`@u`), which every process of the user
/// can reach, rather than the session keyring, which differs between login
/// sessions, systemd units and tmux servers.
#[cfg(target_os = "linux")]
mod kernel {
    use linux_keyutils::KeyError;
    use linux_keyutils::KeyRing;
    use linux_keyutils::KeyRingIdentifier;

    pub const DESCRIPTION: &str = "hemli:age-identity";

    /// Keys are created readable only by their possessor, and a process
    /// possesses `@u` only through a link from its session keyring. pam_keyinit
    /// adds that link at login, but private or anonymous session keyrings
    /// (systemd `KeyringMode=private`, `keyctl session -`) lack it.
    fn user_keyring() -> Result<KeyRing, KeyError> {
        KeyRing::from_special_id(KeyRingIdentifier::Session, false)?
            .link_keyring_id(KeyRingIdentifier::User)?;
        KeyRing::from_special_id(KeyRingIdentifier::User, false)
    }

    pub fn probe() -> Result<(), KeyError> {
        user_keyring().map(|_| ())
    }

    pub fn read(description: &str) -> Result<Option<Vec<u8>>, KeyError> {
        match user_keyring()?.search(description) {
            Ok(key) => key.read_to_vec().map(Some),
            Err(KeyError::KeyDoesNotExist) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Replaces the payload if a key with this description already exists.
    pub fn write(description: &str, payload: &str) -> Result<(), KeyError> {
        user_keyring()?.add_key(description, payload)?;
        Ok(())
    }

    #[cfg(test)]
    pub fn remove(description: &str) {
        if let Ok(key) = user_keyring().and_then(|r| r.search(description)) {
            let _ = key.invalidate();
        }
    }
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
            KeyStore::resolve(KeyStoreKind::Auto, Some(path.clone()), &cache).unwrap(),
            KeyStore::File { owned: false, .. }
        ));
        assert!(matches!(
            KeyStore::resolve(KeyStoreKind::File, None, &cache).unwrap(),
            KeyStore::File { owned: true, .. }
        ));
        for kind in [
            KeyStoreKind::Keyring,
            KeyStoreKind::Kernel,
            KeyStoreKind::Runtime,
        ] {
            assert!(matches!(
                KeyStore::resolve(kind, Some(path.clone()), &cache),
                Err(HemliError::KeyFileConflict(_))
            ));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore] // Requires the kernel keyring (blocked by Docker's default seccomp profile)
    fn kernel_store_roundtrip() {
        let description = format!("hemli-test:{}:roundtrip", std::process::id());
        let store = KeyStore::Kernel {
            description: description.clone(),
        };
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());

        kernel::remove(&description);
        assert!(store.load().unwrap().is_none());
        let created = store.load_or_create(&cache).unwrap();
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(created.recipient.to_string(), loaded.recipient.to_string());

        kernel::write(&description, "garbage").unwrap();
        assert!(store.load().unwrap().is_none());
        let replaced = store.load_or_create(&cache).unwrap();
        assert_ne!(
            created.recipient.to_string(),
            replaced.recipient.to_string()
        );

        kernel::remove(&description);
        assert!(store.load().unwrap().is_none());
    }
}
