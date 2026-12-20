use std::fs;
use std::io::ErrorKind;
use std::path::Path;
use std::path::PathBuf;

use jiff::Timestamp;
use serde::Deserialize;
use serde::Serialize;
use sha2::Digest;
use sha2::Sha256;
use tracing::debug;

use crate::error::HemliError;
use crate::fsutil;
use crate::key::Key;
use crate::model::SecretMeta;

/// Marks the directory as a cache per <https://bford.info/cachedir/>, which
/// tar, borg and restic skip with `--exclude-caches`.
const CACHEDIR_TAG: &str = "Signature: 8a477f597d28d172789f06886806bc55\n# This file is a cache \
                            directory tag created by hemli.\n# For information about cache \
                            directory tags, see https://bford.info/cachedir/\n";

/// One cache file: plaintext metadata and the age-encrypted, ASCII-armored
/// value.
#[derive(Debug, Serialize, Deserialize)]
struct CacheFile {
    namespace: String,
    secret: String,
    #[serde(flatten)]
    meta: SecretMeta,
    value: String,
}

/// The plaintext inside `CacheFile::value`. Namespace, name and creation
/// time are repeated inside the encryption so that a value cannot be passed
/// off as another secret's, or as a newer fetch than it is.
#[derive(Debug, Serialize, Deserialize)]
struct SealedValue {
    namespace: String,
    secret: String,
    created_at: Timestamp,
    value: String,
}

#[derive(Debug)]
pub struct CachedSecret {
    pub namespace: String,
    pub secret: String,
    pub meta: SecretMeta,
    /// `None` when there is no key, or the value was encrypted with another
    /// key (e.g. one lost in a reboot).
    pub value: Option<String>,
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

    /// Hashed so that any namespace and name map to a valid file name, also on
    /// case-insensitive file systems.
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
        self.secrets_dir().join(format!("{hex}.json"))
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

    fn read(&self, path: &Path) -> Result<Option<CacheFile>, HemliError> {
        let bytes = match fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        match serde_json::from_slice(&bytes) {
            Ok(file) => Ok(Some(file)),
            Err(e) => {
                debug!(path = %path.display(), error = %e, "ignoring unparseable cache file");
                Ok(None)
            }
        }
    }

    fn write(&self, file: &CacheFile) -> Result<(), HemliError> {
        self.ensure_dir()?;
        let json = serde_json::to_vec_pretty(file)?;
        fsutil::write_private_atomic(&self.secret_path(&file.namespace, &file.secret), &json)?;
        Ok(())
    }

    pub fn get(
        &self,
        key: Option<&Key>,
        namespace: &str,
        secret: &str,
    ) -> Result<Option<CachedSecret>, HemliError> {
        let Some(file) = self.read(&self.secret_path(namespace, secret))? else {
            return Ok(None);
        };
        if file.namespace != namespace || file.secret != secret {
            return Ok(None);
        }
        let value = key.and_then(|key| unseal(key, &file));
        Ok(Some(CachedSecret {
            namespace: file.namespace,
            secret: file.secret,
            meta: file.meta,
            value,
        }))
    }

    pub fn set(
        &self,
        key: &Key,
        namespace: &str,
        secret: &str,
        meta: &SecretMeta,
        value: &str,
    ) -> Result<(), HemliError> {
        let sealed = SealedValue {
            namespace: namespace.to_string(),
            secret: secret.to_string(),
            created_at: meta.created_at,
            value: value.to_string(),
        };
        let value = age::encrypt_and_armor(&key.recipient, &serde_json::to_vec(&sealed)?)?;
        self.write(&CacheFile {
            namespace: namespace.to_string(),
            secret: secret.to_string(),
            meta: meta.clone(),
            value,
        })
    }

    /// Replaces the metadata and keeps the encrypted value, so it needs no key.
    /// `meta.created_at` must be unchanged, or the value no longer matches.
    pub fn set_meta(
        &self,
        namespace: &str,
        secret: &str,
        meta: &SecretMeta,
    ) -> Result<bool, HemliError> {
        let path = self.secret_path(namespace, secret);
        let Some(mut file) = self.read(&path)? else {
            return Ok(false);
        };
        file.meta = meta.clone();
        self.write(&file)?;
        Ok(true)
    }

    pub fn delete(&self, namespace: &str, secret: &str) -> Result<(), HemliError> {
        match fs::remove_file(self.secret_path(namespace, secret)) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    /// Every cached secret, without values, sorted by namespace and name.
    pub fn list(&self) -> Result<Vec<CachedSecret>, HemliError> {
        let dir = match fs::read_dir(self.secrets_dir()) {
            Ok(d) => d,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e.into()),
        };
        let mut entries = Vec::new();
        for file in dir {
            let path = file?.path();
            if path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            if let Some(file) = self.read(&path)? {
                entries.push(CachedSecret {
                    namespace: file.namespace,
                    secret: file.secret,
                    meta: file.meta,
                    value: None,
                });
            }
        }
        entries.sort_by(|a, b| (&a.namespace, &a.secret).cmp(&(&b.namespace, &b.secret)));
        Ok(entries)
    }
}

