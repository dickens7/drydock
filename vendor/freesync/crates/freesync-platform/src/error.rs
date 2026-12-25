use thiserror::Error;

pub type PlatformResult<T> = Result<T, PlatformError>;

#[derive(Debug, Error)]
pub enum PlatformError {
    #[error("key not supported by this platform")]
    UnmappedKey,

    #[error("platform operation is unsupported: {0}")]
    Unsupported(String),

    #[error("platform IO failed: {0}")]
    Io(#[from] std::io::Error),
}
