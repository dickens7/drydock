use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};

use chrono::Utc;
use drydock_manifest::{
    AppManifest, ArtifactFormat, Catalog, CatalogAppSummary, CustomLocalApp, DrydockConfig,
    ExternalUnityEditor, InstalledEntry, LaunchRecord, LocalState, MAX_MANIFEST_BYTES, SourceConfig,
    SourceKind, UiConfig, UnityProjectConfig, sanitize_user_path, validate_rel_path,
};
use drydock_transport::{CancelFlag, SourceHealth, SourceManager, SourceStatus, Transport};
use drydock_win::{
    RecentAppMenuItem, StartMenuApp, extract_file_icons_batch, open_shell_target, scan_start_menu_apps,
};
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
use crate::search::{PinyinKeys, QuickLaunchItem, QuickLaunchKind};
use crate::state_store::{load_config, load_state, save_config, save_state};
use crate::unity_projects::{
    DiscoveredUnityProject, ResolvedUnityEditor, collect_all_local_unity_editors,
    discover_local_unity_projects, discover_unity_hub_editors, effective_project_version,
    guess_unity_version_from_exe_path, is_unity_project_dir, looks_like_unity_version,
    normalize_unity_version, resolve_unity_exe_path, scan_unity_projects_in_workspace,
};
use crate::updater::{
    EMBEDDED_UPDATE_PUBLIC_KEY, UpdateAvailable, check_for_launcher_update, download_and_apply_update,
};

const MAX_CATALOG_ICON_BYTES: usize = 512 * 1024;

#[derive(Debug, Clone)]
pub struct CatalogAppEntry {
    pub summary: CatalogAppSummary,
    pub source_id: String,
    pub source_name: String,
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskPhase {
    Queued,
    Downloading,
    Verifying,
    Extracting,
    RunningInstaller,
    Finalizing,
    Cancelling,
    Completed,
    Failed,
    Cancelled,
}

impl TaskPhase {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone)]
pub struct EngineSnapshot {
    pub config: DrydockConfig,
    pub state: LocalState,
    pub sources: Vec<SourceStatus>,
    pub catalog: Option<Catalog>,
    pub catalog_apps: Vec<CatalogAppEntry>,
    pub manifests: BTreeMap<String, AppManifest>,
    pub start_menu_apps: Vec<StartMenuApp>,
    pub hub_unity_editors: Vec<ResolvedUnityEditor>,
    /// Cached `m_EditorVersion` parsed from `<project>/ProjectSettings/ProjectVersion.txt`, keyed by project ID.
    pub unity_project_versions: BTreeMap<String, String>,
    /// Local icon file or local `.exe` target path per catalog `app_id` (for Store & uninstalled Quick Launch items).
    pub catalog_icon_paths: BTreeMap<String, PathBuf>,
    /// Pre-warmed image bytes (PNG/ICO) keyed by `.exe`, `.lnk`, or cached icon file path.
    pub file_icons: Arc<BTreeMap<PathBuf, Arc<Vec<u8>>>>,
    pub tasks: Vec<TaskInfo>,
    pub update_available: Option<UpdateAvailable>,
    pub last_notice: Option<String>,
}

impl EngineSnapshot {
    /// Zero-I/O resolution of a project's effective Unity version (`preferred_editor_version` override
    /// or cached `ProjectSettings/ProjectVersion.txt` detection).
    pub fn effective_unity_project_version(&self, proj: &UnityProjectConfig) -> Option<String> {
        if let Some(pref) = &proj.preferred_editor_version {
            let norm = normalize_unity_version(pref);
            if !norm.is_empty() {
                return Some(norm);
            }
        }
        self.unity_project_versions.get(&proj.id).cloned()
    }

    /// Returns the cached catalog icon path (or local repo `.exe` path) for `app_id`, if any.
    pub fn catalog_icon_path(&self, app_id: &str) -> Option<PathBuf> {
        self.catalog_icon_paths.get(app_id).cloned()
    }

    /// Returns the best icon source path for an installed app (its installed `.exe` entrypoint
    /// when present, falling back to any cached catalog icon).
    pub fn installed_app_icon_path(
        &self,
        layout: &PathLayout,
        app_id: &str,
        inst: &InstalledEntry,
    ) -> Option<PathBuf> {
        if let Some(rel) = &inst.entrypoint_rel {
            return Some(layout.resolve_stored_path(&inst.install_dir).join(rel));
        }
        self.catalog_icon_path(app_id)
    }
}

#[derive(Debug, Clone)]
pub struct InstallRequest {
    pub app_id: String,
    pub custom_target_dir: Option<PathBuf>,
    pub unity_modules: Vec<String>,
}

/// High-level asynchronous engine coordinating multi-source catalogs, installers,
/// Unity multi-version projects, local/Start Menu apps, launch history, and race-free task snapshots.
pub struct Engine {
    layout: PathLayout,
    config: RwLock<DrydockConfig>,
    state: RwLock<LocalState>,
    sources: RwLock<SourceManager>,
    catalog: RwLock<Option<Catalog>>,
    catalog_apps: RwLock<Vec<CatalogAppEntry>>,
    manifests: RwLock<BTreeMap<String, AppManifest>>,
    start_menu_apps: RwLock<Vec<StartMenuApp>>,
    hub_unity_editors: RwLock<Vec<ResolvedUnityEditor>>,
    unity_project_versions: RwLock<BTreeMap<String, String>>,
    catalog_icon_paths: RwLock<BTreeMap<String, PathBuf>>,
    file_icons: RwLock<BTreeMap<PathBuf, Arc<Vec<u8>>>>,
    tried_icon_paths: StdMutex<BTreeSet<PathBuf>>,
    tasks: StdMutex<Vec<TaskInfo>>,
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

        let (cached_catalog, cached_apps, cached_manifests, cached_icon_paths, cached_icons) =
            load_cached_catalog(&layout);

        let initial_snapshot = EngineSnapshot {
            config: config.clone(),
            state: state.clone(),
            sources: statuses,
            catalog: cached_catalog.clone(),
            catalog_apps: cached_apps.clone(),
            manifests: cached_manifests.clone(),
            start_menu_apps: Vec::new(),
            hub_unity_editors: Vec::new(),
            unity_project_versions: BTreeMap::new(),
            catalog_icon_paths: cached_icon_paths.clone(),
            file_icons: Arc::new(cached_icons.clone()),
            tasks: Vec::new(),
            update_available: None,
            last_notice: None,
        };
        let (snapshot_tx, snapshot_rx) = watch::channel(initial_snapshot);
        let tried_init: BTreeSet<PathBuf> = cached_icons.keys().cloned().collect();

