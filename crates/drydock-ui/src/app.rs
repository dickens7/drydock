#[path = "collaboration.rs"]
mod collaboration;
#[path = "home_view.rs"]
mod home_view;
#[path = "library_view.rs"]
mod library_view;
#[path = "local_view.rs"]
mod local_view;
#[path = "operation_dialog.rs"]
mod operation_dialog;
#[path = "preferences.rs"]
mod preferences;
#[path = "shell_view.rs"]
mod shell_view;
#[path = "sync_view.rs"]
mod sync_view;
#[path = "task_view.rs"]
mod task_view;
#[path = "unity_install_view.rs"]
mod unity_install_view;
#[path = "workspace.rs"]
mod workspace;

use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use drydock_core::{
    CatalogAppEntry, Engine, EngineSnapshot, InstallRequest, RunMode, TaskInfo, TaskPhase,
    matches_pinyin_query, set_unity_module_selected, task_progress,
};
use drydock_manifest::{
    AppKind, AppManifest, CustomLocalApp, SourceConfig, SourceKind, ThemePreference, sanitize_user_path,
};
use drydock_transport::SourceHealth;
use drydock_win::{DesktopEvent, DesktopService, SingleInstanceGuard, pick_file_async, pick_folder_async};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Icon;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{Disableable, Sizable, WindowExt};
use gpui_kit::component::{StyledExt, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AppContext, ClipboardItem, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, Styled, Subscription, Window, div, img, px,
};
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::mpsc::UnboundedSender;

