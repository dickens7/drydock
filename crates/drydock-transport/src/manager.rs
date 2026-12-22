use std::path::PathBuf;
use std::sync::Arc;

use drydock_manifest::{SourceConfig, SourceKind};
use drydock_win::{WinError, disconnect_smb_share, extract_smb_share_root, prompt_native_smb_login};

use crate::Transport;
use crate::error::TransportError;
use crate::fs_source::FsTransport;
use crate::http::HttpTransport;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceHealth {
    Unknown,
    Disabled,
    Connected,
    AuthRequired { share: String },
    CredentialConflict { share: String },
    Unreachable { reason: String },
}

#[derive(Debug, Clone)]
pub struct SourceStatus {
    pub config: SourceConfig,
    pub health: SourceHealth,
}

struct SourceEntry {
    config: SourceConfig,
    transport: Option<Arc<dyn Transport>>,
    health: SourceHealth,
}

pub struct SourceManager {
    entries: Vec<SourceEntry>,
}

impl SourceManager {
    pub fn from_configs(mut configs: Vec<SourceConfig>) -> Self {
        configs.sort_by_key(|c| c.priority);
        let mut entries = Vec::with_capacity(configs.len());
        for config in configs {
            if !config.enabled {
                entries.push(SourceEntry {
                    config,
                    transport: None,
                    health: SourceHealth::Disabled,
                });
                continue;
            }
            match build_transport(&config) {
                Ok(t) => entries.push(SourceEntry {
                    config,
                    transport: Some(t),
                    health: SourceHealth::Unknown,
                }),
                Err(e) => entries.push(SourceEntry {
                    config,
                    transport: None,
                    health: SourceHealth::Unreachable {
                        reason: e.to_string(),
                    },
                }),
            }
        }
        Self { entries }
    }

    pub fn statuses(&self) -> Vec<SourceStatus> {
        self.entries
            .iter()
            .map(|e| SourceStatus {
                config: e.config.clone(),
                health: e.health.clone(),
            })
            .collect()
    }

    /// Probes all enabled sources in priority order and updates their health.
    /// Does NOT trigger any interactive OS login modal on its own.
    pub async fn probe_all(&mut self) -> Vec<SourceStatus> {
        for entry in &mut self.entries {
            if !entry.config.enabled {
                entry.health = SourceHealth::Disabled;
                continue;
            }
            let Some(t) = &entry.transport else {
                continue;
            };
            match t.probe().await {
                Ok(()) => entry.health = SourceHealth::Connected,
                Err(TransportError::AuthRequired { share, .. }) => {
                    entry.health = SourceHealth::AuthRequired { share };
                }
                Err(TransportError::CredentialConflict { share, .. }) => {
                    entry.health = SourceHealth::CredentialConflict { share };
                }
                Err(e) => {
                    entry.health = SourceHealth::Unreachable {
                        reason: e.to_string(),
                    };
                }
            }
        }
        self.statuses()
    }

    /// Returns the highest-priority connected transport, if any.
    pub fn primary_connected(&self) -> Option<Arc<dyn Transport>> {
        self.entries
            .iter()
            .find(|e| matches!(e.health, SourceHealth::Connected))
            .and_then(|e| e.transport.clone())
    }

    /// Returns all connected sources and their transports in priority order.
    pub fn all_connected(&self) -> Vec<(SourceConfig, Arc<dyn Transport>)> {
        self.entries
            .iter()
            .filter(|e| matches!(e.health, SourceHealth::Connected))
            .filter_map(|e| e.transport.clone().map(|t| (e.config.clone(), t)))
            .collect()
    }

    /// Returns a specific source's transport by ID.
    pub fn transport_by_id(&self, source_id: &str) -> Option<Arc<dyn Transport>> {
        self.entries
            .iter()
            .find(|e| e.config.id == source_id)
            .and_then(|e| e.transport.clone())
    }

    /// Explicitly invokes the Windows native SMB credential dialog for `source_id`
    /// after the user clicks the login button in the UI, then re-probes the source.
    pub async fn login_smb_source(&mut self, source_id: &str) -> Result<SourceHealth, TransportError> {
        let share = self.smb_share_for(source_id)?;
        let share_clone = share.clone();
        let login_res = tokio::task::spawn_blocking(move || prompt_native_smb_login(&share_clone))
            .await
            .map_err(|e| TransportError::Unreachable {
                source_id: source_id.to_owned(),
                detail: format!("login task join failed: {e}"),
            })?;

        match login_res {
            Ok(()) => self.reprobe_source(source_id).await,
            Err(WinError::SmbLoginCancelled) => {
                self.set_health(source_id, SourceHealth::AuthRequired { share: share.clone() });
                Err(TransportError::Cancelled)
            }
            Err(WinError::SmbCredentialConflict { share }) => {
                self.set_health(
                    source_id,
                    SourceHealth::CredentialConflict { share: share.clone() },
                );
                Err(TransportError::CredentialConflict {
                    source_id: source_id.to_owned(),
                    share,
                })
            }
            Err(e) => Err(TransportError::Win(e)),
        }
    }

    /// Disconnects an existing conflicting SMB session (error 1219) and immediately
    /// triggers the native Windows credential prompt again.
    pub async fn disconnect_and_login_smb(
        &mut self,
        source_id: &str,
    ) -> Result<SourceHealth, TransportError> {
        let share = self.smb_share_for(source_id)?;
        let share_clone = share.clone();
        tokio::task::spawn_blocking(move || disconnect_smb_share(&share_clone))
            .await
            .map_err(|e| TransportError::Unreachable {
                source_id: source_id.to_owned(),
                detail: format!("disconnect task join failed: {e}"),
            })??;
        self.login_smb_source(source_id).await
    }

    async fn reprobe_source(&mut self, source_id: &str) -> Result<SourceHealth, TransportError> {
        let transport = self
            .transport_by_id(source_id)
            .ok_or(TransportError::NoAvailableSource)?;
        let new_health = match transport.probe().await {
            Ok(()) => SourceHealth::Connected,
            Err(TransportError::AuthRequired { share, .. }) => SourceHealth::AuthRequired { share },
            Err(TransportError::CredentialConflict { share, .. }) => {
                SourceHealth::CredentialConflict { share }
            }
            Err(e) => SourceHealth::Unreachable {
                reason: e.to_string(),
            },
        };
        self.set_health(source_id, new_health.clone());
        Ok(new_health)
    }

    fn smb_share_for(&self, source_id: &str) -> Result<String, TransportError> {
        let cfg = self
            .entries
            .iter()
            .find(|e| e.config.id == source_id && e.config.kind == SourceKind::Smb)
            .map(|e| &e.config)
            .ok_or_else(|| TransportError::NotFound {
                source_id: source_id.to_owned(),
                path: "<smb-source>".to_owned(),
            })?;
        Ok(extract_smb_share_root(&cfg.url).unwrap_or_else(|| cfg.url.clone()))
    }

    fn set_health(&mut self, source_id: &str, health: SourceHealth) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.config.id == source_id) {
            entry.health = health;
        }
    }
}

fn build_transport(cfg: &SourceConfig) -> Result<Arc<dyn Transport>, TransportError> {
    match cfg.kind {
        SourceKind::Http => Ok(Arc::new(HttpTransport::new(cfg.id.clone(), cfg.url.clone())?)),
        SourceKind::Smb => Ok(Arc::new(FsTransport::new_smb(cfg.id.clone(), cfg.url.clone()))),
        SourceKind::Local => Ok(Arc::new(FsTransport::new_local(
            cfg.id.clone(),
            PathBuf::from(&cfg.url),
        ))),
    }
}
