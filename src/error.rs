use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum HemliError {
    #[error("secret '{secret}' not found in namespace '{namespace}'")]
    NotFound { namespace: String, secret: String },

    #[error("no source command provided and secret is not cached")]
    NoSource,

    #[error(
        "no modifications specified; provide at least one of --ttl, --clear-ttl, --source-sh, or \
         --source-cmd"
    )]
    NoModifications,

    #[error("source command failed: {0}")]
    SourceFailed(String),

    #[error(transparent)]
    Keyring(#[from] keyring::Error),

    #[error("OS keyring is unavailable: {0}")]
    KeyringUnavailable(String),

    #[error(
        "{} does not contain an age post-quantum identity (AGE-SECRET-KEY-PQ-1...); hemli does \
         not overwrite a key file you chose, so delete it or point --key-file elsewhere",
        .0.display()
    )]
    InvalidKeyFile(PathBuf),

    #[error("--key-file only applies to --key-store file, not --key-store {0}")]
    KeyFileConflict(String),

    #[error("cannot determine the cache directory; set --cache-dir or HEMLI_CACHE_DIR")]
    NoCacheDir,

    #[error("failed to encrypt secret: {0}")]
    Encrypt(#[from] age::EncryptError),

    #[error(transparent)]
    Serialization(#[from] serde_json::Error),

    #[error("failed to acquire key creation lock: {0}")]
    LockFailed(#[source] std::io::Error),

    #[error(transparent)]
    Io(#[from] std::io::Error),
}
