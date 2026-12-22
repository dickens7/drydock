use std::path::Path;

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

    #[error("{op} `{path}` 失败: {source}{hint}")]
    IoPath {
        op: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
        hint: &'static str,
    },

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

impl CoreError {
    pub fn io_path(op: &'static str, path: &Path, source: std::io::Error) -> Self {
        let hint =
            if source.kind() == std::io::ErrorKind::PermissionDenied || source.raw_os_error() == Some(5) {
                "（目录无写入权限或被占用，请换到非 Program Files 的可写目录，或关闭占用程序后重试）"
            } else {
                ""
            };
        Self::IoPath {
            op,
            path: path.display().to_string(),
            source,
            hint,
        }
    }
}