use crate::format::{
    UiIconCache, format_bytes, open_folder_in_file_manager, source_health_label, source_kind_label,
    task_phase_label,
};
use crate::github_view::GithubView;
use crate::packager_view::PackagerView;
use crate::quick_launcher::QuickLauncherCallback;
use crate::unity_projects_view::UnityProjectsView;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LocalTab {
    All,
    Custom,
    StartMenu,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskFilter {
    All,
    Active,
    Issues,
    Done,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    Home,
    Devices,
    Screens,
    Clipboard,
    Transfers,
    /// Installed apps for everyday launching.
    Installed,
    /// Discover & install apps from all connected distribution sources.
    Store,
    /// Multi-version Unity Projects manager.
    UnityProjects,
    /// Custom local tools & Windows Start Menu scanned apps manager.
    LocalApps,
    Tasks,
    Settings,
    Packager,
    Github,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoreFilter {
    NotInstalled,
    All,
    Updatable,
    Installed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InstalledFilter {
    All,
    Pinned,
    Updates,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InstalledSort {
    Recent,
    Name,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsSection {
    Repositories,
    Install,
    QuickLaunch,
    Appearance,
}

struct PendingInstallDialog {
    reviewed_manifest: AppManifest,
    app_id: String,
    app_name: String,
    is_upgrade: bool,
    target_dir_input: Entity<InputState>,
    default_dir: String,
    selected_modules: BTreeSet<String>,
    module_query: Entity<InputState>,
    module_only_selected: bool,
    _module_subscription: Subscription,
}

struct PendingRelocateDialog {
    _path_subscription: Subscription,
    app_id: String,
    app_name: String,
    current_dir: String,
    target_dir_input: Entity<InputState>,
}

struct PendingUninstallDialog {
    app_id: String,
    app_name: String,
    target_dir: PathBuf,
    kind: AppKind,
    protected: bool,
    acknowledged: bool,
}

pub struct DrydockApp {
    sync: collaboration::Collaboration,
    engine: Arc<Engine>,
    tokio: TokioHandle,
    single_instance: Arc<Mutex<Option<SingleInstanceGuard>>>,
    desktop: Arc<DesktopService>,
    desktop_tx: UnboundedSender<DesktopEvent>,
    icon_cache: Arc<UiIconCache>,
    packager_enabled: bool,
    packager_view: Option<Entity<PackagerView>>,
    unity_projects_view: Entity<UnityProjectsView>,
    github_view: Entity<GithubView>,

    snapshot: EngineSnapshot,
    active_tab: NavTab,
    focus_handle: FocusHandle,
    operation_generation: u64,
    brand_icon: Arc<gpui_kit::Image>,
    compact_navigation: bool,
    narrow_window: bool,
    rail_requested: bool,
    store_kind: Option<AppKind>,
    rendered_workspace: Option<NavTab>,
    import_open: bool,
    importing: bool,
    adding_source: bool,
    scanning_menu: bool,
    sm_limit: usize,
    local_tab: LocalTab,
    refreshing: bool,
    grid_view: bool,
    library_kind: Option<AppKind>,
    library_filters_open: bool,
    grid_columns: u16,
    pending_apps: HashSet<String>,
    task_filter: TaskFilter,
    installed_filter: InstalledFilter,
    installed_sort: InstalledSort,
    store_search_input: Entity<InputState>,
    store_search_query: String,
    uninstall_dialog: Option<PendingUninstallDialog>,

    // Catalog / Installed filters
    search_input: Entity<InputState>,
    search_query: String,
    store_filter: StoreFilter,
    source_filter: Option<String>,
    category_filter: Option<String>,
    expanded_app_menu: Option<String>,

    // Inline panels
    install_dialog: Option<PendingInstallDialog>,
    relocate_dialog: Option<PendingRelocateDialog>,

    // Local custom apps & Start Menu manager
    custom_name_input: Entity<InputState>,
    custom_exe_input: Entity<InputState>,
    custom_args_input: Entity<InputState>,
    custom_category_input: Entity<InputState>,
    sm_search_input: Entity<InputState>,
    sm_search_query: String,
    sm_show_hidden: bool,

    // Settings form inputs
    install_root_input: Entity<InputState>,
    hotkey_input: Entity<InputState>,
    new_source_name: Entity<InputState>,
    new_source_url: Entity<InputState>,
    new_source_kind: SourceKind,
    settings_section: SettingsSection,

    status_toast: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl DrydockApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        engine: Arc<Engine>,
        tokio: TokioHandle,
        single_instance: Arc<Mutex<Option<SingleInstanceGuard>>>,
        desktop: Arc<DesktopService>,
        desktop_tx: UnboundedSender<DesktopEvent>,
        install_req_tx: UnboundedSender<QuickLauncherCallback>,
        icon_cache: Arc<UiIconCache>,
        packager_enabled: bool,
        sync_access: crate::sync_bridge::Access,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let snapshot = engine.snapshot();
        apply_theme_preference(snapshot.config.ui.theme, window, cx);

        let search_input = cx.new(|cx| InputState::new(window, cx).placeholder("搜索应用名称、拼音或首字母"));
        let store_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索仓库应用、分类或拼音…"));
        let sm_search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索本机应用、路径或分类"));
        let default_root_str = snapshot.config.paths.default_install_root.clone();
        let install_root_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 F:\\DrydockApps 或相对路径 apps")
                .default_value(default_root_str)
        });
        let hotkey_str = snapshot.config.ui.quick_launch_hotkey.clone();
        let hotkey_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 Alt+Space / Alt+Q / Ctrl+Shift+Space")
                .default_value(hotkey_str)
        });
        let new_source_name = cx.new(|cx| InputState::new(window, cx).placeholder("仓库名称"));
        let new_source_url = cx.new(|cx| InputState::new(window, cx).placeholder("共享路径、网址或本地目录"));

        let custom_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("应用名称（支持拼音搜索）"));
        let custom_exe_input = cx.new(|cx| InputState::new(window, cx).placeholder("本地 .exe 或 .lnk 路径"));
        let custom_args_input = cx.new(|cx| InputState::new(window, cx).placeholder("可选启动参数"));
        let custom_category_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("分类（如 常用工具）")
                .default_value("本地工具".to_owned())
        });

        let search_sub = cx.subscribe_in(&search_input, window, |this, state, ev, w, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.review_result(true, w, cx);
                return;
            }
            if matches!(ev, InputEvent::Change) {
                this.search_query = state.read(cx).value().to_string();
                cx.notify();
            }
        });
        let store_search_sub = cx.subscribe_in(&store_search_input, window, |this, state, ev, w, cx| {
            if matches!(ev, InputEvent::PressEnter { .. }) {
                this.review_result(false, w, cx);
                return;
            }
            if matches!(ev, InputEvent::Change) {
                this.store_search_query = state.read(cx).value().to_string();
                cx.notify();
            }
        });
        let sm_search_sub = cx.subscribe_in(&sm_search_input, window, |this, state, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.sm_search_query = state.read(cx).value().to_string();
                this.sm_limit = 60;
                cx.notify();
            }
        });

        let packager_view = if packager_enabled {
            let eng_p = Arc::clone(&engine);
            let tk_p = tokio.clone();
            Some(cx.new(|cx| PackagerView::new(eng_p, tk_p, window, cx)))
        } else {
            None
        };

        let mut subscriptions = vec![search_sub, store_search_sub, sm_search_sub];
        if let Some(view) = &packager_view {
            subscriptions.push(Self::package_handoffs(view, cx))
        }
        let github_view = cx.new(|cx| {
            GithubView::new(
                Arc::clone(&engine),
                tokio.clone(),
                install_req_tx.clone(),
                window,
                cx,
            )
        });

        let unity_projects_view = {
            let eng_u = Arc::clone(&engine);
            let tk_u = tokio.clone();
            let ic_u = Arc::clone(&icon_cache);
            cx.new(|cx| UnityProjectsView::new(eng_u, tk_u, install_req_tx, ic_u, window, cx))
        };

        // Bridge Engine watch channel into GPUI entity notifications.
        let mut rx = engine.subscribe();
        cx.spawn(async move |this, cx| {
            while rx.changed().await.is_ok() {
                let snap = rx.borrow().clone();
                if this
                    .update(cx, |app, cx| {
                        if snap.last_notice.is_some() && snap.last_notice != app.snapshot.last_notice {
                            app.status_toast = None;
                        }
                        app.snapshot = snap;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        // Trigger initial async discovery (catalogs, Start Menu shortcuts, local Unity Hub editors).
        let eng_init = Arc::clone(&engine);
        let initial_refresh = tokio.spawn(async move { eng_init.refresh_catalog().await });
        cx.spawn(async move |this, cx| {
            let result = initial_refresh.await;
            let _ = this.update(cx, |app, cx| {
                app.refreshing = false;
                match result {
                    Ok(Ok(())) => {}
                    Ok(Err(error)) => app.status_toast = Some(format!("初次刷新未完成：{error}")),
                    Err(error) => app.status_toast = Some(format!("刷新任务异常：{error}")),
                }
                cx.notify();
            });
        })
        .detach();

        let eng_sm = Arc::clone(&engine);
        tokio.spawn(async move {
            eng_sm.refresh_start_menu_index().await;
            eng_sm.refresh_unity_editors().await;
        });

        // Open directly onto the graphical Packager tab when launched with `--pack`.
        let initial_tab = if packager_enabled {
            NavTab::Packager
        } else {
            NavTab::Home
        };
        let sync = collaboration::Collaboration::new(&tokio, sync_access, window, cx);

        let focus_handle = cx.focus_handle();
        window.focus(&focus_handle, cx);
        Self {
            sync,
            engine,
            tokio,
            single_instance,
            desktop,
            desktop_tx,
            icon_cache,
            packager_enabled,
            packager_view,
            unity_projects_view,
            github_view,
            grid_view: snapshot.config.ui.app_grid,
            library_kind: None,
            library_filters_open: false,
            grid_columns: 3,
            snapshot,
            active_tab: initial_tab,
            focus_handle,
            operation_generation: 0,
            brand_icon: crate::format::load_brand_icon(),
            compact_navigation: false,
            narrow_window: false,
            rail_requested: false,
            store_kind: None,
            import_open: false,
            importing: false,
            adding_source: false,
            scanning_menu: false,
            sm_limit: 60,
            local_tab: LocalTab::All,
            rendered_workspace: None,
            refreshing: true,
            pending_apps: HashSet::new(),
            task_filter: TaskFilter::All,
            installed_filter: InstalledFilter::All,
            installed_sort: InstalledSort::Recent,
            store_search_input,
            store_search_query: String::new(),
            uninstall_dialog: None,
            search_input,
            search_query: String::new(),
            store_filter: StoreFilter::All,
            source_filter: None,
            category_filter: None,
            expanded_app_menu: None,
            install_dialog: None,
            relocate_dialog: None,
            custom_name_input,
            custom_exe_input,
            custom_args_input,
            custom_category_input,
            sm_search_input,
            sm_search_query: String::new(),
            sm_show_hidden: false,
            install_root_input,
            hotkey_input,
            new_source_name,
            new_source_url,
            new_source_kind: SourceKind::Smb,
            settings_section: SettingsSection::Repositories,
            status_toast: None,
            _subscriptions: subscriptions,
        }
    }

    /// Invoked from Quick Launcher or UnityProjectsView when requesting installation of an app.
    pub fn open_install_for_app_id(&mut self, app_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(entry) = self
            .snapshot
            .catalog_apps
            .iter()
            .find(|a| a.summary.id == app_id)
            .cloned()
        {
            self.active_tab = NavTab::Store;
            self.open_install_dialog(&entry, window, cx);
        }
    }

    fn trigger_refresh(&mut self, cx: &mut Context<Self>) {
        if self.refreshing {
            return;
        }
        self.refreshing = true;
        self.status_toast = Some("正在刷新应用仓库，已安装应用仍可启动…".into());
        let engine = Arc::clone(&self.engine);
        let job = self.tokio.spawn(async move {
            engine.refresh_catalog().await?;
            let snapshot = engine.snapshot();
            let online = snapshot
                .sources
                .iter()
                .filter(|source| matches!(source.health, SourceHealth::Connected))
                .count();
            Ok::<_, drydock_core::CoreError>((snapshot.catalog_apps.len(), online))
        });
        cx.spawn(async move |this, cx| {
            let message = match job.await {
                Ok(Ok((apps, online))) => {
                    format!("刷新结束：{apps} 个应用，{online} 个仓库在线。离线源保留可用缓存。")
                }
                Ok(Err(error)) => format!("刷新未完成：{error}"),
                Err(error) => format!("刷新任务异常：{error}"),
            };
            let _ = this.update(cx, |app, cx| {
                app.refreshing = false;
                app.status_toast = Some(message);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn trigger_smb_login(&mut self, source_id: String, disconnect_first: bool, cx: &mut Context<Self>) {
        self.status_toast = Some("正在拉起 Windows 系统安全凭据框...".into());
        cx.notify();
        let eng = Arc::clone(&self.engine);
        self.tokio.spawn(async move {
            let res = if disconnect_first {
                eng.disconnect_and_login_smb(&source_id).await
            } else {
                eng.login_smb_source(&source_id).await
            };
            if let Err(e) = res {
                eng.set_notice(Some(format!("SMB 登录未完成: {e}"))).await;
            }
        });
    }

    fn package_handoffs(view: &Entity<PackagerView>, cx: &mut Context<Self>) -> Subscription {
        cx.subscribe(
            view,
            |app, _, request: &crate::packager_view::SharePackage, cx| app.review_file(request.0.clone(), cx),
        )
    }

    pub fn open_packager(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.packager_view.is_none() {
            let engine = Arc::clone(&self.engine);
            let tokio = self.tokio.clone();
            let view = cx.new(|cx| PackagerView::new(engine, tokio, window, cx));
            self._subscriptions.push(Self::package_handoffs(&view, cx));
            self.packager_view = Some(view);
        }
        self.packager_enabled = true;
        self.navigate(NavTab::Packager, cx);
    }

    fn open_install_dialog(&mut self, entry: &CatalogAppEntry, window: &mut Window, cx: &mut Context<Self>) {
        let summary = &entry.summary;
        if self.app_is_busy(&summary.id) {
            return;
        }
        if !self.snapshot.manifests.contains_key(&summary.id) {
            self.status_toast = Some("安装清单尚未就绪，请先刷新仓库。".into());
            cx.notify();
            return;
        }
        self.uninstall_dialog = None;
        let installed = self.snapshot.state.installed.get(&summary.id);
        let default_dir = installed
            .filter(|installed| installed.kind != AppKind::Installer)
            .map(|installed| self.engine.layout().resolve_stored_path(&installed.install_dir))
            .or_else(|| {
                self.snapshot.manifests.get(&summary.id).and_then(|m| match m {
                    AppManifest::UnityEditor(u) => self
                        .engine
                        .layout()
                        .default_app_dir(&self.snapshot.config, &u.default_subdir)
                        .ok(),
                    AppManifest::Portable(p) => self
                        .engine
                        .layout()
                        .default_app_dir(&self.snapshot.config, &p.default_subdir)
                        .ok(),
                    AppManifest::Installer(_) => None,
                })
            })
            .map(|p| p.display().to_string())
            .unwrap_or_default();

        let mut selected_modules = BTreeSet::new();
        if let Some(AppManifest::UnityEditor(u)) = self.snapshot.manifests.get(&summary.id) {
            for m in &u.modules {
                if installed.map_or(m.default_selected, |installed| {
                    installed.modules.contains_key(&m.id)
                }) {
                    selected_modules.insert(m.id.clone());
                }
            }
        }

        if let Some(AppManifest::UnityEditor(manifest)) = self.snapshot.manifests.get(&summary.id) {
            for id in selected_modules.clone() {
                set_unity_module_selected(&manifest.modules, &mut selected_modules, &id, true);
            }
        }
        let target_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入或浏览该应用的独立安装目录")
                .default_value(default_dir.clone())
        });

        let module_query = cx.new(|cx| InputState::new(window, cx).placeholder("搜索平台或模块"));
        let module_subscription = cx.observe(&module_query, |_, _, cx| cx.notify());
        self.relocate_dialog = None;
        let Some(reviewed_manifest) = self.snapshot.manifests.get(&summary.id).cloned() else {
            return;
        };
        self.install_dialog = Some(PendingInstallDialog {
            reviewed_manifest,
            app_id: summary.id.clone(),
            app_name: summary.name.clone(),
            is_upgrade: installed.is_some(),
            target_dir_input,
            default_dir,
            selected_modules,
            module_query,
            module_only_selected: false,
            _module_subscription: module_subscription,
        });
        self.show_operation_dialog(window, cx);
        cx.notify();
    }

    fn open_relocate_dialog(
        &mut self,
        app_id: String,
        app_name: String,
        current_dir: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("选择或输入新的目标目录")
                .default_value(current_dir.clone())
        });
        self.install_dialog = None;
        self.uninstall_dialog = None;
        self.expanded_app_menu = None;
        let path_subscription = cx.subscribe(&target_dir_input, |_, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        });
        self.relocate_dialog = Some(PendingRelocateDialog {
            _path_subscription: path_subscription,
            app_id,
            app_name,
            current_dir,
            target_dir_input,
        });
        self.show_operation_dialog(window, cx);
        cx.notify();
    }

    fn confirm_install(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.install_dialog.as_ref() else {
            return;
        };
        if self.app_is_busy(&dialog.app_id) || !self.snapshot.manifests.contains_key(&dialog.app_id) {
            return;
        }
        let Some(dialog) = self.install_dialog.take() else {
            return;
        };
        let manifest = Some(&dialog.reviewed_manifest);
        let allow_custom = match manifest {
            Some(AppManifest::UnityEditor(manifest)) => manifest.allow_custom_dir,
            Some(AppManifest::Portable(manifest)) => manifest.allow_custom_dir,
            _ => false,
        };
        let mut directory = sanitize_user_path(&dialog.target_dir_input.read(cx).value());
        if !allow_custom || directory.is_empty() {
            directory = dialog.default_dir;
        }
        let target = if directory.is_empty() || matches!(manifest, Some(AppManifest::Installer(_))) {
            None
        } else {
            Some(PathBuf::from(directory))
        };
        let id = dialog.app_id.clone();
        let request = InstallRequest {
            app_id: dialog.app_id,
            custom_target_dir: target,
            unity_modules: dialog.selected_modules.into_iter().collect(),
        };
        let operation = if dialog.is_upgrade {
            "安装 / 更新"
        } else {
            "安装"
        };
        self.navigate(NavTab::Tasks, cx);
        self.status_toast = Some(format!("正在准备{operation}：{}", dialog.app_name));
        let engine = Arc::clone(&self.engine);
        let reviewed = dialog.reviewed_manifest;
        let job = self
            .tokio
            .spawn(async move { engine.install_reviewed_app(request, reviewed).await });
        self.watch_app_operation(id, job, format!("{operation}完成：{}", dialog.app_name), cx);
    }

    fn confirm_relocate(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = &self.relocate_dialog else {
            return;
        };
        if self.app_is_busy(&dialog.app_id) {
            return;
        }
        let directory = sanitize_user_path(&dialog.target_dir_input.read(cx).value());
        if directory.is_empty() || directory == dialog.current_dir {
            self.status_toast = Some("请选择与当前安装位置不同的目标目录。".into());
            cx.notify();
            return;
        }
        let Some(dialog) = self.relocate_dialog.take() else {
            return;
        };
        let app_id = dialog.app_id.clone();
        let name = dialog.app_name;
        let target = PathBuf::from(&directory);
        let engine = Arc::clone(&self.engine);
        let job = self
            .tokio
            .spawn(async move { engine.relocate_app(&app_id, &target).await });
        self.status_toast = Some(format!("正在迁移 {name}，先复制目录再切换安装位置…"));
        self.watch_app_operation(dialog.app_id, job, format!("迁移完成：{name} → {directory}"), cx);
    }

    fn trigger_launch(&mut self, app_id: String, cx: &mut Context<Self>) {
        if self
            .snapshot
            .state
            .installed
            .get(&app_id)
            .is_some_and(|entry| entry.kind == AppKind::Installer)
        {
            self.status_toast = Some("该应用由系统安装器管理，请从本机应用或 Windows 开始菜单启动。".into());
            self.navigate(NavTab::LocalApps, cx);
            return;
        }
        if self.app_is_busy(&app_id) {
            return;
        }
        let id = app_id.clone();
        let engine = Arc::clone(&self.engine);
        let job = self.tokio.spawn(async move { engine.launch_app(&id).await });
        self.status_toast = Some("正在启动应用…".into());
        self.watch_app_operation(app_id, job, "已发送启动请求。".into(), cx);
    }

    fn trigger_uninstall(&mut self, app_id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.request_uninstall(app_id, window, cx);
    }

    fn trigger_self_update(&mut self, cx: &mut Context<Self>) {
        let eng = Arc::clone(&self.engine);
        let guard_arc = Arc::clone(&self.single_instance);
        let desktop = Arc::clone(&self.desktop);
        self.status_toast = Some("正在校验签名并应用更新...".into());
        cx.notify();
        self.tokio.spawn(async move {
            let res = eng
                .apply_pending_self_update(|| {
                    desktop.shutdown();
                    if let Ok(mut guard) = guard_arc.lock()
                        && let Some(mut g) = guard.take()
                    {
                        g.release();
                    }
                })
                .await;
            match res {
                Ok(()) => std::process::exit(0),
                Err(e) => eng.set_notice(Some(format!("自更新失败: {e}"))).await,
            }
        });
    }

    fn toggle_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut ui = self.snapshot.config.ui.clone();
        ui.theme = match ui.theme {
            ThemePreference::Dark => ThemePreference::Light,
            ThemePreference::Light => ThemePreference::Dark,
        };
        apply_theme_preference(ui.theme, window, cx);
        let eng = Arc::clone(&self.engine);
        self.tokio.spawn(async move {
            let _ = eng.update_ui_config(ui).await;
        });
        cx.notify();
    }

    fn save_hotkey(&mut self, cx: &mut Context<Self>) {
        let hotkey = self.hotkey_input.read(cx).value().trim().to_owned();
        let mut ui = self.snapshot.config.ui.clone();
        ui.quick_launch_hotkey = hotkey.clone();
        self.desktop.update_hotkey(hotkey.clone());
        let eng = Arc::clone(&self.engine);
        self.tokio.spawn(async move {
            let msg = match eng.update_ui_config(ui).await {
                Ok(_) => format!("已保存快捷键 {hotkey}"),
                Err(err) => format!("保存快捷键失败，{err}"),
            };
            eng.set_notice(Some(msg)).await;
        });
        cx.notify();
    }

    fn set_hotkey_preset(&mut self, preset: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        self.hotkey_input.update(cx, |state, cx| {
            state.set_value(preset.to_owned(), window, cx);
        });
        self.save_hotkey(cx);
    }

    fn save_paths_settings(&mut self, cx: &mut Context<Self>) {
        let new_root = sanitize_user_path(&self.install_root_input.read(cx).value());
        let mut cfg = self.snapshot.config.clone();
        cfg.paths.default_install_root = if new_root.is_empty() {
            "apps".to_owned()
        } else {
            new_root
        };
        let eng = Arc::clone(&self.engine);
        self.tokio.spawn(async move {
            let msg = match eng.update_config(cfg).await {
                Ok(_) => "已保存默认安装目录".into(),
                Err(err) => format!("保存安装目录失败，{err}"),
            };
            eng.set_notice(Some(msg)).await;
        });
        cx.notify();
    }

    fn set_download_concurrency(&mut self, limit: usize, cx: &mut Context<Self>) {
        let mut cfg = self.snapshot.config.clone();
        cfg.downloads.max_concurrent = limit.clamp(1, 4);
        let eng = Arc::clone(&self.engine);
        self.tokio.spawn(async move {
            let _ = eng.update_config(cfg).await;
        });
        cx.notify();
    }

    fn add_new_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.new_source_name.read(cx).value().trim().to_owned();
        let url = sanitize_user_path(&self.new_source_url.read(cx).value());
        if name.is_empty() || url.is_empty() {
            self.status_toast = Some("请填写源名称与路径 / URL".into());
            cx.notify();
            return;
        }
        let id = format!("src-{}", chrono_millis());
        let priority = (self.snapshot.config.sources.len() as u32) + 1;
        let source = SourceConfig {
            id,
            name,
            kind: self.new_source_kind,
            url,
            priority,
            enabled: true,
        };
        if self.adding_source {
            return;
        }
        self.adding_source = true;
        let eng = Arc::clone(&self.engine);
        let job = self
            .tokio
            .spawn(async move { eng.add_or_update_source(source).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |app, w, cx| {
                app.adding_source = false;
                match result {
                    Ok(Ok(_)) => {
                        app.new_source_name.update(cx, |s, cx| s.set_value("", w, cx));
                        app.new_source_url.update(cx, |s, cx| s.set_value("", w, cx));
                        app.trigger_refresh(cx);
                    }
                    Ok(Err(err)) => app.status_toast = Some(format!("添加仓库失败，{err}")),
                    Err(err) => app.status_toast = Some(format!("添加仓库中断，{err}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn add_custom_local_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.custom_name_input.read(cx).value().trim().to_owned();
        let exe_path = sanitize_user_path(&self.custom_exe_input.read(cx).value());
        let args_raw = self.custom_args_input.read(cx).value().to_string();
        let category = self.custom_category_input.read(cx).value().trim().to_owned();
        if name.is_empty() || exe_path.is_empty() {
            self.status_toast = Some("请填写本机应用名称并选择可执行文件路径".into());
            cx.notify();
            return;
        }
        let args: Vec<String> = args_raw.split_whitespace().map(str::to_owned).collect();
        let app = CustomLocalApp {
            id: format!("local-{}", chrono_millis()),
            name: name.clone(),
            exe_path,
            args,
            working_dir: None,
            category: if category.is_empty() {
                "本地工具".to_owned()
            } else {
                category
            },
            tags: Vec::new(),
        };
        if self.importing {
            return;
        }
        self.importing = true;
        let eng = Arc::clone(&self.engine);
        let job = self.tokio.spawn(async move { eng.add_custom_app(app).await });
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await;
            let _ = this.update_in(cx, |app, w, cx| {
                app.importing = false;
                match result {
                    Ok(Ok(_)) => {
                        for input in [
                            &app.custom_name_input,
                            &app.custom_exe_input,
                            &app.custom_args_input,
                            &app.sm_search_input,
                        ] {
                            input.update(cx, |s, cx| s.set_value("", w, cx));
                        }
                        app.import_open = false;
                        app.local_tab = LocalTab::Custom;
                        app.status_toast = Some(format!("已将「{name}」加入快速启动"));
                    }
                    Ok(Err(err)) => app.status_toast = Some(format!("添加失败，{err}")),
                    Err(err) => app.status_toast = Some(format!("添加中断，{err}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Opens a native OS folder picker asynchronously on a clean STA thread and writes back to `target`.
    /// When `app_id_subdir` is `Some(app_id)` and the user picks a protected/root directory
    /// (e.g. `drydock.exe`'s own folder or a drive root), automatically appends `apps/<app_id>` or `<app_id>`.
    fn browse_folder_into(
        target: Entity<InputState>,
        title: &'static str,
        app_id_subdir: Option<String>,
        auto_fill_source_name: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cur = sanitize_user_path(&target.read(cx).value());
        let initial = if cur.is_empty() {
            None
        } else {
            Some(PathBuf::from(cur))
        };
        let rx = pick_folder_async(title, initial);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Some(mut dir)) = rx.await else {
                return;
            };
            let _ = this.update_in(cx, |app, window, cx| {
                if let Some(app_id) = &app_id_subdir {
                    let default_root = app.engine.layout().default_install_root(&app.snapshot.config);
                    if app.engine.layout().is_protected_dir(&dir).is_some() {
                        dir = dir.join("apps").join(app_id);
                    } else if dir == default_root {
                        dir = dir.join(app_id);
                    }
                }
                if auto_fill_source_name
                    && app.new_source_name.read(cx).value().trim().is_empty()
                    && let Some(folder_name) = dir.file_name().and_then(|s| s.to_str())
                {
                    app.new_source_name
                        .update(cx, |s, cx| s.set_value(folder_name.to_owned(), window, cx));
                }
                let text = dir.display().to_string();
                target.update(cx, |s, cx| s.set_value(text, window, cx));
                cx.notify();
            });
        })
        .detach();
    }

    fn browse_custom_exe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = pick_file_async(
            "选择本机应用可执行文件",
            "应用程序",
            &["exe", "lnk", "url", "bat", "cmd"],
            None,
        );
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Some(path)) = rx.await else {
                return;
            };
            let _ = this.update_in(cx, |app, window, cx| {
                let p_str = path.display().to_string();
                app.custom_exe_input
                    .update(cx, |s, cx| s.set_value(p_str, window, cx));
                if app.custom_name_input.read(cx).value().trim().is_empty()
                    && let Some(stem) = path.file_stem().and_then(|s| s.to_str())
                {
                    app.custom_name_input
                        .update(cx, |s, cx| s.set_value(stem.to_owned(), window, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn collect_catalog_entries(&self) -> Vec<CatalogAppEntry> {
        let mut apps = self.snapshot.catalog_apps.clone();
        let known: HashSet<String> = apps.iter().map(|entry| entry.summary.id.clone()).collect();
        for (id, entry) in &self.snapshot.state.installed {
            if !known.contains(id) {
                apps.push(CatalogAppEntry {
                    summary: drydock_manifest::CatalogAppSummary {
                        id: id.clone(),
                        name: self
                            .snapshot
                            .manifests
                            .get(id)
                            .map(|m| m.name().to_owned())
                            .unwrap_or_else(|| id.clone()),
                        kind: entry.kind,
                        category: if entry.kind == AppKind::UnityEditor {
                            "Engine".to_owned()
                        } else {
                            "Tools".to_owned()
                        },
                        latest_version: entry.version.clone(),
                        summary: "本地已安装（离线可用）".to_owned(),
                        icon: None,
                        manifest: String::new(),
                        manifest_sha256: None,
                        tags: vec!["local".to_owned()],
                    },
                    source_id: "offline".to_owned(),
                    source_name: "本地已装".to_owned(),
                });
            }
        }
        apps
    }

    fn render_install_panel(
        &self,
        dialog: &PendingInstallDialog,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let manifest = Some(&dialog.reviewed_manifest);
        if let Some(AppManifest::UnityEditor(unity)) = manifest {
            return self
                .render_unity_install_panel(dialog, unity, 244.0, cx)
                .into_any_element();
        }
        let installer = matches!(manifest, Some(AppManifest::Installer(_)));
        let allow_custom =
            matches!(manifest, Some(AppManifest::Portable(portable)) if portable.allow_custom_dir);
        let bytes = match manifest {
            Some(AppManifest::Portable(portable)) => portable
                .latest_release()
                .map_or(0, |release| release.artifact.size),
            Some(AppManifest::Installer(native)) => native.install.artifact.size,
            _ => 0,
        };
        let github_review = self.snapshot.github.find(&dialog.app_id).map(|subscription| {
            let artifact = match &dialog.reviewed_manifest {
                AppManifest::Portable(portable) => portable.latest_release().map(|release| &release.artifact),
                AppManifest::Installer(native) => Some(&native.install.artifact),
                _ => None,
            };
            let mut text = format!(
                "GitHub 项目：{}\n安装方式：{}",
                subscription.recipe.repository.slug(),
                subscription.recipe.mode.label()
            );
            if let Some(artifact) = artifact {
                text.push_str(&format!(
                    "\n资产：{}\nSHA-256：{}",
                    artifact.url.rsplit('/').next().unwrap_or(""),
                    artifact.sha256
                ));
            }
            if let AppManifest::Portable(portable) = &dialog.reviewed_manifest {
                text.push_str(&format!(
                    "\n保留配置：{}",
                    if portable.keep_paths.is_empty() {
                        "未设置；更新前请备份安装目录内的个人数据".into()
                    } else {
                        portable.keep_paths.join("、")
                    }
                ));
            }
            text
        });
        let input = dialog.target_dir_input.clone();
        let id = dialog.app_id.clone();
        let default = dialog.default_dir.clone();
        let current = self.snapshot.state.installed.get(&dialog.app_id);
        let target_version = dialog.reviewed_manifest.latest_version();
        let version = match current {
            Some(item) if item.version != target_version => {
                format!("v{}  →  v{target_version}", item.version)
            }
            Some(_) => format!("重新安装   v{target_version}"),
            None => format!("版本   {target_version}"),
        };
        let source = self
            .snapshot
            .catalog_apps
            .iter()
            .find(|entry| entry.summary.id == dialog.app_id)
            .map(|entry| entry.source_name.clone());
        v_flex()
            .w_full()
            .gap_5()
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_xl()
                            .font_bold()
                            .child(dialog.app_name.clone()),
                    )
                    .when_some(source, |row, name| {
                        row.child(crate::design::section_label(name, cx))
                    }),
            )
            .child(
                h_flex()
                    .gap_3()
                    .flex_wrap()
                    .child(crate::design::badge(
                        format!("安装包 {}", format_bytes(bytes)),
                        cx.theme().primary,
                        cx,
                    ))
                    .child(crate::design::badge(version, cx.theme().accent_foreground, cx)),
            )
            .when_some(github_review, |body, text| {
                let copied = text.clone();
                body.child(
                    v_flex()
                        .gap_2()
                        .p_3()
                        .rounded_lg()
                        .bg(cx.theme().secondary)
                        .child(div().text_xs().child(text))
                        .child(
                            Button::new("github-copy-install-review")
                                .ghost()
                                .small()
                                .label("复制来源与校验信息")
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))
                                }),
                        ),
                )
            })
            .when(!installer, |body| {
                body.child(
                    v_flex()
                        .gap_3()
                        .child(crate::design::section_label("安装到", cx))
                        .when(allow_custom, |body| {
                            body.child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .child(Input::new(&dialog.target_dir_input)),
                                    )
                                    .child(
                                        Button::new("browse-install-dir")
                                            .outline()
                                            .small()
                                            .icon(IconName::FolderOpen)
                                            .label("更改")
                                            .on_click(cx.listener(move |_, _, window, cx| {
                                                Self::browse_folder_into(
                                                    input.clone(),
                                                    "选择应用安装目录",
                                                    Some(id.clone()),
                                                    false,
                                                    window,
                                                    cx,
                                                )
                                            })),
                                    ),
                            )
                        })
                        .when(!allow_custom, |body| {
                            body.child(div().text_sm().child(dialog.default_dir.clone()))
                        })
                        .when(allow_custom, |body| {
                            body.child(
                                Button::new("reset-install-dir")
                                    .ghost()
                                    .small()
                                    .label("恢复默认位置")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(dialog) = &this.install_dialog {
                                            dialog.target_dir_input.update(cx, |input, cx| {
                                                input.set_value(default.clone(), window, cx)
                                            });
                                        }
                                    })),
                            )
                        }),
                )
            })
            .child(
                div()
                    .p_3()
                    .rounded_lg()
                    .bg(cx.theme().secondary)
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(if installer {
                        "安装位置由系统安装器决定，可能需要管理员授权。"
                    } else {
                        "使用独立的应用目录，确认后可在「任务中心」中查看进度。"
                    }),
            )
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .pt_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("cancel-install-dlg")
                            .ghost()
                            .label("取消")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.install_dialog = None;
                                window.close_dialog(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("confirm-install-dlg")
                            .primary()
                            .icon(IconName::ArrowDown)
                            .label(if current.is_some_and(|item| item.version == target_version) {
                                "确认重新安装"
                            } else if dialog.is_upgrade {
                                "确认更新"
                            } else {
                                "开始安装"
                            })
                            .disabled(manifest.is_none() || self.app_is_busy(&dialog.app_id))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_install(cx);
                                if this.install_dialog.is_none() {
                                    window.close_dialog(cx);
                                }
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_relocate_panel(&self, dlg: &PendingRelocateDialog, cx: &mut Context<Self>) -> impl IntoElement {
        let dir_input_browse = dlg.target_dir_input.clone();
        let current_path = PathBuf::from(&dlg.current_dir);
        let app_subdir = current_path
            .file_name()
            .map(|name| name.to_owned())
            .unwrap_or_else(|| dlg.app_id.clone().into());
        let destination_hint = sanitize_user_path(&dlg.target_dir_input.read(cx).value());
        let unchanged =
            destination_hint.is_empty() || destination_hint.eq_ignore_ascii_case(&dlg.current_dir);
        v_flex()
            .w_full()
            .p_4()
            .gap_3()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(
                div()
                    .text_base()
                    .font_bold()
                    .child(format!("迁移应用目录：{}", dlg.app_name)),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(240.0))
                            .p_3()
                            .gap_1()
                            .rounded_lg()
                            .bg(cx.theme().background)
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("当前位置"),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .child(dlg.current_dir.clone()),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(240.0))
                            .p_3()
                            .gap_1()
                            .rounded_lg()
                            .bg(cx.theme().background)
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("迁移后位置"),
                            )
                            .child(div().text_xs().child(destination_hint)),
                    ),
            )
            .child(
                div()
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .bg(cx.theme().background)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("开始前请退出应用及其后台进程。Drydock 会复制完整目录并验证文件，再切换安装位置，最后尝试清理旧目录。目标文件夹需要尚未存在。"),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(200.0))
                            .child(Input::new(&dlg.target_dir_input).cleanable(true)),
                    )
                    .child(
                        Button::new("browse-reloc-dir")
                            .outline()
                            .small()
                            .icon(IconName::FolderOpen)
                            .label("选择父目录")
                            .on_click(cx.listener(move |_, _, window, cx| {
                                let target = dir_input_browse.clone();
                                let app_subdir = app_subdir.clone();
                                let current = PathBuf::from(sanitize_user_path(
                                    &target.read(cx).value(),
                                ));
                                let initial = current.parent().map(std::path::Path::to_path_buf);
                                let rx = pick_folder_async("选择迁移目标的父目录", initial);
                                cx.spawn_in(window, async move |this, cx| {
                                    let Ok(Some(parent)) = rx.await else {
                                        return;
                                    };
                                    let _ = this.update_in(cx, |app, window, cx| {
                                        let parent =
                                            if app.engine.layout().is_protected_dir(&parent).is_some() {
                                                parent.join("apps")
                                            } else {
                                                parent
                                            };
                                        let destination = parent.join(app_subdir);
                                        target.update(cx, |input, cx| {
                                            input.set_value(destination.display().to_string(), window, cx);
                                        });
                                        cx.notify();
                                    });
                                })
                                .detach();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel-reloc")
                            .ghost()
                            .small()
                            .label("取消")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.relocate_dialog = None;
                                window.close_dialog(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("confirm-reloc")
                            .primary()
                            .small()
                            .icon(IconName::Replace)
                            .label("开始迁移").disabled(unchanged||self.app_is_busy(&dlg.app_id)).tooltip("请先选择不同的目标目录")
                            .on_click(cx.listener(|this, _, window, cx| { this.confirm_relocate(cx); if this.relocate_dialog.is_none() { window.close_dialog(cx); } })),
                    ),
            )
    }

    fn confirm_disconnect(
        &self,
        id: String,
        name: String,
        source: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let engine = Arc::clone(&self.engine);
        let handle = self.tokio.clone();
        let (title, detail, action) = if source {
            (
                "移除仓库",
                format!("移除「{name}」后，将停止从这里获取应用与更新。已安装的应用和仓库文件会保留。"),
                "移除仓库",
            )
        } else {
            (
                "移除本机应用",
                format!("从快速启动和本机列表中移除「{name}」？磁盘上的程序和文件会保留。"),
                "移除入口",
            )
        };
        window.open_dialog(cx, move |dialog, _, _| {
            let id = id.clone();
            let eng = Arc::clone(&engine);
            let handle = handle.clone();
            dialog
                .title(title)
                .overlay_closable(false)
                .on_ok(|_, _, _| false)
                .child(div().text_sm().child(detail.clone()))
                .child(
                    h_flex()
                        .gap_2()
                        .justify_end()
                        .child(
                            Button::new("keep-link")
                                .outline()
                                .label("取消")
                                .on_click(|_, w, cx| w.close_dialog(cx)),
                        )
                        .child(Button::new("remove-link").danger().label(action).on_click(
                            move |_, w, cx| {
                                let eng = Arc::clone(&eng);
                                let id = id.clone();
                                handle.spawn(async move {
                                    let result = if source {
                                        eng.remove_source(&id).await.map(|_| ())
                                    } else {
                                        eng.remove_custom_app(&id).await.map(|_| ())
                                    };
                                    match result {
                                        Err(err) => eng.set_notice(Some(format!("移除失败，{err}"))).await,
                                        Ok(()) if source => {
                                            if let Err(err) = eng.refresh_catalog().await {
                                                eng.set_notice(Some(format!("已移除仓库，刷新失败，{err}")))
                                                    .await;
                                            }
                                        }
                                        Ok(()) => {}
                                    }
                                });
                                w.close_dialog(cx);
                            },
                        )),
                )
        });
    }
}

pub fn apply_theme_preference(pref: ThemePreference, window: &mut Window, cx: &mut gpui_kit::App) {
    crate::design::apply(pref, window, cx);
}

fn chrono_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

impl Render for DrydockApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport_width = f32::from(window.viewport_size().width);
        self.narrow_window = viewport_width < 1000.0 || f32::from(window.viewport_size().height) < 660.0;
        let compact = self.narrow_window || self.rail_requested;
        self.compact_navigation = compact;
        self.grid_columns = crate::design::library_columns(viewport_width, compact);
        let workspace = self.active_tab;
        if self.rendered_workspace != Some(workspace) {
            self.rendered_workspace = Some(workspace);
            if self.install_dialog.is_none()
                && self.relocate_dialog.is_none()
                && self.uninstall_dialog.is_none()
                && self.expanded_app_menu.is_none()
            {
                window.focus(&self.focus_handle, cx);
            }
        }
        let body = match self.active_tab {
            NavTab::Home => self.render_dashboard(cx).into_any_element(),
            NavTab::Devices | NavTab::Screens | NavTab::Clipboard | NavTab::Transfers => {
                self.render_collaboration(cx).into_any_element()
            }
            NavTab::Installed => self.render_installed_home_view(cx).into_any_element(),
            NavTab::Store => self.render_store_view(cx).into_any_element(),
            NavTab::Github => self.github_view.clone().into_any_element(),
            NavTab::UnityProjects => self.unity_projects_view.clone().into_any_element(),
            NavTab::LocalApps => self.render_local_apps_view(cx).into_any_element(),
            NavTab::Tasks => self.render_tasks_view(cx).into_any_element(),
            NavTab::Settings => self.render_settings_view(cx).into_any_element(),
            NavTab::Packager => match &self.packager_view {
                Some(view) => view.clone().into_any_element(),
                None => div().child("未启用发布工作台").into_any_element(),
            },
        };

        let library = matches!(self.active_tab, NavTab::Installed | NavTab::Store);
        let content = v_flex()
            .w_full()
            .min_w_0()
            .max_w(px(1420.0))
            .mx_auto()
            .when(library, |s| s.flex_1().min_h_0().overflow_hidden())
            .when(!library, |s| s.flex_shrink_0().pb_6())
            .child(self.render_banners(cx))
            .child(body);
        let page = v_flex()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .h_full()
            .px(px(if self.narrow_window { 16.0 } else { 28.0 }))
            .pt(px(if self.narrow_window { 16.0 } else { 24.0 }));
        let page = if library {
            page.overflow_hidden().child(content).into_any_element()
        } else {
            page.id(SharedString::from(format!("main-scroll-{:?}", self.active_tab)))
                .overflow_y_scrollbar()
                .child(content)
                .into_any_element()
        };
        v_flex()
            .size_full()
            .min_h_0()
            .min_w_0()
            .overflow_hidden()
            .track_focus(&self.focus_handle)
            .capture_key_down(
                cx.listener(|this, event, window, cx| this.handle_workspace_key(event, window, cx)),
            )
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_titlebar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .w_full()
                    .overflow_hidden()
                    .child(self.render_sidebar(compact, cx))
                    .child(page),
            )
            .child(self.render_statusbar(cx))
    }
}
