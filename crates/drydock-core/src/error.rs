use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("manifest error: {0}")]
    Manifest(#[from] drydock_manifest::ManifestError),

    #[error("transport error: {0}")]
    Transport(#[from] drydock_transport::TransportError),

    #[error("Windows platform error: {0}")]
    Win(#[from] drydock_win::WinError),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("archive error: {0}")]
    Archive(String),

    #[error("unsafe install directory `{target}`: {reason}")]
    InvalidInstallDir { target: String, reason: String },

    #[error("app `{app_id}` is currently running or locked at `{path}`; please close it before upgrading")]
    AppFileLocked { app_id: String, path: String },

    #[error("checksum mismatch for `{file}`: expected {expected}, got {actual}")]
    ChecksumMismatch {
        file: String,
        expected: String,
        actual: String,
    },

    #[error("installation failed: {0}")]
    InstallFailed(String),

    #[error("app `{0}` is not installed")]
    NotInstalled(String),

    #[error("update error: {0}")]
    Update(String),
}