        Ok(Arc::new(Self {
            layout,
            config: RwLock::new(config),
            state: RwLock::new(state),
            sources: RwLock::new(source_mgr),
            catalog: RwLock::new(cached_catalog),
            catalog_apps: RwLock::new(cached_apps),
            manifests: RwLock::new(cached_manifests),
            start_menu_apps: RwLock::new(Vec::new()),
            hub_unity_editors: RwLock::new(Vec::new()),
            unity_project_versions: RwLock::new(BTreeMap::new()),
            catalog_icon_paths: RwLock::new(cached_icon_paths),
            file_icons: RwLock::new(cached_icons),
            tried_icon_paths: StdMutex::new(tried_init),
            tasks: StdMutex::new(Vec::new()),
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
        let tasks = self.tasks.lock().map(|g| g.clone()).unwrap_or_default();
        let icons = Arc::new(self.file_icons.read().await.clone());
        let snap = EngineSnapshot {
            config: self.config.read().await.clone(),
            state: self.state.read().await.clone(),
            sources: self.sources.read().await.statuses(),
            catalog: self.catalog.read().await.clone(),
            catalog_apps: self.catalog_apps.read().await.clone(),
            manifests: self.manifests.read().await.clone(),
            start_menu_apps: self.start_menu_apps.read().await.clone(),
            hub_unity_editors: self.hub_unity_editors.read().await.clone(),
            unity_project_versions: self.unity_project_versions.read().await.clone(),
            catalog_icon_paths: self.catalog_icon_paths.read().await.clone(),
            file_icons: icons,
            tasks,
            update_available: self.update_available.read().await.clone(),
            last_notice: self.last_notice.read().await.clone(),
        };
        let _ = self.snapshot_tx.send(snap);
    }

    pub async fn set_notice(&self, msg: Option<String>) {
        *self.last_notice.write().await = msg;
        self.publish_snapshot().await;
    }

    /// Scans local Windows Unity Hub / Registry directories and refreshes cached `ProjectVersion.txt`
    /// values off the UI render thread.
    pub async fn refresh_unity_editors(&self) {
        let projects = self.config.read().await.unity_projects.clone();
        let (discovered, proj_versions) = tokio::task::spawn_blocking(move || {
            let eds = discover_unity_hub_editors();
            let mut vers = BTreeMap::new();
            for p in projects {
                if let Some(v) = crate::unity_projects::parse_unity_project_version(Path::new(&p.path)) {
                    vers.insert(p.id, v);
                }
            }
            (eds, vers)
        })
        .await
        .unwrap_or_default();
        *self.hub_unity_editors.write().await = discovered;
        *self.unity_project_versions.write().await = proj_versions;
        self.publish_snapshot().await;
        self.refresh_file_icons().await;
    }

    async fn refresh_unity_project_versions(&self) {
        let projects = self.config.read().await.unity_projects.clone();
        let vers = tokio::task::spawn_blocking(move || {
            let mut map = BTreeMap::new();
            for p in projects {
                if let Some(v) = crate::unity_projects::parse_unity_project_version(Path::new(&p.path)) {
                    map.insert(p.id, v);
                }
            }
            map
        })
        .await
        .unwrap_or_default();
        *self.unity_project_versions.write().await = vers;
        self.publish_snapshot().await;
    }

    /// Scans Windows Start Menu `.lnk` shortcuts in a blocking task when enabled.
    pub async fn refresh_start_menu_index(&self) {
        let enabled = self.config.read().await.ui.index_start_menu;
        if !enabled {
            self.start_menu_apps.write().await.clear();
            self.publish_snapshot().await;
            return;
        }
        let scanned = tokio::task::spawn_blocking(scan_start_menu_apps)
            .await
            .unwrap_or_default();
        *self.start_menu_apps.write().await = scanned;
        self.publish_snapshot().await;
        self.refresh_file_icons().await;
    }

    /// Extracts native Windows `.exe` / `.lnk` icons (and reads cached catalog icon files)
    /// asynchronously in the background for all known targets not yet loaded.
    pub async fn refresh_file_icons(&self) {
        let candidates = self.collect_icon_candidates().await;
        let pending: Vec<PathBuf> = {
            let Ok(mut tried) = self.tried_icon_paths.lock() else {
                return;
            };
            candidates
                .into_iter()
                .filter(|p| !p.as_os_str().is_empty() && tried.insert(p.clone()))
                .collect()
        };
        if pending.is_empty() {
            return;
        }

        let mut direct_images = Vec::new();
        let mut shell_targets = Vec::new();
        for path in pending {
            if is_direct_image_ext(&path) {
                direct_images.push(path);
            } else {
                shell_targets.push(path);
            }
        }

        let mut newly_loaded: Vec<(PathBuf, Vec<u8>)> = Vec::new();
        if !direct_images.is_empty() {
            let read_imgs = tokio::task::spawn_blocking(move || {
                direct_images
                    .into_iter()
                    .filter_map(|p| {
                        let meta = std::fs::metadata(&p).ok()?;
                        if meta.is_file() && meta.len() > 0 && meta.len() <= MAX_CATALOG_ICON_BYTES as u64 {
                            let bytes = std::fs::read(&p).ok()?;
                            Some((p, bytes))
                        } else {
                            None
                        }
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            newly_loaded.extend(read_imgs);
        }

        if !shell_targets.is_empty() {
            for (path, png_opt) in extract_file_icons_batch(shell_targets).await {
                if let Some(bytes) = png_opt
                    && !bytes.is_empty()
                {
                    newly_loaded.push((path, bytes));
                }
            }
        }

        if !newly_loaded.is_empty() {
            {
                let mut icons = self.file_icons.write().await;
                for (path, bytes) in newly_loaded {
                    icons.insert(path, Arc::new(bytes));
                }
            }
            self.publish_snapshot().await;
        }
    }

    async fn collect_icon_candidates(&self) -> Vec<PathBuf> {
        let cfg = self.config.read().await;
        let state = self.state.read().await;
        let hub = self.hub_unity_editors.read().await;
        let sm = self.start_menu_apps.read().await;
        let cat_icons = self.catalog_icon_paths.read().await;

        let mut out = Vec::new();
        for inst in state.installed.values() {
            if let Some(rel) = &inst.entrypoint_rel {
                out.push(self.layout.resolve_stored_path(&inst.install_dir).join(rel));
            }
        }
        for p in cat_icons.values() {
            out.push(p.clone());
        }
        for custom in &cfg.custom_apps {
            out.push(PathBuf::from(&custom.exe_path));
        }
        for item in sm.iter() {
            out.push(item.shortcut_path.clone());
        }
        for ed in collect_all_local_unity_editors(&cfg, &state, &self.layout, &hub) {
            out.push(ed.exe_path);
        }
        out
    }

    /// Probes all configured sources (without auto-popping SMB dialogs) and merges
    /// `catalog.json` + all app manifests across every connected source in priority order.
    pub async fn refresh_catalog(&self) -> Result<(), CoreError> {
        let statuses = self.sources.write().await.probe_all().await;
        let connected = self.sources.read().await.all_connected();
        if connected.is_empty() {
            self.record_offline_notice(&statuses).await;
            self.publish_snapshot().await;
            self.refresh_file_icons().await;
            return Ok(());
        }

        let cache_dir = self.layout.manifests_cache_dir();
        let icons_cache_dir = cache_dir.join("icons");
        let _ = std::fs::create_dir_all(&icons_cache_dir);
        let mut primary_catalog: Option<Catalog> = None;
        let mut merged_apps: Vec<CatalogAppEntry> = Vec::new();
        let mut seen_ids: BTreeSet<String> = BTreeSet::new();
        let mut loaded_manifests: BTreeMap<String, AppManifest> = BTreeMap::new();
        let mut loaded_icon_paths: BTreeMap<String, PathBuf> = BTreeMap::new();
        let mut checked_update = false;

        for (src_cfg, transport) in &connected {
            let Ok(catalog_bytes) = transport.read_bytes("catalog.json", MAX_MANIFEST_BYTES).await else {
                continue;
            };
            let Ok(cat) = Catalog::from_json_bytes(&catalog_bytes) else {
                continue;
            };

            if primary_catalog.is_none() {
                let _ = std::fs::write(cache_dir.join("catalog.json"), &catalog_bytes);
                primary_catalog = Some(cat.clone());
            }

            if !checked_update && cat.launcher.is_some() {
                self.maybe_check_self_update(transport, &cat).await;
                checked_update = true;
            }

            let source_label = if src_cfg.name.trim().is_empty() {
                cat.repo_name.clone()
            } else {
                src_cfg.name.clone()
            };

            Self::merge_source_apps(
                src_cfg,
                transport,
                &cat,
                &source_label,
                &cache_dir,
                &mut seen_ids,
                &mut merged_apps,
                &mut loaded_manifests,
                &mut loaded_icon_paths,
            )
            .await;
        }

        *self.catalog.write().await = primary_catalog;
        *self.catalog_apps.write().await = merged_apps;
        *self.manifests.write().await = loaded_manifests;
        *self.catalog_icon_paths.write().await = loaded_icon_paths;
        *self.last_notice.write().await = None;
        self.publish_snapshot().await;
        self.refresh_file_icons().await;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn merge_source_apps(
        src_cfg: &SourceConfig,
        transport: &Arc<dyn Transport>,
        catalog: &Catalog,
        source_name: &str,
        cache_dir: &Path,
        seen_ids: &mut BTreeSet<String>,
        merged_apps: &mut Vec<CatalogAppEntry>,
        loaded_manifests: &mut BTreeMap<String, AppManifest>,
        loaded_icon_paths: &mut BTreeMap<String, PathBuf>,
    ) {
        let icons_dir = cache_dir.join("icons");
        for summary in &catalog.apps {
            if !seen_ids.insert(summary.id.clone()) {
                continue;
            }
            let mut parsed_opt: Option<AppManifest> = None;
            if let Ok(bytes) = transport.read_bytes(&summary.manifest, MAX_MANIFEST_BYTES).await
                && let Ok(parsed) = AppManifest::from_json_bytes(&bytes)
            {
                let _ = std::fs::write(cache_dir.join(format!("{}.json", summary.id)), &bytes);
                loaded_manifests.insert(summary.id.clone(), parsed.clone());
                parsed_opt = Some(parsed);
            }

            if let Some(icon_rel) = &summary.icon
                && validate_rel_path(icon_rel).is_ok()
            {
                let ext = icon_extension_or_png(icon_rel);
                let cached_icon = icons_dir.join(format!("{}.{ext}", summary.id));
                if !cached_icon.is_file()
                    && let Ok(icon_bytes) = transport.read_bytes(icon_rel, MAX_CATALOG_ICON_BYTES).await
                    && !icon_bytes.is_empty()
                {
                    let _ = std::fs::write(&cached_icon, &icon_bytes);
                }
                if cached_icon.is_file() {
                    loaded_icon_paths.insert(summary.id.clone(), cached_icon);
                }
            } else if matches!(src_cfg.kind, SourceKind::Local | SourceKind::Smb)
                && let Some(AppManifest::Portable(p)) = &parsed_opt
                && let Some(rel) = p.releases.first()
                && rel.artifact.format == ArtifactFormat::RawExe
                && validate_rel_path(&rel.artifact.url).is_ok()
            {
                let manifest_parent = Path::new(&summary.manifest)
                    .parent()
                    .unwrap_or_else(|| Path::new(""));
                let direct_exe = Path::new(&src_cfg.url)
                    .join(manifest_parent)
                    .join(&rel.artifact.url);
                loaded_icon_paths.insert(summary.id.clone(), direct_exe);
            }

            merged_apps.push(CatalogAppEntry {
                summary: summary.clone(),
                source_id: src_cfg.id.clone(),
                source_name: source_name.to_owned(),
            });
        }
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
                Some("尚未配置分发源，请前往“设置与分发源”添加本地、SMB 或 HTTP 源。".into());
        }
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

    /// Updates `DrydockConfig`, persists `config.toml`, rebuilds `SourceManager`, and publishes.
    pub async fn update_config(&self, mut new_cfg: DrydockConfig) -> Result<(), CoreError> {
        new_cfg.downloads.max_concurrent = new_cfg.downloads.max_concurrent.clamp(1, 4);
        new_cfg.paths.default_install_root = sanitize_user_path(&new_cfg.paths.default_install_root);
        for src in &mut new_cfg.sources {
            src.url = sanitize_user_path(&src.url);
        }
        save_config(&self.layout, &new_cfg)?;
        self.download_pool.set_limit(new_cfg.downloads.max_concurrent);
        *self.sources.write().await = SourceManager::from_configs(new_cfg.sources.clone());
        *self.config.write().await = new_cfg;
        self.publish_snapshot().await;
        Ok(())
    }

    pub async fn update_ui_config(&self, ui: UiConfig) -> Result<(), CoreError> {
        let mut cfg = self.config.read().await.clone();
        let index_changed = cfg.ui.index_start_menu != ui.index_start_menu;
        cfg.ui = ui;
        self.update_config(cfg).await?;
        if index_changed {
            self.refresh_start_menu_index().await;
        }
        Ok(())
    }

    pub async fn add_or_update_source(&self, mut source: SourceConfig) -> Result<(), CoreError> {
        source.url = sanitize_user_path(&source.url);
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

    pub async fn add_custom_app(&self, mut app: CustomLocalApp) -> Result<(), CoreError> {
        app.exe_path = sanitize_user_path(&app.exe_path);
        app.working_dir = app
            .working_dir
            .map(|d| sanitize_user_path(&d))
            .filter(|s| !s.is_empty());
        let mut cfg = self.config.read().await.clone();
        if let Some(existing) = cfg.custom_apps.iter_mut().find(|a| a.id == app.id) {
            *existing = app;
        } else {
            cfg.custom_apps.push(app);
        }
        self.update_config(cfg).await?;
        self.refresh_file_icons().await;
        Ok(())
    }

    pub async fn remove_custom_app(&self, app_id: &str) -> Result<(), CoreError> {
        let mut cfg = self.config.read().await.clone();
        cfg.custom_apps.retain(|a| a.id != app_id);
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

    /// Installs or upgrades an application from its owning connected source.
    pub async fn install_app(self: &Arc<Self>, req: InstallRequest) -> Result<(), CoreError> {
        let (summary_manifest_path, owning_source_id, manifest) =
            self.resolve_install_meta(&req.app_id).await?;
        let transport = self.resolve_transport_for(owning_source_id.as_deref()).await?;

        let manifest_dir = Path::new(&summary_manifest_path)
            .parent()
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();

        let target_dir = match req.custom_target_dir {
            Some(dir) => PathBuf::from(sanitize_user_path(&dir.to_string_lossy())),
            None => self.default_install_dir_for(&req.app_id).await?,
        };

        if !matches!(manifest, AppManifest::Installer(_)) {
            let state = self.state.read().await;
            self.layout
                .validate_install_target(&req.app_id, &target_dir, &state)?;
        }

        let task_id = format!("{}-{}", req.app_id, Utc::now().timestamp_millis());
        let cancel = CancelFlag::new();
        self.cancellations
            .write()
            .await
            .insert(task_id.clone(), cancel.clone());

        if let Ok(mut tasks) = self.tasks.lock() {
            tasks.push(TaskInfo {
                id: task_id.clone(),
                app_id: req.app_id.clone(),
                title: manifest.name().to_owned(),
                phase: TaskPhase::Queued,
                downloaded_bytes: 0,
                total_bytes: None,
                error: None,
            });
        }
        self.publish_snapshot().await;

        let on_phase = self.build_phase_callback(&task_id);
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
        self.finalize_install_result(&task_id, &req.app_id, result).await
    }

    async fn resolve_install_meta(
        &self,
        app_id: &str,
    ) -> Result<(String, Option<String>, AppManifest), CoreError> {
        let catalog_apps = self.catalog_apps.read().await;
        let entry = catalog_apps.iter().find(|a| a.summary.id == app_id);
        let summary_path = entry
            .map(|a| a.summary.manifest.clone())
            .unwrap_or_else(|| format!("apps/{app_id}/manifest.json"));
        let source_id = entry.map(|a| a.source_id.clone());

        let manifests = self.manifests.read().await;
        let manifest = manifests
            .get(app_id)
            .cloned()
            .ok_or_else(|| CoreError::InstallFailed(format!("manifest for `{app_id}` is not loaded")))?;
        Ok((summary_path, source_id, manifest))
    }

    async fn resolve_transport_for(&self, source_id: Option<&str>) -> Result<Arc<dyn Transport>, CoreError> {
        let mgr = self.sources.read().await;
        if let Some(sid) = source_id
            && let Some(t) = mgr.transport_by_id(sid)
        {
            return Ok(t);
        }
        mgr.primary_connected()
            .ok_or_else(|| drydock_transport::TransportError::NoAvailableSource.into())
    }

    fn build_phase_callback(self: &Arc<Self>, task_id: &str) -> Arc<PhaseCallback> {
        let engine_weak = Arc::downgrade(self);
        let tid_cb = task_id.to_owned();
        let rt_handle = tokio::runtime::Handle::current();
        let last_emit = Arc::new(StdMutex::new(
            std::time::Instant::now()
                .checked_sub(std::time::Duration::from_secs(1))
                .unwrap_or_else(std::time::Instant::now),
        ));

        Arc::new(move |phase: InstallPhase| {
            let should_publish = match &phase {
                InstallPhase::Downloading {
                    downloaded, total, ..
                } => {
                    let finished = total.is_some_and(|t| *downloaded >= t);
                    if finished {
                        true
                    } else if let Ok(mut guard) = last_emit.lock() {
                        if guard.elapsed() >= std::time::Duration::from_millis(100) {
                            *guard = std::time::Instant::now();
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                }
                _ => true,
            };

            if let Some(eng) = engine_weak.upgrade() {
                // Synchronous in-place mutation preserves strict phase ordering and
                // guarantees terminal states (`Completed`/`Failed`/`Cancelled`) are never overwritten.
                eng.apply_task_phase_sync(&tid_cb, phase);
                if should_publish {
                    rt_handle.spawn(async move {
                        eng.publish_snapshot().await;
                    });
                }
            }
        })
    }

    fn apply_task_phase_sync(&self, task_id: &str, phase: InstallPhase) {
        if let Ok(mut tasks) = self.tasks.lock()
            && let Some(t) = tasks.iter_mut().find(|t| t.id == task_id)
        {
            if t.phase.is_terminal() {
                return;
            }
            match phase {
                InstallPhase::Queued => t.phase = TaskPhase::Queued,
                InstallPhase::Downloading {
                    downloaded, total, ..
                } => {
                    if t.phase != TaskPhase::Cancelling {
                        t.phase = TaskPhase::Downloading;
                    }
                    t.downloaded_bytes = downloaded;
                    t.total_bytes = total;
                }
                InstallPhase::Verifying { .. } => {
                    if t.phase != TaskPhase::Cancelling {
                        t.phase = TaskPhase::Verifying;
                    }
                }
                InstallPhase::Extracting { .. } => {
                    if t.phase != TaskPhase::Cancelling {
                        t.phase = TaskPhase::Extracting;
                    }
                }
                InstallPhase::RunningInstaller { .. } => {
                    if t.phase != TaskPhase::Cancelling {
                        t.phase = TaskPhase::RunningInstaller;
                    }
                }
                InstallPhase::Finalizing => {
                    if t.phase != TaskPhase::Cancelling {
                        t.phase = TaskPhase::Finalizing;
                    }
                }
            }
        }
    }

    async fn finalize_install_result(
        &self,
        task_id: &str,
        app_id: &str,
        result: Result<drydock_manifest::InstalledEntry, CoreError>,
    ) -> Result<(), CoreError> {
        match result {
            Ok(entry) => {
                if let Some(rel) = &entry.entrypoint_rel {
                    let exe_path = self.layout.resolve_stored_path(&entry.install_dir).join(rel);
                    if let Ok(mut tried) = self.tried_icon_paths.lock() {
                        tried.remove(&exe_path);
                    }
                }
                {
                    let mut state = self.state.write().await;
                    state.installed.insert(app_id.to_owned(), entry);
                    save_state(&self.layout, &state)?;
                }
                self.finish_task(task_id, TaskPhase::Completed, None).await;
                self.refresh_file_icons().await;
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
                let msg = if phase == TaskPhase::Cancelled {
                    None
                } else {
                    Some(err.to_string())
                };
                self.finish_task(task_id, phase, msg).await;
                Err(err)
            }
        }
    }

    pub async fn cancel_task(&self, task_id: &str) {
        let had_active = if let Some(flag) = self.cancellations.read().await.get(task_id) {
            flag.cancel();
            true
        } else {
            false
        };

        if let Ok(mut tasks) = self.tasks.lock()
            && let Some(t) = tasks.iter_mut().find(|t| t.id == task_id)
            && !t.phase.is_terminal()
        {
            t.phase = if had_active {
                TaskPhase::Cancelling
            } else {
                TaskPhase::Cancelled
            };
        }
        self.publish_snapshot().await;
    }

    pub async fn remove_task(&self, task_id: &str) {
        if let Ok(mut tasks) = self.tasks.lock() {
            tasks.retain(|t| t.id != task_id || !t.phase.is_terminal());
        }
        self.publish_snapshot().await;
    }

    pub async fn clear_finished_tasks(&self) {
        if let Ok(mut tasks) = self.tasks.lock() {
            tasks.retain(|t| !t.phase.is_terminal());
        }
        self.publish_snapshot().await;
    }

    async fn record_launch_key(&self, key: &str) {
        let mut state = self.state.write().await;
        let rec = state
            .launch_history
            .entry(key.to_owned())
            .or_insert(LaunchRecord {
                last_launched_at: Utc::now(),
                launch_count: 0,
            });
        rec.last_launched_at = Utc::now();
        rec.launch_count = rec.launch_count.saturating_add(1);
        let _ = save_state(&self.layout, &state);
        drop(state);
        self.publish_snapshot().await;
    }

    pub async fn launch_app(&self, app_id: &str) -> Result<(), CoreError> {
        {
            let state = self.state.read().await;
            let manifests = self.manifests.read().await;
            launch_installed_app(app_id, &state, &self.layout, manifests.get(app_id), &[])?;
        }
        self.record_launch_key(&format!("drydock:{app_id}")).await;
        Ok(())
    }

    pub async fn launch_custom_app(&self, custom_id: &str) -> Result<(), CoreError> {
        let app = self
            .config
            .read()
            .await
            .custom_apps
            .iter()
            .find(|a| a.id == custom_id)
            .cloned()
            .ok_or_else(|| CoreError::NotInstalled(custom_id.to_owned()))?;
        let exe = PathBuf::from(&app.exe_path);
        let wd = app.working_dir.as_deref().map(PathBuf::from);
        open_shell_target(&exe, &app.args, wd.as_deref())?;
        self.record_launch_key(&format!("custom:{custom_id}")).await;
        Ok(())
    }

    pub async fn launch_start_menu_app(&self, sm_id: &str) -> Result<(), CoreError> {
        let app = self
            .start_menu_apps
            .read()
            .await
            .iter()
            .find(|a| a.id == sm_id)
            .cloned()
            .ok_or_else(|| CoreError::NotInstalled(sm_id.to_owned()))?;
        open_shell_target(&app.shortcut_path, &[], None)?;
        self.record_launch_key(sm_id).await;
        Ok(())
    }

    pub async fn toggle_hide_start_menu_app(&self, sm_id: &str) -> Result<(), CoreError> {
        let mut cfg = self.config.read().await.clone();
        if let Some(pos) = cfg.hidden_start_menu_ids.iter().position(|id| id == sm_id) {
            cfg.hidden_start_menu_ids.remove(pos);
        } else {
            cfg.hidden_start_menu_ids.push(sm_id.to_owned());
        }
        self.update_config(cfg).await
    }

    pub async fn toggle_pin_quick_key(&self, key: &str) -> Result<(), CoreError> {
        let mut cfg = self.config.read().await.clone();
        if let Some(pos) = cfg.pinned_quick_keys.iter().position(|k| k == key) {
            cfg.pinned_quick_keys.remove(pos);
        } else {
            cfg.pinned_quick_keys.push(key.to_owned());
        }
        self.update_config(cfg).await
    }

    pub async fn add_unity_project(&self, project_dir: &Path) -> Result<UnityProjectConfig, CoreError> {
        let clean = PathBuf::from(sanitize_user_path(&project_dir.to_string_lossy()));
        if !is_unity_project_dir(&clean) {
            return Err(CoreError::InstallFailed(format!(
                "`{}` 不是有效的 Unity 项目目录（缺少 ProjectSettings/ProjectVersion.txt）",
                clean.display()
            )));
        }
        let path_str = clean.display().to_string();
        let name = clean
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| path_str.clone());

        let mut cfg = self.config.read().await.clone();
        let path_key = normalize_project_path(&path_str);
        if let Some(existing) = cfg
            .unity_projects
            .iter()
            .find(|p| normalize_project_path(&p.path) == path_key)
            .cloned()
        {
            return Ok(existing);
        }

        let entry = UnityProjectConfig {
            id: format!("uproj-{}", Utc::now().timestamp_millis()),
            name,
            path: path_str,
            preferred_editor_version: None,
            extra_args: Vec::new(),
            notes: String::new(),
            tags: vec!["unity".to_owned()],
        };
        cfg.unity_projects.push(entry.clone());
        self.update_config(cfg).await?;
        self.refresh_unity_project_versions().await;
        Ok(entry)
    }

    pub async fn import_unity_workspace(&self, workspace_dir: &Path) -> Result<usize, CoreError> {
        let root = PathBuf::from(sanitize_user_path(&workspace_dir.to_string_lossy()));
        let discovered = tokio::task::spawn_blocking(move || scan_unity_projects_in_workspace(&root))
            .await
            .unwrap_or_default();
        self.merge_discovered_unity_projects(discovered).await
    }

    /// Automatically discovers Unity projects known on this machine (Registry recent projects,
    /// Unity Hub `projects-v1.json`, `projectDir.json`, etc.) and imports any new ones.
    pub async fn auto_discover_unity_projects(&self) -> Result<usize, CoreError> {
        let discovered = tokio::task::spawn_blocking(discover_local_unity_projects)
            .await
            .unwrap_or_default();
        self.merge_discovered_unity_projects(discovered).await
    }

    async fn merge_discovered_unity_projects(
        &self,
        discovered: Vec<DiscoveredUnityProject>,
    ) -> Result<usize, CoreError> {
        let mut cfg = self.config.read().await.clone();
        let mut added = 0usize;
        let base_ts = Utc::now().timestamp_millis();
        for (idx, item) in discovered.into_iter().enumerate() {
            let path_str = item.path.display().to_string();
            let norm_key = normalize_project_path(&path_str);
            let already_exists = cfg
                .unity_projects
                .iter()
                .any(|p| normalize_project_path(&p.path) == norm_key);
            if already_exists {
                continue;
            }
            cfg.unity_projects.push(UnityProjectConfig {
                id: format!("uproj-{}-{idx}", base_ts),
                name: item.name,
                path: path_str,
                preferred_editor_version: None,
                extra_args: Vec::new(),
                notes: String::new(),
                tags: vec!["unity".to_owned()],
            });
            added += 1;
        }
        if added > 0 {
            self.update_config(cfg).await?;
            self.refresh_unity_project_versions().await;
        }
        Ok(added)
    }

    pub async fn update_unity_project(&self, mut updated: UnityProjectConfig) -> Result<(), CoreError> {
        updated.path = sanitize_user_path(&updated.path);
        updated.preferred_editor_version = updated
            .preferred_editor_version
            .map(|s| normalize_unity_version(&s))
            .filter(|s| !s.is_empty());
        if updated
            .preferred_editor_version
            .as_deref()
            .is_some_and(|version| !looks_like_unity_version(version))
        {
            return Err(CoreError::InstallFailed(
                "Unity 版本格式无效，请选择检测到的编辑器版本".into(),
            ));
        }
        let mut cfg = self.config.read().await.clone();
        if let Some(slot) = cfg.unity_projects.iter_mut().find(|p| p.id == updated.id) {
            *slot = updated;
        } else {
            cfg.unity_projects.push(updated);
        }
        self.update_config(cfg).await?;
        self.refresh_unity_project_versions().await;
        Ok(())
    }

    pub async fn remove_unity_project(&self, project_id: &str) -> Result<(), CoreError> {
        let mut cfg = self.config.read().await.clone();
        cfg.unity_projects.retain(|p| p.id != project_id);
        self.unity_project_versions.write().await.remove(project_id);
        self.update_config(cfg).await
    }

    pub async fn add_external_unity_editor(
        &self,
        version: String,
        exe_path: String,
    ) -> Result<String, CoreError> {
        let raw_exe = sanitize_user_path(&exe_path);
        if raw_exe.is_empty() {
            return Err(CoreError::InstallFailed(
                "请填写 Unity.exe 路径或 Unity 安装目录".into(),
            ));
        }
        let resolved_exe = resolve_unity_exe_path(Path::new(&raw_exe)).ok_or_else(|| {
            CoreError::InstallFailed(format!(
                "在 `{raw_exe}` 未找到 Unity.exe，请选择有效的 Unity.exe 或安装目录"
            ))
        })?;
        let norm_ver = {
            let v = normalize_unity_version(&version);
            if !v.is_empty() {
                v
            } else {
                guess_unity_version_from_exe_path(&resolved_exe).unwrap_or_default()
            }
        };
        if !looks_like_unity_version(&norm_ver) {
            return Err(CoreError::InstallFailed(
                "无法识别有效的 Unity 版本号，请填写版本号（如 6000.7.1f1）".into(),
            ));
        }
        let exe_str = resolved_exe.display().to_string();
        let mut cfg = self.config.read().await.clone();
        if let Some(existing) = cfg
            .external_unity_editors
            .iter_mut()
            .find(|e| normalize_unity_version(&e.version) == norm_ver)
        {
            existing.version = norm_ver.clone();
            existing.exe_path = exe_str;
        } else {
            cfg.external_unity_editors.push(ExternalUnityEditor {
                version: norm_ver.clone(),
                exe_path: exe_str,
            });
        }
        self.update_config(cfg).await?;
        self.refresh_file_icons().await;
        Ok(norm_ver)
    }

    pub async fn remove_external_unity_editor(&self, version: &str) -> Result<(), CoreError> {
        let wanted = normalize_unity_version(version);
        let mut cfg = self.config.read().await.clone();
        cfg.external_unity_editors
            .retain(|e| normalize_unity_version(&e.version) != wanted);
        self.update_config(cfg).await
    }

    pub async fn open_unity_project(&self, project_id: &str) -> Result<(), CoreError> {
        let (project, editors) = {
            let cfg = self.config.read().await;
            let state = self.state.read().await;
            let hub = self.hub_unity_editors.read().await;
            let project = cfg
                .unity_projects
                .iter()
                .find(|p| p.id == project_id)
                .cloned()
                .ok_or_else(|| CoreError::NotInstalled(project_id.to_owned()))?;
            let editors = collect_all_local_unity_editors(&cfg, &state, &self.layout, &hub);
            (project, editors)
        };

        let wanted_ver = effective_project_version(&project).ok_or_else(|| {
            CoreError::InstallFailed(format!(
                "无法读取 `{}` 的 ProjectVersion.txt，请在 `···` 中手动指定 Unity 版本",
                project.name
            ))
        })?;

        let editor = editors.iter().find(|e| e.version == wanted_ver).ok_or_else(|| {
            CoreError::InstallFailed(format!(
                "本机未找到 Unity {wanted_ver}，请先从分发源安装或添加已有 Unity.exe"
            ))
        })?;

        let exe_to_run = resolve_unity_exe_path(&editor.exe_path).ok_or_else(|| {
            CoreError::InstallFailed(format!(
                "Unity {} 可执行文件不存在：`{}`，请在编辑器列表中更新 Unity.exe 路径",
                editor.version,
                editor.exe_path.display()
            ))
        })?;

        let mut args = vec!["-projectPath".to_owned(), project.path.clone()];
        args.extend(project.extra_args.clone());
        open_shell_target(&exe_to_run, &args, Some(Path::new(&project.path)))?;
        self.record_launch_key(&format!("unityproj:{project_id}")).await;
        Ok(())
    }

    /// Dispatches a unified Quick Launcher / tray menu key
    /// (`drydock:<id>`, `custom:<id>`, `startmenu:<id>`, `unityproj:<id>`).
    pub async fn launch_quick_key(&self, key: &str) -> Result<(), CoreError> {
        if let Some(id) = key.strip_prefix("drydock:") {
            self.launch_app(id).await
        } else if let Some(id) = key.strip_prefix("custom:") {
            self.launch_custom_app(id).await
        } else if let Some(id) = key.strip_prefix("unityproj:") {
            self.open_unity_project(id).await
        } else if key.starts_with("startmenu:") {
            self.launch_start_menu_app(key).await
        } else {
            self.launch_app(key).await
        }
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
        let clean = PathBuf::from(sanitize_user_path(&new_dir.to_string_lossy()));
        let mut state = self.state.write().await;
        relocate_installed_app(app_id, &clean, &mut state, &self.layout)?;
        drop(state);
        self.publish_snapshot().await;
        self.refresh_file_icons().await;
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

    async fn finish_task(&self, task_id: &str, phase: TaskPhase, error: Option<String>) {
        if let Ok(mut tasks) = self.tasks.lock()
            && let Some(t) = tasks.iter_mut().find(|t| t.id == task_id)
        {
            t.phase = phase;
            t.error = error;
            if phase == TaskPhase::Completed
                && let Some(total) = t.total_bytes
            {
                t.downloaded_bytes = total;
            }
        }
        self.publish_snapshot().await;
    }
}

fn normalize_project_path(path: &str) -> String {
    path.trim()
        .trim_end_matches(['\\', '/'])
        .replace('/', "\\")
        .to_ascii_lowercase()
}

/// Builds the unified searchable Quick Launcher item list (Unity projects, Drydock installed apps,
/// custom local `.exe` apps, non-hidden Windows Start Menu shortcuts, and uninstalled catalog apps)
/// with Pinyin keys, pin status, and native icon source paths.
pub fn build_quick_launch_items(snapshot: &EngineSnapshot, layout: &PathLayout) -> Vec<QuickLaunchItem> {
    let pinned_set: BTreeSet<&str> = snapshot
        .config
        .pinned_quick_keys
        .iter()
        .map(String::as_str)
        .collect();
    let hidden_sm: BTreeSet<&str> = snapshot
        .config
        .hidden_start_menu_ids
        .iter()
        .map(String::as_str)
        .collect();

    let mut items = Vec::new();
    append_unity_project_quick_items(snapshot, layout, &pinned_set, &mut items);
    append_drydock_quick_items(snapshot, layout, &pinned_set, &mut items);
    append_custom_and_start_menu_items(snapshot, &pinned_set, &hidden_sm, &mut items);
    items
}

fn append_unity_project_quick_items(
    snapshot: &EngineSnapshot,
    layout: &PathLayout,
    pinned_set: &BTreeSet<&str>,
    items: &mut Vec<QuickLaunchItem>,
) {
    let editors = collect_all_local_unity_editors(
        &snapshot.config,
        &snapshot.state,
        layout,
        &snapshot.hub_unity_editors,
    );
    let fallback_unity_icon = editors.first().map(|e| e.exe_path.clone());

    for proj in &snapshot.config.unity_projects {
        let key = format!("unityproj:{}", proj.id);
        let hist = snapshot.state.launch_history.get(&key);
        let ver = snapshot
            .effective_unity_project_version(proj)
            .unwrap_or_else(|| "未知版本".to_owned());
        let icon_path = editors
            .iter()
            .find(|e| e.version == ver)
            .map(|e| e.exe_path.clone())
            .or_else(|| fallback_unity_icon.clone());
        let source_label = format!("Unity {ver}");
        let subtitle = if proj.notes.trim().is_empty() {
            format!("Unity {ver} · {}", proj.path)
        } else {
            format!("Unity {ver} · {} · {}", proj.notes, proj.path)
        };
        let mut extras: Vec<&str> = vec!["unity", &ver, &proj.path, &proj.notes];
        for t in &proj.tags {
            extras.push(t.as_str());
        }
        items.push(QuickLaunchItem {
            pinned: pinned_set.contains(key.as_str()),
            key,
            app_id: proj.id.clone(),
            name: proj.name.clone(),
            subtitle,
            category: "Unity 项目".to_owned(),
            source_label,
            kind: QuickLaunchKind::UnityProject,
            tags: proj.tags.clone(),
            launch_count: hist.map_or(0, |h| h.launch_count),
            last_launched_ms: hist.map_or(0, |h| h.last_launched_at.timestamp_millis()),
            open_dir_path: Some(PathBuf::from(&proj.path)),
            icon_path,
            search_keys: PinyinKeys::build(&proj.name, &extras),
        });
    }
}

fn append_drydock_quick_items(
    snapshot: &EngineSnapshot,
    layout: &PathLayout,
    pinned_set: &BTreeSet<&str>,
    items: &mut Vec<QuickLaunchItem>,
) {
    let mut seen_drydock: BTreeSet<String> = BTreeSet::new();

    for entry in &snapshot.catalog_apps {
        let app = &entry.summary;
        seen_drydock.insert(app.id.clone());
        let key = format!("drydock:{}", app.id);
        let hist = snapshot.state.launch_history.get(&key);
        let installed = snapshot.state.installed.get(&app.id);

        let (kind, subtitle, open_dir_path, icon_path) = if let Some(inst) = installed {
            let dir = layout.resolve_stored_path(&inst.install_dir);
            let icon = snapshot.installed_app_icon_path(layout, &app.id, inst);
            (
                QuickLaunchKind::DrydockInstalled,
                format!("已安装 v{} · {}", inst.version, dir.display()),
                Some(dir),
                icon,
            )
        } else {
            (
                QuickLaunchKind::DrydockCatalog,
                format!("未安装 v{} · 来自 {}", app.latest_version, entry.source_name),
                None,
                snapshot.catalog_icon_path(&app.id),
            )
        };

        let mut extras: Vec<&str> = vec![&app.id, &app.category, &entry.source_name];
        for t in &app.tags {
            extras.push(t.as_str());
        }

        items.push(QuickLaunchItem {
            pinned: pinned_set.contains(key.as_str()),
            key,
            app_id: app.id.clone(),
            name: app.name.clone(),
            subtitle,
            category: app.category.clone(),
            source_label: entry.source_name.clone(),
            kind,
            tags: app.tags.clone(),
            launch_count: hist.map_or(0, |h| h.launch_count),
            last_launched_ms: hist.map_or(0, |h| h.last_launched_at.timestamp_millis()),
            open_dir_path,
            icon_path,
            search_keys: PinyinKeys::build(&app.name, &extras),
        });
    }

    for (id, inst) in &snapshot.state.installed {
        if seen_drydock.contains(id) {
            continue;
        }
        let key = format!("drydock:{id}");
        let hist = snapshot.state.launch_history.get(&key);
        let dir = layout.resolve_stored_path(&inst.install_dir);
        let icon_path = snapshot.installed_app_icon_path(layout, id, inst);
        let name = snapshot
            .manifests
            .get(id)
            .map(|m| m.name().to_owned())
            .unwrap_or_else(|| id.clone());
        let extras = [id.as_str(), "offline", "离线"];
        items.push(QuickLaunchItem {
            pinned: pinned_set.contains(key.as_str()),
            key,
            app_id: id.clone(),
            name: name.clone(),
            subtitle: format!("已安装 v{} · {}", inst.version, dir.display()),
            category: "本地已装".to_owned(),
            source_label: "本地已装".to_owned(),
            kind: QuickLaunchKind::DrydockInstalled,
            tags: vec![],
            launch_count: hist.map_or(0, |h| h.launch_count),
            last_launched_ms: hist.map_or(0, |h| h.last_launched_at.timestamp_millis()),
            open_dir_path: Some(dir),
            icon_path,
            search_keys: PinyinKeys::build(&name, &extras),
        });
    }
}

fn append_custom_and_start_menu_items(
    snapshot: &EngineSnapshot,
    pinned_set: &BTreeSet<&str>,
    hidden_sm: &BTreeSet<&str>,
    items: &mut Vec<QuickLaunchItem>,
) {
    for custom in &snapshot.config.custom_apps {
        let key = format!("custom:{}", custom.id);
        let hist = snapshot.state.launch_history.get(&key);
        let exe_path = PathBuf::from(&custom.exe_path);
        let open_dir = exe_path.parent().map(Path::to_path_buf);
        let mut extras: Vec<&str> = vec![&custom.id, &custom.category, "自定义", "local"];
        for t in &custom.tags {
            extras.push(t.as_str());
        }
        items.push(QuickLaunchItem {
            pinned: pinned_set.contains(key.as_str()),
            key,
            app_id: custom.id.clone(),
            name: custom.name.clone(),
            subtitle: custom.exe_path.clone(),
            category: custom.category.clone(),
            source_label: "本机自定义".to_owned(),
            kind: QuickLaunchKind::CustomLocal,
            tags: custom.tags.clone(),
            launch_count: hist.map_or(0, |h| h.launch_count),
            last_launched_ms: hist.map_or(0, |h| h.last_launched_at.timestamp_millis()),
            open_dir_path: open_dir,
            icon_path: Some(exe_path),
            search_keys: PinyinKeys::build(&custom.name, &extras),
        });
    }

    for sm in &snapshot.start_menu_apps {
        if hidden_sm.contains(sm.id.as_str()) {
            continue;
        }
        let hist = snapshot.state.launch_history.get(&sm.id);
        let open_dir = sm.shortcut_path.parent().map(Path::to_path_buf);
        let extras = [sm.folder_category.as_str(), "开始菜单", "startmenu"];
        items.push(QuickLaunchItem {
            pinned: pinned_set.contains(sm.id.as_str()),
            key: sm.id.clone(),
            app_id: sm.id.clone(),
            name: sm.name.clone(),
            subtitle: format!("开始菜单 · {}", sm.folder_category),
            category: sm.folder_category.clone(),
            source_label: "开始菜单".to_owned(),
            kind: QuickLaunchKind::StartMenu,
            tags: vec![],
            launch_count: hist.map_or(0, |h| h.launch_count),
            last_launched_ms: hist.map_or(0, |h| h.last_launched_at.timestamp_millis()),
            open_dir_path: open_dir,
            icon_path: Some(sm.shortcut_path.clone()),
            search_keys: PinyinKeys::build(&sm.name, &extras),
        });
    }
}

/// Returns up to 6 most recently launched apps/projects for the Windows system tray context menu.
pub fn build_recent_menu_items(snapshot: &EngineSnapshot, layout: &PathLayout) -> Vec<RecentAppMenuItem> {
    let mut items = build_quick_launch_items(snapshot, layout);
    items.retain(|i| {
        i.last_launched_ms > 0
            && matches!(
                i.kind,
                QuickLaunchKind::UnityProject
                    | QuickLaunchKind::DrydockInstalled
                    | QuickLaunchKind::CustomLocal
                    | QuickLaunchKind::StartMenu
            )
    });
    items.sort_by_key(|a| std::cmp::Reverse(a.last_launched_ms));
    items
        .into_iter()
        .take(6)
        .map(|i| RecentAppMenuItem {
            key: i.key,
            label: if i.kind == QuickLaunchKind::UnityProject {
                format!("打开 Unity 项目: {}", i.name)
            } else {
                format!("启动 {}", i.name)
            },
        })
        .collect()
}

fn is_direct_image_ext(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "png" | "ico" | "jpg" | "jpeg" | "webp" | "bmp"
        )
    })
}

fn icon_extension_or_png(rel_path: &str) -> &'static str {
    match Path::new(rel_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("ico") => "ico",
        Some("jpg" | "jpeg") => "jpg",
        Some("webp") => "webp",
        Some("bmp") => "bmp",
        _ => "png",
    }
}

type CachedCatalogLoad = (
    Option<Catalog>,
    Vec<CatalogAppEntry>,
    BTreeMap<String, AppManifest>,
    BTreeMap<String, PathBuf>,
    BTreeMap<PathBuf, Arc<Vec<u8>>>,
);

fn load_cached_catalog(layout: &PathLayout) -> CachedCatalogLoad {
    let cache_dir = layout.manifests_cache_dir();
    let icons_dir = cache_dir.join("icons");
    let catalog = std::fs::read(cache_dir.join("catalog.json"))
        .ok()
        .and_then(|bytes| Catalog::from_json_bytes(&bytes).ok());

    let mut manifests = BTreeMap::new();
    let mut entries = Vec::new();
    let mut icon_paths = BTreeMap::new();
    let mut icons = BTreeMap::new();

    if let Some(cat) = &catalog {
        for app in &cat.apps {
            if let Ok(bytes) = std::fs::read(cache_dir.join(format!("{}.json", app.id)))
                && let Ok(parsed) = AppManifest::from_json_bytes(&bytes)
            {
                manifests.insert(app.id.clone(), parsed);
            }
            if let Some(icon_rel) = &app.icon {
                let ext = icon_extension_or_png(icon_rel);
                let cached_icon = icons_dir.join(format!("{}.{ext}", app.id));
                if let Ok(bytes) = std::fs::read(&cached_icon)
                    && !bytes.is_empty()
                {
                    icon_paths.insert(app.id.clone(), cached_icon.clone());
                    icons.insert(cached_icon, Arc::new(bytes));
                }
            }
            entries.push(CatalogAppEntry {
                summary: app.clone(),
                source_id: "cached".to_owned(),
                source_name: format!("{} (离线缓存)", cat.repo_name),
            });
        }
    }
    (catalog, entries, manifests, icon_paths, icons)
}
