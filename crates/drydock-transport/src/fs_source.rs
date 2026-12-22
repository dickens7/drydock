use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use drydock_manifest::validate_rel_path;
use drydock_win::{SmbErrorKind, classify_io_error, extract_smb_share_root};

use crate::error::TransportError;
use crate::{CancelFlag, DownloadProgress, ProgressCallback, Transport};

const COPY_BUF_SIZE: usize = 2 * 1024 * 1024; // 2 MiB chunks for high-throughput LAN SMB copy

/// File-system backed transport supporting both Windows SMB UNC paths (`\\server\share`)
/// and local directory repositories.
pub struct FsTransport {
    id: String,
    root: PathBuf,
    is_smb: bool,
    share_root: String,
}

impl FsTransport {
    pub fn new_smb(id: String, unc_root: String) -> Self {
        let normalized = unc_root.trim().trim_end_matches(['\\', '/']).to_owned();
        let share_root = extract_smb_share_root(&normalized).unwrap_or_else(|| normalized.clone());
        Self {
            id,
            root: PathBuf::from(normalized),
            is_smb: true,
            share_root,
        }
    }

    pub fn new_local(id: String, dir: PathBuf) -> Self {
        let share_root = dir.display().to_string();
        Self {
            id,
            root: dir,
            is_smb: false,
            share_root,
        }
    }

    fn resolve_path(&self, rel_path: &str) -> Result<PathBuf, TransportError> {
        let clean = validate_rel_path(rel_path)?;
        let mut full = self.root.clone();
        for seg in clean.split('/') {
            if !seg.is_empty() && seg != "." {
                full.push(seg);
            }
        }
        Ok(full)
    }

    fn map_io_error(&self, err: std::io::Error, rel_path: &str) -> TransportError {
        if self.is_smb {
            match classify_io_error(&err) {
                SmbErrorKind::AuthRequired => {
                    return TransportError::AuthRequired {
                        source_id: self.id.clone(),
                        share: self.share_root.clone(),
                    };
                }
                SmbErrorKind::CredentialConflict => {
                    return TransportError::CredentialConflict {
                        source_id: self.id.clone(),
                        share: self.share_root.clone(),
                    };
                }
                SmbErrorKind::Unreachable => {
                    return TransportError::Unreachable {
                        source_id: self.id.clone(),
                        detail: err.to_string(),
                    };
                }
                SmbErrorKind::Cancelled => return TransportError::Cancelled,
                SmbErrorKind::Other(_) => {}
            }
        }
        if err.kind() == std::io::ErrorKind::NotFound {
            return TransportError::NotFound {
                source_id: self.id.clone(),
                path: rel_path.to_owned(),
            };
        }
        TransportError::Io(err)
    }
}

#[async_trait]
impl Transport for FsTransport {
    fn id(&self) -> &str {
        &self.id
    }

    async fn probe(&self) -> Result<(), TransportError> {
        let catalog_path = self.resolve_path("catalog.json")?;
        let id = self.id.clone();
        let is_smb = self.is_smb;
        let share_root = self.share_root.clone();
        let root = self.root.clone();

        tokio::task::spawn_blocking(move || {
            // Check share root first so auth errors are distinguished from missing catalog.json.
            match std::fs::metadata(&root) {
                Ok(_) => {}
                Err(e) => {
                    let tmp = FsTransport {
                        id: id.clone(),
                        root: root.clone(),
                        is_smb,
                        share_root: share_root.clone(),
                    };
                    return Err(tmp.map_io_error(e, "."));
                }
            }
            match std::fs::metadata(&catalog_path) {
                Ok(_) => Ok(()),
                Err(e) => {
                    let tmp = FsTransport {
                        id,
                        root,
                        is_smb,
                        share_root,
                    };
                    Err(tmp.map_io_error(e, "catalog.json"))
                }
            }
        })
        .await
        .map_err(|e| TransportError::Unreachable {
            source_id: self.id.clone(),
            detail: format!("probe task join error: {e}"),
        })?
    }

    async fn read_bytes(&self, rel_path: &str, max_bytes: usize) -> Result<Vec<u8>, TransportError> {
        let full = self.resolve_path(rel_path)?;
        let rel_owned = rel_path.to_owned();
        let id = self.id.clone();
        let is_smb = self.is_smb;
        let share_root = self.share_root.clone();
        let root = self.root.clone();

        tokio::task::spawn_blocking(move || {
            let helper = FsTransport {
                id,
                root,
                is_smb,
                share_root,
            };
            let meta = std::fs::metadata(&full).map_err(|e| helper.map_io_error(e, &rel_owned))?;
            if meta.len() > max_bytes as u64 {
                return Err(TransportError::TooLarge {
                    path: rel_owned,
                    actual: usize::try_from(meta.len()).unwrap_or(usize::MAX),
                    max: max_bytes,
                });
            }
            std::fs::read(&full).map_err(|e| helper.map_io_error(e, &rel_owned))
        })
        .await
        .map_err(|e| TransportError::Unreachable {
            source_id: self.id.clone(),
            detail: format!("read task join error: {e}"),
        })?
    }

    async fn download_to(
        &self,
        rel_path: &str,
        dest: &Path,
        resume_offset: u64,
        on_progress: Option<Arc<ProgressCallback>>,
        cancel: CancelFlag,
    ) -> Result<u64, TransportError> {
        let src_path = self.resolve_path(rel_path)?;
        let dest_path = dest.to_path_buf();
        let rel_owned = rel_path.to_owned();
        let id = self.id.clone();
        let is_smb = self.is_smb;
        let share_root = self.share_root.clone();
        let root = self.root.clone();

        tokio::task::spawn_blocking(move || {
            let helper = FsTransport {
                id,
                root,
                is_smb,
                share_root,
            };
            let mut src = File::open(&src_path).map_err(|e| helper.map_io_error(e, &rel_owned))?;
            let total = src.metadata()?.len();

            let effective_offset = if resume_offset <= total { resume_offset } else { 0 };
            if effective_offset > 0 {
                src.seek(SeekFrom::Start(effective_offset))?;
            }

            if let Some(parent) = dest_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut dst = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(effective_offset == 0)
                .open(&dest_path)?;
            if effective_offset > 0 {
                dst.seek(SeekFrom::Start(effective_offset))?;
            }

            let mut buf = vec![0u8; COPY_BUF_SIZE];
            let mut copied = effective_offset;
            loop {
                if cancel.is_cancelled() {
                    return Err(TransportError::Cancelled);
                }
                let n = src
                    .read(&mut buf)
                    .map_err(|e| helper.map_io_error(e, &rel_owned))?;
                if n == 0 {
                    break;
                }
                dst.write_all(&buf[..n])?;
                copied = copied.saturating_add(n as u64);
                if let Some(cb) = &on_progress {
                    cb(DownloadProgress {
                        downloaded_bytes: copied,
                        total_bytes: Some(total),
                    });
                }
            }
            dst.flush()?;
            Ok(copied)
        })
        .await
        .map_err(|e| TransportError::Unreachable {
            source_id: self.id.clone(),
            detail: format!("copy task join error: {e}"),
        })?
    }
}
