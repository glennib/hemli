use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::path::PathBuf;

use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;
use tracing::debug;

use crate::error::HemliError;
use crate::fsutil;
use crate::key::Key;
use crate::model::StoredSecret;

/// Marks the directory as a cache per <https://bford.info/cachedir/>, which
/// tar, borg and restic skip with `--exclude-caches`.
const CACHEDIR_TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache \
                            directory tag created by hemli.\n# For information about cache \
                            directory tags, see https://bford.info/cachedir/\n";

/// The plaintext of one cache file. Namespace and name are inside the
/// encryption so that file names reveal nothing and `list` can recover them.
#[derive(Debug, Serialize, Deserialize)]
pub struct CacheEntry {
    pub namespace: String,
    pub secret: String,
    #[serde(flatten)]
    pub stored: StoredSecret,
}

pub fn default_dir() -> Result<PathBuf, HemliError> {
    dirs::cache_dir()
        .map(|d| d.join("hemli"))
        .ok_or(HemliError::NoCacheDir)
}

#[derive(Debug, Clone)]
pub struct Cache {
    dir: PathBuf,
}

impl Cache {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn secrets_dir(&self) -> PathBuf {
        self.dir.join("secrets")
    }

    fn secret_path(&self, namespace: &str, secret: &str) -> PathBuf {
        let mut hasher = Sha256::new();
        hasher.update(namespace.as_bytes());
        hasher.update([0]);
        hasher.update(secret.as_bytes());
        let hex: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        self.secrets_dir().join(format!("{hex}.age"))
    }

    /// Creates the cache directory and its `CACHEDIR.TAG`.
    pub fn ensure_dir(&self) -> Result<(), HemliError> {
        fsutil::create_private_dir(&self.secrets_dir())?;
        let tag = self.dir.join("CACHEDIR.TAG");
        match fsutil::write_private_new(&tag, CACHEDIR_TAG.as_bytes()) {
            Err(e) if e.kind() != ErrorKind::AlreadyExists => Err(e.into()),
            _ => Ok(()),
        }
    }

