#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod error;
pub mod fs_source;
pub mod http;
pub mod manager;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;

pub use error::TransportError;
pub use fs_source::FsTransport;
pub use http::HttpTransport;
pub use manager::{SourceHealth, SourceManager, SourceStatus};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
}

pub type ProgressCallback = dyn Fn(DownloadProgress) + Send + Sync;

#[derive(Debug, Clone)]
pub struct CancelFlag {
    cancelled: Arc<AtomicBool>,
    notify: Arc<tokio::sync::Notify>,
}

impl Default for CancelFlag {
    fn default() -> Self {
        Self::new()
    }
}

impl CancelFlag {
    pub fn new() -> Self {
        Self {
            cancelled: Arc::new(AtomicBool::new(false)),
            notify: Arc::new(tokio::sync::Notify::new()),
        }
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    pub async fn cancelled(&self) {
        loop {
            if self.is_cancelled() {
                return;
            }
            self.notify.notified().await;
        }
    }
}

#[async_trait]
pub trait Transport: Send + Sync {
    fn id(&self) -> &str;

    async fn probe(&self) -> Result<(), TransportError>;

    async fn read_bytes(&self, rel_path: &str, max_bytes: usize) -> Result<Vec<u8>, TransportError>;

    async fn download_to(
        &self,
        rel_path: &str,
        dest: &Path,
        resume_offset: u64,
        on_progress: Option<Arc<ProgressCallback>>,
        cancel: CancelFlag,
    ) -> Result<u64, TransportError>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use drydock_manifest::{SourceConfig, SourceKind};
    use tempfile::TempDir;

    #[tokio::test]
    async fn local_transport_supports_resume_and_size_cap() {
        let repo = TempDir::new().unwrap();
        let dest_dir = TempDir::new().unwrap();

        std::fs::write(repo.path().join("catalog.json"), br#"{"schema_version":1}"#).unwrap();
        let payload: Vec<u8> = (0u8..=255).cycle().take(64 * 1024).collect();
        std::fs::write(repo.path().join("big.bin"), &payload).unwrap();

        let cfg = SourceConfig {
            id: "local-test".to_owned(),
            name: "Local".to_owned(),
            kind: SourceKind::Local,
            url: repo.path().display().to_string(),
            priority: 1,
            enabled: true,
        };
        let mut mgr = SourceManager::from_configs(vec![cfg]);
        let statuses = mgr.probe_all().await;
        assert_eq!(statuses[0].health, SourceHealth::Connected);

        let transport = mgr.primary_connected().unwrap();
        // Size cap enforcement
        let err = transport.read_bytes("big.bin", 1024).await.unwrap_err();
        assert!(matches!(err, TransportError::TooLarge { .. }));

        // Pre-seed first 10 KiB and resume remaining bytes
        let dest = dest_dir.path().join("out.bin");
        std::fs::write(&dest, &payload[..10_240]).unwrap();
        let total = transport
            .download_to("big.bin", &dest, 10_240, None, CancelFlag::new())
            .await
            .unwrap();
        assert_eq!(total, payload.len() as u64);
        assert_eq!(std::fs::read(&dest).unwrap(), payload);
    }
}