fn unseal(key: &Key, file: &CacheFile) -> Option<String> {
    let plaintext = match age::decrypt(&key.identity, file.value.as_bytes()) {
        Ok(p) => p,
        Err(e) => {
            debug!(
                namespace = file.namespace,
                secret = file.secret,
                error = %e,
                "cached value does not decrypt with the current key"
            );
            return None;
        }
    };
    let sealed: SealedValue = serde_json::from_slice(&plaintext).ok()?;
    if sealed.namespace != file.namespace
        || sealed.secret != file.secret
        || sealed.created_at != file.meta.created_at
    {
        debug!(
            namespace = file.namespace,
            secret = file.secret,
            "cached value belongs to other metadata"
        );
        return None;
    }
    Some(sealed.value)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta() -> SecretMeta {
        SecretMeta::new(Some("echo hi".into()), None, Some(60)).unwrap()
    }

    #[test]
    fn set_get_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());
        let key = Key::generate();
        cache.set(&key, "ns", "sec", &meta(), "v1").unwrap();
        let got = cache.get(Some(&key), "ns", "sec").unwrap().unwrap();
        assert_eq!(got.value.as_deref(), Some("v1"));
        assert_eq!(got.meta.ttl_seconds, Some(60));
        assert!(cache.get(Some(&key), "ns", "other").unwrap().is_none());
    }

    #[test]
    fn value_is_encrypted_and_metadata_is_not() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());
        let key = Key::generate();
        cache
            .set(&key, "my-namespace", "my-secret", &meta(), "hunter2")
            .unwrap();
        let path = cache.secret_path("my-namespace", "my-secret");
        let text = fs::read_to_string(path).unwrap();
        assert!(!text.contains("hunter2"));
        assert!(text.contains("my-namespace"));
        assert!(text.contains("echo hi"));
        assert!(text.contains("-----BEGIN AGE ENCRYPTED FILE-----"));
    }

    #[test]
    fn without_the_key_only_the_value_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());
        let key_a = Key::generate();
        let key_b = Key::generate();
        cache.set(&key_a, "ns", "sec", &meta(), "v1").unwrap();

        for key in [None, Some(&key_b)] {
            let got = cache.get(key, "ns", "sec").unwrap().unwrap();
            assert!(got.value.is_none());
            assert_eq!(got.meta.source_command.as_deref(), Some("echo hi"));
        }

        cache.set(&key_b, "ns", "sec", &meta(), "v2").unwrap();
        let got = cache.get(Some(&key_b), "ns", "sec").unwrap().unwrap();
        assert_eq!(got.value.as_deref(), Some("v2"));
    }

    #[test]
    fn value_moved_to_another_secret_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());
        let key = Key::generate();
        let m = meta();
        cache.set(&key, "ns", "a", &m, "value-of-a").unwrap();
        cache.set(&key, "ns", "b", &m, "value-of-b").unwrap();

        let path_a = cache.secret_path("ns", "a");
        let path_b = cache.secret_path("ns", "b");
        let mut file_b: CacheFile = serde_json::from_slice(&fs::read(&path_b).unwrap()).unwrap();
        let file_a: CacheFile = serde_json::from_slice(&fs::read(&path_a).unwrap()).unwrap();
        file_b.value = file_a.value;
        fs::write(&path_b, serde_json::to_vec(&file_b).unwrap()).unwrap();

        assert!(
            cache
                .get(Some(&key), "ns", "b")
                .unwrap()
                .unwrap()
                .value
                .is_none()
        );
    }

    #[test]
    fn set_meta_keeps_the_value() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());
        let key = Key::generate();
        let mut m = meta();
        assert!(!cache.set_meta("ns", "sec", &m).unwrap());
        cache.set(&key, "ns", "sec", &m, "v").unwrap();

        m.ttl_seconds = Some(7200);
        m.recalculate_expires_at().unwrap();
        assert!(cache.set_meta("ns", "sec", &m).unwrap());
        let got = cache.get(Some(&key), "ns", "sec").unwrap().unwrap();
        assert_eq!(got.value.as_deref(), Some("v"));
        assert_eq!(got.meta, m);
    }

    #[test]
    fn list_is_sorted_and_skips_foreign_files() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());
        let key = Key::generate();
        cache.set(&key, "ns2", "a", &meta(), "x").unwrap();
        cache.set(&key, "ns1", "b", &meta(), "x").unwrap();
        cache
            .set(&Key::generate(), "ns1", "a", &meta(), "x")
            .unwrap();
        fs::write(cache.secrets_dir().join("junk.json"), b"junk").unwrap();
        fs::write(cache.secrets_dir().join("other.txt"), b"junk").unwrap();

        let names: Vec<_> = cache
            .list()
            .unwrap()
            .into_iter()
            .map(|e| format!("{}/{}", e.namespace, e.secret))
            .collect();
        assert_eq!(names, ["ns1/a", "ns1/b", "ns2/a"]);
    }

    #[test]
    fn delete() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path().to_path_buf());
        let key = Key::generate();
        cache.delete("ns", "missing").unwrap();
        cache.set(&key, "ns", "a", &meta(), "x").unwrap();
        cache.set(&key, "ns", "b", &meta(), "x").unwrap();
        cache.delete("ns", "a").unwrap();
        assert!(cache.get(Some(&key), "ns", "a").unwrap().is_none());
        assert_eq!(cache.list().unwrap().len(), 1);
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