    /// Returns `None` when the secret is not cached, and also when its file
    /// cannot be decrypted with `key` (it was written with another key), so
    /// that the caller re-fetches and overwrites it.
    pub fn get(
        &self,
        key: &Key,
        namespace: &str,
        secret: &str,
    ) -> Result<Option<StoredSecret>, HemliError> {
        let path = self.secret_path(namespace, secret);
        let ciphertext = match fs::read(&path) {
            Ok(c) => c,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        Ok(decrypt_entry(key, &path, &ciphertext)
            .filter(|e| e.namespace == namespace && e.secret == secret)
            .map(|e| e.stored))
    }

    pub fn set(
        &self,
        key: &Key,
        namespace: &str,
        secret: &str,
        stored: &StoredSecret,
    ) -> Result<(), HemliError> {
        self.ensure_dir()?;
        let entry = CacheEntry {
            namespace: namespace.to_string(),
            secret: secret.to_string(),
            stored: stored.clone(),
        };
        let plaintext = serde_json::to_vec(&entry)?;
        let ciphertext = age::encrypt(&key.recipient, &plaintext)?;
        fsutil::write_private_atomic(&self.secret_path(namespace, secret), &ciphertext)?;
        Ok(())
    }

    pub fn delete(&self, namespace: &str, secret: &str) -> Result<(), HemliError> {
        match fs::remove_file(self.secret_path(namespace, secret)) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    /// All entries that `key` can decrypt, sorted by namespace and name.
    pub fn list(&self, key: &Key) -> Result<Vec<CacheEntry>, HemliError> {
        let dir = match fs::read_dir(self.secrets_dir()) {
            Ok(d) => d,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut entries = Vec::new();
        for file in dir {
            let path = file?.path();
            if path.extension().is_none_or(|ext| ext != "age") {
                continue;
            }
            let ciphertext = match fs::read(&path) {
                Ok(c) => c,
                // Deleted by a concurrent `hemli delete`.
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            entries.extend(decrypt_entry(key, &path, &ciphertext));
        }
        entries.sort_by(|a, b| (&a.namespace, &a.secret).cmp(&(&b.namespace, &b.secret)));
        Ok(entries)
    }

    /// Removes every cached secret.
    pub fn clear(&self) -> Result<(), HemliError> {
        match fs::remove_dir_all(self.secrets_dir()) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }
}

fn decrypt_entry(key: &Key, path: &Path, ciphertext: &[u8]) -> Option<CacheEntry> {
    let plaintext = match age::decrypt(&key.identity, ciphertext) {
        Ok(p) => p,
        Err(e) => {
            debug!(path = %path.display(), error = %e, "ignoring cache file that does not decrypt");
            return None;
        }
    };
    match serde_json::from_slice(&plaintext) {
        Ok(entry) => Some(entry),
        Err(e) => {
            debug!(path = %path.display(), error = %e, "ignoring unparseable cache file");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secret(value: &str) -> StoredSecret {
        StoredSecret::new(value.into(), Some("echo hi".into()), None, Some(60))
    }

    #[test]
    fn set_get_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());
        let key = Key::generate();
        cache.set(&key, "ns", "sec", &secret("v1")).unwrap();
        let got = cache.get(&key, "ns", "sec").unwrap().unwrap();
        assert_eq!(got.value, "v1");
        assert_eq!(got.ttl_seconds, Some(60));
        assert!(cache.get(&key, "ns", "other").unwrap().is_none());
    }

    #[test]
    fn value_is_not_stored_in_plaintext() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());
        let key = Key::generate();
        cache
            .set(&key, "my-namespace", "my-secret", &secret("hunter2"))
            .unwrap();
        for file in fs::read_dir(cache.secrets_dir()).unwrap() {
            let path = file.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            assert!(!name.contains("my-secret"));
            let bytes = fs::read(&path).unwrap();
            let text = String::from_utf8_lossy(&bytes);
            assert!(!text.contains("hunter2"));
            assert!(!text.contains("my-namespace"));
        }
    }

    #[test]
    fn other_key_is_a_cache_miss() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());
        let key_a = Key::generate();
        let key_b = Key::generate();
        cache.set(&key_a, "ns", "sec", &secret("v1")).unwrap();
        assert!(cache.get(&key_b, "ns", "sec").unwrap().is_none());
        assert!(cache.list(&key_b).unwrap().is_empty());

        cache.set(&key_b, "ns", "sec", &secret("v2")).unwrap();
        assert_eq!(cache.get(&key_b, "ns", "sec").unwrap().unwrap().value, "v2");
    }

    #[test]
    fn list_is_sorted_and_skips_foreign_files() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());
        let key = Key::generate();
        cache.set(&key, "ns2", "a", &secret("x")).unwrap();
        cache.set(&key, "ns1", "b", &secret("x")).unwrap();
        cache.set(&key, "ns1", "a", &secret("x")).unwrap();
        cache
            .set(&Key::generate(), "ns0", "z", &secret("x"))
            .unwrap();
        fs::write(cache.secrets_dir().join("junk.age"), b"junk").unwrap();

        let names: Vec<_> = cache
            .list(&key)
            .unwrap()
            .into_iter()
            .map(|e| format!("{}/{}", e.namespace, e.secret))
            .collect();
        assert_eq!(names, ["ns1/a", "ns1/b", "ns2/a"]);
    }

    #[test]
    fn delete_and_clear() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());
        let key = Key::generate();
        cache.delete("ns", "missing").unwrap();
        cache.set(&key, "ns", "a", &secret("x")).unwrap();
        cache.set(&key, "ns", "b", &secret("x")).unwrap();
        cache.delete("ns", "a").unwrap();
        assert!(cache.get(&key, "ns", "a").unwrap().is_none());
        cache.clear().unwrap();
        assert!(cache.list(&key).unwrap().is_empty());
        cache.clear().unwrap();
    }

    #[test]
    fn ensure_dir_writes_cachedir_tag() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().join("hemli"));
        cache.ensure_dir().unwrap();
        cache.ensure_dir().unwrap();
        let tag = fs::read_to_string(cache.dir().join("CACHEDIR.TAG")).unwrap();
        assert!(tag.starts_with("Signature: 8a477f597d28d172789f06886806bc55"));
    }
}
