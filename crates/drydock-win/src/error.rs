use thiserror::Error;

#[derive(Debug, Error)]
pub enum WinError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("SMB authentication required for `{share}`")]
    SmbAuthRequired { share: String },

    #[error(
        "SMB credential conflict (Win32 error 1219) on `{share}`: an existing session uses different credentials"
    )]
    SmbCredentialConflict { share: String },

    #[error("SMB login dialog was cancelled by user")]
    SmbLoginCancelled,

    #[error("SMB share `{share}` is unreachable (code {code})")]
    SmbUnreachable { share: String, code: u32 },

    #[error("Win32 API `{api}` failed with code {code}: {message}")]
    Win32 {
        api: &'static str,
        code: u32,
        message: String,
    },

    #[error("checksum mismatch for held file `{path}`: expected {expected}, got {actual}")]
    HeldChecksumMismatch {
        path: String,
        expected: String,
        actual: String,
    },

    #[error("elevated helper `{path}` not found")]
    HelperNotFound { path: String },

    #[error("elevated batch failed: {0}")]
    ElevationFailed(String),

    #[error("self-update failed: {0}")]
    SelfUpdate(String),

    #[error("operation is only supported on Windows")]
    UnsupportedPlatform,
}
