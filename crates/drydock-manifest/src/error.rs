use thiserror::Error;

#[derive(Debug, Error)]
pub enum ManifestError {
    #[error("manifest exceeds maximum allowed size ({actual} bytes > {max} bytes)")]
    TooLarge { actual: usize, max: usize },

    #[error("unsupported schema_version {found}; this version of Drydock supports up to {supported}")]
    UnsupportedSchemaVersion { found: u32, supported: u32 },

    #[error("invalid manifest JSON: {0}")]
    InvalidJson(#[from] serde_json::Error),

    #[error("invalid config TOML: {0}")]
    InvalidToml(#[from] toml::de::Error),

    #[error("invalid app id `{0}`: must match ^[a-z0-9][a-z0-9._-]{{1,63}}$")]
    InvalidAppId(String),

    #[error("unsafe relative path `{0}`: traversal or invalid segments are forbidden")]
    UnsafePath(String),

    #[error("invalid SHA-256 hex digest `{0}`")]
    InvalidSha256(String),

    #[error("invalid Ed25519 key or signature encoding: {0}")]
    InvalidSignatureFormat(String),

    #[error("Ed25519 signature verification failed")]
    SignatureMismatch,

    #[error("SHA-256 checksum mismatch: expected {expected}, got {actual}")]
    ChecksumMismatch { expected: String, actual: String },

    #[error("validation error: {0}")]
    Validation(String),
}
