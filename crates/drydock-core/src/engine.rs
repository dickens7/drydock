use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use drydock_manifest::{AppManifest, Catalog, DrydockConfig, LocalState, MAX_MANIFEST_BYTES, SourceConfig};
use drydock_transport::{CancelFlag, SourceHealth, SourceManager, SourceStatus, Transport};
use semver::Version;
use tokio::sync::{RwLock, watch};

use crate::error::CoreError;
use crate::installer::{
    InstallContext, InstallPhase, PhaseCallback, install_native, install_portable, install_unity,
    is_detect_rule_satisfied, launch_installed_app, uninstall_app,
};
use crate::paths::PathLayout;
use crate::pool::{DownloadPool, InstallQueue};
use crate::relocate::relocate_installed_app;
use crate::state_store::{load_config, load_state, save_config, save_state};
use crate::updater::{
    EMBEDDED_UPDATE_PUBLIC_KEY, UpdateAvailable, check_for_launcher_update, download_and_apply_update,
};

#[derive(Debug, Clone)]
pub struct TaskInfo {
    pub id: String,
    pub app_id: String,
    pub title: String,
    pub phase: TaskPhase,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskPhase {
    Queued,
    Downloading,
    Verifying,
    Extracting,
    RunningInstaller,
    Finalizing,
    Completed,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct EngineSnapshot {
    pub config: DrydockConfig,
    pub state: LocalState,
    pub sources: Vec<SourceStatus>,
    pub catalog: Option<Catalog>,
    pub manifests: BTreeMap<String, AppManifest>,
    pub tasks: Vec<TaskInfo>,
    pub update_available: Option<UpdateAvailable>,
    pub last_notice: Option<String>,
}

#[derive(Debug, Clone)]
pub struct InstallRequest {
    pub app_id: String,
    pub custom_target_dir: Option<PathBuf>,
    pub unity_modules: Vec<String>,
}

/// High-level asynchronous engine coordinating sources, catalog, installers, state,
/// and UI reactive snapshots.
pub struct Engine {
    layout: PathLayout,
    config: RwLock<DrydockConfig>,
    state: RwLock<LocalState>,
    sources: RwLock<SourceManager>,
    catalog: RwLock<Option<Catalog>>,
    manifests: RwLock<BTreeMap<String, AppManifest>>,
    tasks: RwLock<Vec<TaskInfo>>,
    cancellations: RwLock<BTreeMap<String, CancelFlag>>,
    update_available: RwLock<Option<UpdateAvailable>>,
    last_notice: RwLock<Option<String>>,
    download_pool: DownloadPool,
    install_queue: InstallQueue,
    snapshot_tx: watch::Sender<EngineSnapshot>,
    snapshot_rx: watch::Receiver<EngineSnapshot>,
}

impl Engine {
    pub fn open(layout: PathLayout) -> Result<Arc<Self>, CoreError> {
        layout.ensure_dirs()?;
        let config = load_config(&layout)?;
        let state = load_state(&layout)?;
        let source_mgr = SourceManager::from_configs(config.sources.clone());
        let statuses = source_mgr.statuses();
        let download_pool = DownloadPool::new(config.downloads.max_concurrent);

        let (cached_catalog, cached_manifests) = load_cached_catalog(&layout);

        let initial_snapshot = EngineSnapshot {
            config: config.clone(),
            state: state.clone(),
            sources: statuses,
            catalog: cached_catalog.clone(),
            manifests: cached_manifests.clone(),
            tasks: Vec::new(),
            update_available: None,
            last_notice: None,
        };
        let (snapshot_tx, snapshot_rx) = watch::channel(initial_snapshot);

        Ok(Arc::new(Self {
            layout,
            config: RwLock::new(config),
            state: RwLock::new(state),
            sources: RwLock::new(source_mgr),
            catalog: RwLock::new(cached_catalog),
            manifests: RwLock::new(cached_manifests),
            tasks: RwLock::new(Vec::new()),
            cancellations: RwLock::new(BTreeMap::new()),
            update_available: RwLock::new(None),
            last_notice: RwLock::new(None),
            download_pool,
            install_queue: InstallQueue::new(),
            snapshot_tx,
            snapshot_rx,
        }))
    }

    pub fn layout(&self) -> &PathLayout {
        &self.layout
    }

    pub fn subscribe(&self) -> watch::Receiver<EngineSnapshot> {
        self.snapshot_rx.clone()
    }

    pub fn snapshot(&self) -> EngineSnapshot {
        self.snapshot_rx.borrow().clone()
    }

    async fn publish_snapshot(&self) {
        let snap = EngineSnapshot {
            config: self.config.read().await.clone(),
            state: self.state.read().await.clone(),
            sources: self.sources.read().await.statuses(),
            catalog: self.catalog.read().await.clone(),
            manifests: self.manifests.read().await.clone(),
            tasks: self.tasks.read().await.clone(),
            update_available: self.update_available.read().await.clone(),
            last_notice: self.last_notice.read().await.clone(),
        };
        let _ = self.snapshot_tx.send(snap);
    }

    pub async fn set_notice(&self, msg: Option<String>) {
        *self.last_notice.write().await = msg;
        self.publish_snapshot().await;
    }

    /// Probes all configured sources (without auto-popping SMB dialogs) and loads
    /// `catalog.json` + all app manifests from the highest-priority connected source.
    pub async fn refresh_catalog(&self) -> Result<(), CoreError> {
        let statuses = self.sources.write().await.probe_all().await;
        let Some(transport) = self.sources.read().await.primary_connected() else {
            self.record_offline_notice(&statuses).await;
            self.publish_snapshot().await;
            return Ok(());
        };

        let catalog_bytes = transport.read_bytes("catalog.json", MAX_MANIFEST_BYTES).await?;
        let catalog = Catalog::from_json_bytes(&catalog_bytes)?;
        let _ = std::fs::write(
            self.layout.manifests_cache_dir().join("catalog.json"),
            &catalog_bytes,
        );

        let loaded_manifests =
            Self::load_app_manifests(&transport, &catalog, &self.layout.manifests_cache_dir()).await;
        self.maybe_check_self_update(&transport, &catalog).await;

        *self.catalog.write().await = Some(catalog);
        *self.manifests.write().await = loaded_manifests;
        *self.last_notice.write().await = None;
        self.publish_snapshot().await;
        Ok(())
    }

    async fn record_offline_notice(&self, statuses: &[SourceStatus]) {
        let needs_smb_login = statuses
            .iter()
            .any(|s| matches!(s.health, SourceHealth::AuthRequired { .. }));
        if needs_smb_login {
            *self.last_notice.write().await =
                Some("内网 SMB 共享尚未登录，请点击顶部“立即登录”按钮连接分发源。".into());
        } else if statuses.is_empty() {
            *self.last_notice.write().await =
                Some("尚未配置分发源，请前往“设置与分发源”添加 SMB 或 HTTP 源。".into());
        }
    }

    async fn load_app_manifests(
        transport: &Arc<dyn Transport>,
        catalog: &Catalog,
        cache_dir: &Path,
    ) -> BTreeMap<String, AppManifest> {
        let mut loaded = BTreeMap::new();
        for summary in &catalog.apps {
            if let Ok(bytes) = transport.read_bytes(&summary.manifest, MAX_MANIFEST_BYTES).await
                && let Ok(parsed) = AppManifest::from_json_bytes(&bytes)
            {
                let _ = std::fs::write(cache_dir.join(format!("{}.json", summary.id)), &bytes);
                loaded.insert(summary.id.clone(), parsed);
            }
        }
        loaded
    }

    async fn maybe_check_self_update(&self, transport: &Arc<dyn Transport>, catalog: &Catalog) {
        let cfg = self.config.read().await.clone();
        if !cfg.update.auto_check {
            return;
        }
        let Ok(current_ver) = Version::parse(env!("CARGO_PKG_VERSION")) else {
            return;
        };
        match check_for_launcher_update(
            transport,
            catalog,
            &cfg.update.channel,
            &current_ver,
            &EMBEDDED_UPDATE_PUBLIC_KEY,
        )
        .await
        {
            Ok(upd) => *self.update_available.write().await = upd,
            Err(e) => tracing::warn!("launcher update check skipped: {e}"),
        }
    }

    /// Triggered explicitly by the user clicking "登录" on an unauthenticated SMB source.
    pub async fn login_smb_source(&self, source_id: &str) -> Result<SourceHealth, CoreError> {
        let health = self.sources.write().await.login_smb_source(source_id).await?;
        self.publish_snapshot().await;
        if matches!(health, SourceHealth::Connected) {
            let _ = self.refresh_catalog().await;
        }
        Ok(health)
    }

    /// Triggered when the user confirms resolving Win32 error 1219 (credential conflict).
    pub async fn disconnect_and_login_smb(&self, source_id: &str) -> Result<SourceHealth, CoreError> {
        let health = self
            .sources
            .write()
            .await
            .disconnect_and_login_smb(source_id)
            .await?;
        self.publish_snapshot().await;
        if matches!(health, SourceHealth::Connected) {
            let _ = self.refresh_catalog().await;
        }
        Ok(health)
    }

    /// Updates `DrydockConfig`, persists `config.toml`, rebuilds `SourceManager`, and refreshes.
    pub async fn update_config(&self, mut new_cfg: DrydockConfig) -> Result<(), CoreError> {
        new_cfg.downloads.max_concurrent = new_cfg.downloads.max_concurrent.clamp(1, 4);
        save_config(&self.layout, &new_cfg)?;
        self.download_pool.set_limit(new_cfg.downloads.max_concurrent);
        *self.sources.write().await = SourceManager::from_configs(new_cfg.sources.clone());
        *self.config.write().await = new_cfg;
        self.publish_snapshot().await;
        Ok(())
    }

    pub async fn add_or_update_source(&self, source: SourceConfig) -> Result<(), CoreError> {
        let mut cfg = self.config.read().await.clone();
        if let Some(existing) = cfg.sources.iter_mut().find(|s| s.id == source.id) {
            *existing = source;
        } else {
            cfg.sources.push(source);
        }
        self.update_config(cfg).await
    }

    pub async fn remove_source(&self, source_id: &str) -> Result<(), CoreError> {
        let mut cfg = self.config.read().await.clone();
        cfg.sources.retain(|s| s.id != source_id);
        self.update_config(cfg).await
    }

    /// Computes the default installation directory for `app_id`.
    pub async fn default_install_dir_for(&self, app_id: &str) -> Result<PathBuf, CoreError> {
        let cfg = self.config.read().await.clone();
        let manifests = self.manifests.read().await;
        let manifest = manifests
            .get(app_id)
            .ok_or_else(|| CoreError::InstallFailed(format!("manifest for `{app_id}` not loaded")))?;

        let subdir = match manifest {
            AppManifest::UnityEditor(u) => u.default_subdir.as_str(),
            AppManifest::Portable(p) => p.default_subdir.as_str(),
            AppManifest::Installer(_) => return Ok(self.layout.default_install_root(&cfg)),
        };
        self.layout.default_app_dir(&cfg, subdir)
    }

    /// Installs or upgrades an application according to `InstallRequest`.
    pub async fn install_app(self: &Arc<Self>, req: InstallRequest) -> Result<(), CoreError> {
        let transport = self
            .sources
            .read()
            .await
            .primary_connected()
            .ok_or(drydock_transport::TransportError::NoAvailableSource)?;

        let (summary_manifest_path, manifest) = {
            let catalog = self.catalog.read().await;
            let summary_path = catalog
                .as_ref()
                .and_then(|c| c.apps.iter().find(|a| a.id == req.app_id))
                .map(|a| a.manifest.clone())
                .unwrap_or_else(|| format!("apps/{}/manifest.json", req.app_id));

            let manifests = self.manifests.read().await;
            let manifest = manifests.get(&req.app_id).cloned().ok_or_else(|| {
                CoreError::InstallFailed(format!("manifest for `{}` is not loaded", req.app_id))
            })?;
            (summary_path, manifest)
        };

        let manifest_dir = Path::new(&summary_manifest_path)
            .parent()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();

        let target_dir = match req.custom_target_dir {
            Some(dir) => dir,
            None => self.default_install_dir_for(&req.app_id).await?,
        };

        if !matches!(manifest, AppManifest::Installer(_)) {
            let state = self.state.read().await;
            self.layout
                .validate_install_target(&req.app_id, &target_dir, &state)?;
        }

        let task_id = format!("{}-{}", req.app_id, chrono::Utc::now().timestamp_millis());
        let cancel = CancelFlag::new();
        self.cancellations
            .write()
            .await
            .insert(task_id.clone(), cancel.clone());

        self.tasks.write().await.push(TaskInfo {
            id: task_id.clone(),
            app_id: req.app_id.clone(),
            title: manifest.name().to_owned(),
            phase: TaskPhase::Queued,
            downloaded_bytes: 0,
            total_bytes: None,
            error: None,
        });
        self.publish_snapshot().await;

        let engine_weak = Arc::downgrade(self);
        let tid_cb = task_id.clone();
        let rt_handle = tokio::runtime::Handle::current();
        let last_emit = Arc::new(std::sync::Mutex::new(
            std::time::Instant::now()
                .checked_sub(std::time::Duration::from_secs(1))
                .unwrap_or_else(std::time::Instant::now),
        ));
        let on_phase: Arc<PhaseCallback> = Arc::new(move |phase: InstallPhase| {
            if let InstallPhase::Downloading {
                downloaded, total, ..
            } = &phase
            {
                let finished = total.is_some_and(|t| *downloaded >= t);
                if !finished && let Ok(mut guard) = last_emit.lock() {
                    if guard.elapsed() < std::time::Duration::from_millis(100) {
                        return;
                    }
                    *guard = std::time::Instant::now();
                }
            }
            if let Some(eng) = engine_weak.upgrade() {
                let tid = tid_cb.clone();
                rt_handle.spawn(async move {
                    eng.update_task_phase(&tid, phase).await;
                });
            }
        });

        let ctx = InstallContext {
            transport: &transport,
            layout: &self.layout,
            pool: &self.download_pool,
            install_queue: &self.install_queue,
            on_phase: &on_phase,
            cancel: &cancel,
        };

        let result = match &manifest {
            AppManifest::Portable(p) => install_portable(&ctx, p, &manifest_dir, &target_dir).await,
            AppManifest::UnityEditor(u) => {
                install_unity(&ctx, u, &manifest_dir, &req.unity_modules, &target_dir).await
            }
            AppManifest::Installer(n) => install_native(&ctx, n, &manifest_dir).await,
        };

        self.cancellations.write().await.remove(&task_id);

        match result {
            Ok(entry) => {
                {
                    let mut state = self.state.write().await;
                    state.installed.insert(req.app_id.clone(), entry);
                    save_state(&self.layout, &state)?;
                }
                self.finish_task(&task_id, TaskPhase::Completed, None).await;
                Ok(())
            }
            Err(err) => {
                let phase = if matches!(
                    err,
                    CoreError::Transport(drydock_transport::TransportError::Cancelled)
                ) {
                    TaskPhase::Cancelled
                } else {
                    TaskPhase::Failed
                };
                self.finish_task(&task_id, phase, Some(err.to_string())).await;
                Err(err)
            }
        }
    }

    pub async fn cancel_task(&self, task_id: &str) {
        if let Some(flag) = self.cancellations.read().await.get(task_id) {
            flag.cancel();
        }
    }

    pub async fn launch_app(&self, app_id: &str) -> Result<(), CoreError> {
        let state = self.state.read().await;
        let manifests = self.manifests.read().await;
        launch_installed_app(app_id, &state, &self.layout, manifests.get(app_id), &[])
    }

    pub async fn uninstall_app(&self, app_id: &str) -> Result<(), CoreError> {
        let mut state = self.state.write().await;
        uninstall_app(app_id, &mut state, &self.layout)?;
        save_state(&self.layout, &state)?;
        drop(state);
        self.publish_snapshot().await;
        Ok(())
    }

    pub async fn relocate_app(&self, app_id: &str, new_dir: &Path) -> Result<(), CoreError> {
        let mut state = self.state.write().await;
        relocate_installed_app(app_id, new_dir, &mut state, &self.layout)?;
        drop(state);
        self.publish_snapshot().await;
        Ok(())
    }

    pub async fn check_prerequisite_installed(&self, app_id: &str) -> bool {
        let manifests = self.manifests.read().await;
        if let Some(AppManifest::Installer(n)) = manifests.get(app_id)
            && let Some(rule) = &n.detect
        {
            return is_detect_rule_satisfied(rule);
        }
        self.state.read().await.installed.contains_key(app_id)
    }

    pub async fn apply_pending_self_update<F>(&self, release_single_instance: F) -> Result<(), CoreError>
    where
        F: FnOnce(),
    {
        let update = self
            .update_available
            .read()
            .await
            .clone()
            .ok_or_else(|| CoreError::Update("no update available".into()))?;
        let transport = self
            .sources
            .read()
            .await
            .primary_connected()
            .ok_or(drydock_transport::TransportError::NoAvailableSource)?;

        download_and_apply_update(
            &transport,
            &update,
            &self.layout,
            &EMBEDDED_UPDATE_PUBLIC_KEY,
            &CancelFlag::new(),
            release_single_instance,
        )
        .await
    }

    async fn update_task_phase(&self, task_id: &str, phase: InstallPhase) {
        let mut tasks = self.tasks.write().await;
        if let Some(t) = tasks.iter_mut().find(|t| t.id == task_id) {
            match phase {
                InstallPhase::Queued => t.phase = TaskPhase::Queued,
                InstallPhase::Downloading {
                    downloaded, total, ..
                } => {
                    t.phase = TaskPhase::Downloading;
                    t.downloaded_bytes = downloaded;
                    t.total_bytes = total;
                }
                InstallPhase::Verifying { .. } => t.phase = TaskPhase::Verifying,
                InstallPhase::Extracting { .. } => t.phase = TaskPhase::Extracting,
                InstallPhase::RunningInstaller { .. } => t.phase = TaskPhase::RunningInstaller,
                InstallPhase::Finalizing => t.phase = TaskPhase::Finalizing,
            }
        }
        drop(tasks);
        self.publish_snapshot().await;
    }

    async fn finish_task(&self, task_id: &str, phase: TaskPhase, error: Option<String>) {
        let mut tasks = self.tasks.write().await;
        if let Some(t) = tasks.iter_mut().find(|t| t.id == task_id) {
            t.phase = phase;
            t.error = error;
        }
        drop(tasks);
        self.publish_snapshot().await;
    }
}

fn load_cached_catalog(layout: &PathLayout) -> (Option<Catalog>, BTreeMap<String, AppManifest>) {
    let cache_dir = layout.manifests_cache_dir();
    let catalog = std::fs::read(cache_dir.join("catalog.json"))
        .ok()
        .and_then(|bytes| Catalog::from_json_bytes(&bytes).ok());

    let mut manifests = BTreeMap::new();
    if let Some(cat) = &catalog {
        for app in &cat.apps {
            if let Ok(bytes) = std::fs::read(cache_dir.join(format!("{}.json", app.id)))
                && let Ok(parsed) = AppManifest::from_json_bytes(&bytes)
            {
                manifests.insert(app.id.clone(), parsed);
            }
        }
    }
    (catalog, manifests)
}
