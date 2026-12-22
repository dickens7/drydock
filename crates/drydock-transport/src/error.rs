use thiserror::Error;

#[derive(Debug, Error)]
pub enum TransportError {
    #[error("authentication required for SMB share `{share}` (source `{source_id}`)")]
    AuthRequired { source_id: String, share: String },

    #[error("SMB credential conflict (1219) on `{share}` (source `{source_id}`)")]
    CredentialConflict { source_id: String, share: String },

    #[error("source `{source_id}` is unreachable: {detail}")]
    Unreachable { source_id: String, detail: String },

    #[error("resource `{path}` not found on source `{source_id}`")]
    NotFound { source_id: String, path: String },

    #[error("payload `{path}` exceeds limit ({actual} > {max} bytes)")]
    TooLarge { path: String, actual: usize, max: usize },

    #[error("download was cancelled")]
    Cancelled,

    #[error("HTTP error: {0}")]
    Http(#[from] reqwest::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("manifest path error: {0}")]
    Manifest(#[from] drydock_manifest::ManifestError),

    #[error("Windows error: {0}")]
    Win(#[from] drydock_win::WinError),

    #[error("no enabled and reachable distribution source is available")]
    NoAvailableSource,
}
