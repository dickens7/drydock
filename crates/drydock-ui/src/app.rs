use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use drydock_core::{
    CatalogAppEntry, Engine, EngineSnapshot, InstallRequest, RunMode, TaskInfo, TaskPhase,
    matches_pinyin_query,
};
use drydock_manifest::{
    AppKind, AppManifest, ArtifactFormat, CustomLocalApp, SourceConfig, SourceKind, ThemePreference,
    sanitize_user_path,
};
use drydock_transport::SourceHealth;
use drydock_win::{DesktopEvent, DesktopService, SingleInstanceGuard, pick_file_async, pick_folder_async};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::progress::Progress;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::component::{StyledExt, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AppContext, Context, Entity, Image, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, img, px,
};
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::mpsc::UnboundedSender;

use crate::format::{
    UiIconCache, format_bytes, kind_badge, load_brand_icon, open_folder_in_file_manager, source_health_label,
    source_kind_label, task_phase_label,
};
use crate::packager_view::PackagerView;
use crate::quick_launcher::QuickLauncherCallback;
use crate::unity_projects_view::UnityProjectsView;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavTab {
    /// Default home view: only installed apps for fast everyday launching.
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoreFilter {
    NotInstalled,
    All,
    Updatable,
    Installed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsSection {
    Repositories,
    Install,
    QuickLaunch,
    Appearance,
}

struct PendingInstallDialog {
    app_id: String,
    app_name: String,
    is_upgrade: bool,
    target_dir_input: Entity<InputState>,
    default_dir: String,
    selected_modules: BTreeSet<String>,
}

struct PendingRelocateDialog {
    app_id: String,
    app_name: String,
    current_dir: String,
    target_dir_input: Entity<InputState>,
}

pub struct DrydockApp {
    engine: Arc<Engine>,
    tokio: TokioHandle,
    single_instance: Arc<Mutex<Option<SingleInstanceGuard>>>,
    desktop: Arc<DesktopService>,
    desktop_tx: UnboundedSender<DesktopEvent>,
    icon_cache: Arc<UiIconCache>,
    brand_icon: Arc<Image>,
    packager_enabled: bool,
    packager_view: Option<Entity<PackagerView>>,
    unity_projects_view: Entity<UnityProjectsView>,

    snapshot: EngineSnapshot,
    active_tab: NavTab,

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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let snapshot = engine.snapshot();
        apply_theme_preference(snapshot.config.ui.theme, window, cx);

        let search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("支持中文、拼音全拼或首字母搜索应用（如 wx / unity）...")
        });
        let sm_search_input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("搜索已扫描的开始菜单应用（支持拼音、首字母）...")
        });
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
        let new_source_name =
            cx.new(|cx| InputState::new(window, cx).placeholder("源名称，例如 公司内网 NAS"));
        let new_source_url = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 \\\\10.0.0.10\\drydock-repo、https://... 或 F:\\drydock-repo")
        });

        let custom_name_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("应用名称（支持拼音搜索）"));
        let custom_exe_input = cx.new(|cx| InputState::new(window, cx).placeholder("本地 .exe 或 .lnk 路径"));
        let custom_args_input = cx.new(|cx| InputState::new(window, cx).placeholder("可选启动参数"));
        let custom_category_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("分类（如 常用工具）")
                .default_value("本地工具".to_owned())
        });

        let search_sub = cx.subscribe_in(&search_input, window, |this, state, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.search_query = state.read(cx).value().to_string();
                cx.notify();
            }
        });
        let sm_search_sub = cx.subscribe_in(&sm_search_input, window, |this, state, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.sm_search_query = state.read(cx).value().to_string();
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
        tokio.spawn(async move {
            if let Err(e) = eng_init.refresh_catalog().await {
                tracing::warn!("initial catalog refresh failed: {e}");
                eng_init.set_notice(Some(format!("刷新目录失败: {e}"))).await;
            }
        });
        let eng_sm = Arc::clone(&engine);
        tokio.spawn(async move {
            eng_sm.refresh_start_menu_index().await;
            eng_sm.refresh_unity_editors().await;
        });

        // Open directly onto the graphical Packager tab when launched with `--pack`.
        let initial_tab = if packager_enabled {
            NavTab::Packager
        } else {
            NavTab::Installed
        };

        Self {
            engine,
            tokio,
            single_instance,
            desktop,
            desktop_tx,
            icon_cache,
            brand_icon: load_brand_icon(),
            packager_enabled,
            packager_view,
            unity_projects_view,
            snapshot,
            active_tab: initial_tab,
            search_input,
            search_query: String::new(),
            store_filter: StoreFilter::NotInstalled,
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
            _subscriptions: vec![search_sub, sm_search_sub],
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

    fn open_add_apps_store(&mut self, cx: &mut Context<Self>) {
        self.active_tab = NavTab::Store;
        self.store_filter = StoreFilter::NotInstalled;
        cx.notify();
    }

    fn trigger_refresh(&mut self, cx: &mut Context<Self>) {
        self.status_toast = Some("正在探测全部分发源并刷新目录...".into());
        cx.notify();
        let eng = Arc::clone(&self.engine);
        self.tokio.spawn(async move {
            if let Err(e) = eng.refresh_catalog().await {
                eng.set_notice(Some(format!("刷新失败: {e}"))).await;
            }
        });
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

    pub fn open_packager(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.packager_view.is_none() {
            let engine = Arc::clone(&self.engine);
            let tokio = self.tokio.clone();
            self.packager_view = Some(cx.new(|cx| PackagerView::new(engine, tokio, window, cx)));
        }
        self.packager_enabled = true;
        self.active_tab = NavTab::Packager;
        cx.notify();
    }

    fn open_install_dialog(&mut self, entry: &CatalogAppEntry, window: &mut Window, cx: &mut Context<Self>) {
        let summary = &entry.summary;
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

        let target_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入或浏览该应用的独立安装目录")
                .default_value(default_dir.clone())
        });

        self.relocate_dialog = None;
        self.install_dialog = Some(PendingInstallDialog {
            app_id: summary.id.clone(),
            app_name: summary.name.clone(),
            is_upgrade: installed.is_some(),
            target_dir_input,
            default_dir,
            selected_modules,
        });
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
        self.expanded_app_menu = None;
        self.relocate_dialog = Some(PendingRelocateDialog {
            app_id,
            app_name,
            current_dir,
            target_dir_input,
        });
        cx.notify();
    }

    fn confirm_install(&mut self, cx: &mut Context<Self>) {
        let Some(dlg) = self.install_dialog.take() else {
            return;
        };
        let allow_custom_dir = match self.snapshot.manifests.get(&dlg.app_id) {
            Some(AppManifest::UnityEditor(manifest)) => manifest.allow_custom_dir,
            Some(AppManifest::Portable(manifest)) => manifest.allow_custom_dir,
            _ => false,
        };
        let mut dir_text = sanitize_user_path(&dlg.target_dir_input.read(cx).value());
        if !allow_custom_dir || dir_text.is_empty() {
            dir_text = dlg.default_dir;
        }
        let custom_dir = if dir_text.is_empty()
            || matches!(
                self.snapshot.manifests.get(&dlg.app_id),
                Some(AppManifest::Installer(_))
            ) {
            None
        } else {
            Some(PathBuf::from(dir_text))
        };
        let modules: Vec<String> = dlg.selected_modules.into_iter().collect();
        let app_id = dlg.app_id;

        self.active_tab = NavTab::Tasks;
        let operation = if dlg.is_upgrade { "升级" } else { "安装" };
        self.status_toast = Some(format!("已加入{operation}队列：{}", dlg.app_name));
        cx.notify();

        let eng = Arc::clone(&self.engine);
        self.tokio.spawn(async move {
            let req = InstallRequest {
                app_id,
                custom_target_dir: custom_dir,
                unity_modules: modules,
            };
            if let Err(e) = eng.install_app(req).await {
                eng.set_notice(Some(format!("{operation}失败：{e}"))).await;
            }
        });
    }

    fn confirm_relocate(&mut self, cx: &mut Context<Self>) {
        let Some(dlg) = &self.relocate_dialog else {
            return;
        };
        let dir_text = sanitize_user_path(&dlg.target_dir_input.read(cx).value());
        if dir_text.is_empty() {
            self.status_toast = Some("请先选择目标父目录或填写新的目标路径。".into());
            cx.notify();
            return;
        }
        if dir_text == dlg.current_dir {
            self.status_toast = Some("请选择与当前安装位置不同的目标目录。".into());
            cx.notify();
            return;
        }
        let Some(dlg) = self.relocate_dialog.take() else {
            return;
        };
        let app_id = dlg.app_id;
        let app_name = dlg.app_name;
        self.status_toast = Some(format!("正在迁移 {app_name}，先复制目录再切换安装位置…"));
        cx.notify();

        let eng = Arc::clone(&self.engine);
        self.tokio.spawn(async move {
            match eng
                .relocate_app(&app_id, PathBuf::from(&dir_text).as_path())
                .await
            {
                Ok(()) => {
                    eng.set_notice(Some(format!("已完成迁移：{app_name} -> {dir_text}")))
                        .await;
                }
                Err(e) => {
                    eng.set_notice(Some(format!("迁移失败: {e}"))).await;
                }
            }
        });
    }

    fn trigger_launch(&mut self, app_id: String, cx: &mut Context<Self>) {
        let eng = Arc::clone(&self.engine);
        self.tokio.spawn(async move {
            if let Err(e) = eng.launch_app(&app_id).await {
                eng.set_notice(Some(format!("启动失败: {e}"))).await;
            }
        });
        self.status_toast = Some("正在启动应用...".into());
        cx.notify();
    }

    fn trigger_uninstall(&mut self, app_id: String, cx: &mut Context<Self>) {
        self.expanded_app_menu = None;
        let eng = Arc::clone(&self.engine);
        self.tokio.spawn(async move {
            if let Err(e) = eng.uninstall_app(&app_id).await {
                eng.set_notice(Some(format!("卸载失败: {e}"))).await;
            }
        });
        self.status_toast = Some("正在卸载...".into());
        cx.notify();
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
            if let Err(e) = eng.update_ui_config(ui).await {
                eng.set_notice(Some(format!("保存快捷键失败: {e}"))).await;
            }
        });
        self.status_toast = Some(format!("已更新快速启动快捷键为: {hotkey}"));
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
            if let Err(e) = eng.update_config(cfg).await {
                eng.set_notice(Some(format!("保存设置失败: {e}"))).await;
            }
        });
        self.status_toast = Some("已保存默认安装根目录配置".into());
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
        self.new_source_name
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.new_source_url
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));

        let eng = Arc::clone(&self.engine);
        self.tokio.spawn(async move {
            if let Err(e) = eng.add_or_update_source(source).await {
                eng.set_notice(Some(format!("添加源失败: {e}"))).await;
                return;
            }
            let _ = eng.refresh_catalog().await;
        });
        self.status_toast = Some("已添加分发源并开始探测...".into());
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
        self.custom_name_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.custom_exe_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.custom_args_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));

        let eng = Arc::clone(&self.engine);
        self.tokio.spawn(async move {
            if let Err(e) = eng.add_custom_app(app).await {
                eng.set_notice(Some(format!("添加本机应用失败: {e}"))).await;
            }
        });
        self.status_toast = Some(format!("已将「{name}」加入快速启动器"));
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

    fn render_titlebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let is_dark = self.snapshot.config.ui.theme == ThemePreference::Dark;
        let mode_label = match self.engine.layout().mode {
            RunMode::Portable { .. } => "便携模式",
            RunMode::Standard => "标准模式",
        };
        let connected = self
            .snapshot
            .sources
            .iter()
            .filter(|s| matches!(s.health, SourceHealth::Connected))
            .count();
        let total_src = self.snapshot.sources.len();

        let src_tag = if connected > 0 {
            Tag::success()
                .xsmall()
                .outline()
                .child(format!("{connected}/{total_src} 源在线"))
        } else if total_src == 0 {
            Tag::secondary().xsmall().child("未配源")
        } else {
            Tag::warning().xsmall().outline().child("离线")
        };

        TitleBar::new().child(
            h_flex()
                .w_full()
                .px_3()
                .items_center()
                .justify_between()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(img(Arc::clone(&self.brand_icon)).size(px(18.0)).rounded_sm())
                        .child(div().text_sm().font_semibold().child("Drydock"))
                        .child(Tag::secondary().xsmall().child(mode_label)),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .pr_2()
                        .items_center()
                        .child(src_tag)
                        .child(
                            Button::new("tb-refresh")
                                .ghost()
                                .xsmall()
                                .icon(IconName::RefreshCw)
                                .on_click(cx.listener(|this, _, _, cx| this.trigger_refresh(cx))),
                        )
                        .child(
                            Button::new("tb-theme")
                                .ghost()
                                .xsmall()
                                .icon(if is_dark { IconName::Sun } else { IconName::Moon })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_theme(window, cx);
                                })),
                        ),
                ),
        )
    }

    fn render_banners(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut container = v_flex().w_full().gap_2();

        if let Some(upd) = &self.snapshot.update_available {
            let text = format!(
                "发现 Drydock 新版本 v{}（当前 v{}）{}",
                upd.target_version,
                upd.current_version,
                if upd.mandatory { " · 必须更新" } else { "" }
            );
            container = container.child(
                h_flex()
                    .w_full()
                    .px_4()
                    .py_2()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().primary)
                    .bg(cx.theme().secondary)
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                Icon::new(IconName::ArrowUp)
                                    .small()
                                    .text_color(cx.theme().primary),
                            )
                            .child(div().text_sm().font_semibold().child(text)),
                    )
                    .child(
                        Button::new("apply-self-update")
                            .primary()
                            .small()
                            .label("立即重启更新")
                            .on_click(cx.listener(|this, _, _, cx| this.trigger_self_update(cx))),
                    ),
            );
        }

        for src in &self.snapshot.sources {
            match &src.health {
                SourceHealth::AuthRequired { share } => {
                    let sid = src.config.id.clone();
                    let label = format!("内网共享 {} ({}) 尚未登录", src.config.name, share);
                    container = container.child(
                        h_flex()
                            .w_full()
                            .px_4()
                            .py_2()
                            .rounded_xl()
                            .border_1()
                            .border_color(cx.theme().warning)
                            .bg(cx.theme().secondary)
                            .justify_between()
                            .items_center()
                            .gap_3()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        Icon::new(IconName::TriangleAlert)
                                            .small()
                                            .text_color(cx.theme().warning),
                                    )
                                    .child(div().text_sm().child(label)),
                            )
                            .child(
                                Button::new(SharedString::from(format!("smb-login-{sid}")))
                                    .primary()
                                    .small()
                                    .label("立即登录")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.trigger_smb_login(sid.clone(), false, cx);
                                    })),
                            ),
                    );
                }
                SourceHealth::CredentialConflict { share } => {
                    let sid = src.config.id.clone();
                    let label = format!("检测到 Windows SMB 会话冲突 (1219): {}，需断开旧连接重连", share);
                    container = container.child(
                        h_flex()
                            .w_full()
                            .px_4()
                            .py_2()
                            .rounded_xl()
                            .border_1()
                            .border_color(cx.theme().danger)
                            .bg(cx.theme().secondary)
                            .justify_between()
                            .items_center()
                            .gap_3()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        Icon::new(IconName::CircleAlert)
                                            .small()
                                            .text_color(cx.theme().danger),
                                    )
                                    .child(div().text_sm().child(label)),
                            )
                            .child(
                                Button::new(SharedString::from(format!("smb-conflict-{sid}")))
                                    .danger()
                                    .small()
                                    .label("清除冲突重连")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.trigger_smb_login(sid.clone(), true, cx);
                                    })),
                            ),
                    );
                }
                _ => {}
            }
        }

        if let Some(notice) = self.snapshot.last_notice.as_ref().or(self.status_toast.as_ref()) {
            container = container.child(
                h_flex()
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .justify_between()
                    .items_center()
                    .gap_2()
                    .child(
                        h_flex()
                            .flex_1()
                            .gap_2()
                            .items_center()
                            .overflow_hidden()
                            .child(
                                Icon::new(IconName::Info)
                                    .small()
                                    .text_color(cx.theme().muted_foreground),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(notice.clone()),
                            ),
                    )
                    .child(
                        Button::new("dismiss-notice")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.status_toast = None;
                                let eng = Arc::clone(&this.engine);
                                this.tokio.spawn(async move {
                                    eng.set_notice(None).await;
                                });
                                cx.notify();
                            })),
                    ),
            );
        }

        container
    }

    fn render_nav_row(
        &self,
        id: &'static str,
        icon: IconName,
        label: &'static str,
        badge: Option<(usize, bool)>,
        tab: NavTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.active_tab == tab;
        let fg = if selected {
            cx.theme().primary_foreground
        } else {
            cx.theme().foreground
        };

        h_flex()
            .id(id)
            .w_full()
            .px_3()
            .py_2()
            .rounded_lg()
            .justify_between()
            .items_center()
            .cursor_pointer()
            .when(selected, |el| el.bg(cx.theme().primary).text_color(fg))
            .when(!selected, |el| {
                el.text_color(fg).hover(|s| s.bg(cx.theme().accent))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.active_tab = tab;
                cx.notify();
            }))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(Icon::new(icon).small().text_color(fg))
                    .child(div().text_sm().when(selected, |d| d.font_semibold()).child(label)),
            )
            .when_some(badge.filter(|&(n, _)| n > 0), |el, (n, highlight_count)| {
                if selected {
                    el.child(
                        div()
                            .px_2()
                            .py(px(1.0))
                            .rounded_full()
                            .bg(cx.theme().background)
                            .text_color(cx.theme().foreground)
                            .text_xs()
                            .font_semibold()
                            .child(format!("{n}")),
                    )
                } else if highlight_count {
                    el.child(Tag::primary().xsmall().rounded_full().child(format!("{n}")))
                } else {
                    el.child(Tag::secondary().xsmall().rounded_full().child(format!("{n}")))
                }
            })
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_tasks = self
            .snapshot
            .tasks
            .iter()
            .filter(|t| !t.phase.is_terminal())
            .count();
        let installed_count = self.snapshot.state.installed.len();
        let uninst_count = self
            .snapshot
            .catalog_apps
            .iter()
            .filter(|e| !self.snapshot.state.installed.contains_key(&e.summary.id))
            .count();
        let unity_proj_count = self.snapshot.config.unity_projects.len();
        let hotkey_label = self.snapshot.config.ui.quick_launch_hotkey.clone();
        let quick_tx = self.desktop_tx.clone();

        v_flex()
            .w(px(224.0))
            .flex_shrink_0()
            .h_full()
            .p_3()
            .gap_2()
            .border_r_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .justify_between()
            .child(
                v_flex()
                    .gap_4()
                    // Brand header
                    .child(
                        h_flex()
                            .px_2()
                            .py_2()
                            .gap_3()
                            .items_center()
                            .child(img(Arc::clone(&self.brand_icon)).size(px(38.0)).rounded_xl())
                            .child(
                                v_flex()
                                    .gap(px(1.0))
                                    .child(div().text_lg().font_bold().child("Drydock"))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!("工作区 · v{}", env!("CARGO_PKG_VERSION"))),
                                    ),
                            ),
                    )
                    // Spotlight Quick Launch trigger bar
                    .child(
                        h_flex()
                            .id("sidebar-quick-launch")
                            .w_full()
                            .px_3()
                            .py_2_5()
                            .rounded_xl()
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(cx.theme().secondary)
                            .justify_between()
                            .items_center()
                            .cursor_pointer()
                            .hover(|s| s.border_color(cx.theme().primary))
                            .on_click(cx.listener(move |_, _, _, _| {
                                let _ = quick_tx.send(DesktopEvent::ToggleQuickLauncher);
                            }))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(
                                        Icon::new(IconName::Search)
                                            .small()
                                            .text_color(cx.theme().muted_foreground),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child("快速启动..."),
                                    ),
                            )
                            .when(!hotkey_label.is_empty(), |el| el.child(Kbd::label(hotkey_label))),
                    )
                    // Main Workspace Group
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .px_2()
                                    .pt_2()
                                    .pb_1()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("应用"),
                            )
                            .child(self.render_nav_row(
                                "nav-installed",
                                IconName::LayoutDashboard,
                                "我的应用",
                                Some((installed_count, false)),
                                NavTab::Installed,
                                cx,
                            ))
                            .child(self.render_nav_row(
                                "nav-store",
                                IconName::Inbox,
                                "发现应用",
                                Some((uninst_count, false)),
                                NavTab::Store,
                                cx,
                            ))
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .px_2()
                                    .pt_2()
                                    .pb_1()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("工作区"),
                            )
                            .child(self.render_nav_row(
                                "nav-unity-proj",
                                IconName::Cpu,
                                "Unity 项目",
                                Some((unity_proj_count, false)),
                                NavTab::UnityProjects,
                                cx,
                            ))
                            .child(self.render_nav_row(
                                "nav-local",
                                IconName::SquareTerminal,
                                "本机应用",
                                None,
                                NavTab::LocalApps,
                                cx,
                            )),
                    )
                    // System & Admin Group
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                div()
                                    .px_2()
                                    .pt_2()
                                    .pb_1()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("管理"),
                            )
                            .child(self.render_nav_row(
                                "nav-tasks",
                                IconName::ArrowDown,
                                "任务队列",
                                Some((active_tasks, true)),
                                NavTab::Tasks,
                                cx,
                            ))
                            .child(self.render_nav_row(
                                "nav-settings",
                                IconName::Settings,
                                "设置与仓库",
                                None,
                                NavTab::Settings,
                                cx,
                            ))
                            .when(self.packager_enabled, |el| {
                                el.child(self.render_nav_row(
                                    "nav-pack",
                                    IconName::Frame,
                                    "打包与发布",
                                    None,
                                    NavTab::Packager,
                                    cx,
                                ))
                            }),
                    ),
            )
            .child(
                v_flex()
                    .pt_3()
                    .gap_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("sidebar-refresh")
                            .outline()
                            .small()
                            .w_full()
                            .icon(IconName::RefreshCw)
                            .label("刷新应用仓库")
                            .on_click(cx.listener(|this, _, _, cx| this.trigger_refresh(cx))),
                    ),
            )
    }

    fn collect_catalog_entries(&self) -> Vec<CatalogAppEntry> {
        let mut apps = self.snapshot.catalog_apps.clone();
        for (id, entry) in &self.snapshot.state.installed {
            if !apps.iter().any(|a| &a.summary.id == id) {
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

    fn render_installed_home_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let all_entries = self.collect_catalog_entries();
        let query = self.search_query.trim();

        let installed_count = self.snapshot.state.installed.len();
        let updatable_count = all_entries
            .iter()
            .filter(|entry| {
                self.snapshot
                    .state
                    .installed
                    .get(&entry.summary.id)
                    .is_some_and(|installed| installed.version != entry.summary.latest_version)
            })
            .count();

        let mut installed_entries: Vec<CatalogAppEntry> = all_entries
            .into_iter()
            .filter(|e| self.snapshot.state.installed.contains_key(&e.summary.id))
            .filter(|e| {
                let mut extras: Vec<&str> = vec![
                    &e.summary.id,
                    &e.summary.category,
                    &e.summary.summary,
                    &e.source_name,
                ];
                for t in &e.summary.tags {
                    extras.push(t.as_str());
                }
                matches_pinyin_query(query, &e.summary.name, &extras)
            })
            .collect();

        installed_entries.sort_by_key(|entry| {
            std::cmp::Reverse(
                self.snapshot
                    .state
                    .launch_history
                    .get(&format!("drydock:{}", entry.summary.id))
                    .map_or(0, |history| history.last_launched_at.timestamp_millis()),
            )
        });

        let active_task_count = self
            .snapshot
            .tasks
            .iter()
            .filter(|task| !task.phase.is_terminal())
            .count();

        let mut list = v_flex().w_full().gap_3();
        if installed_entries.is_empty() {
            list = list.child(
                v_flex()
                    .w_full()
                    .py_12()
                    .px_6()
                    .gap_3()
                    .items_center()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(
                        Icon::new(IconName::LayoutDashboard)
                            .large()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(div().text_base().font_semibold().child(if query.is_empty() {
                        "还没有已安装的应用"
                    } else {
                        "没有匹配的已安装应用"
                    }))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("从内网 SMB / HTTP / 本地分发源添加并安装应用后，会在这里直接展示。"),
                    )
                    .child(
                        Button::new("empty-go-store")
                            .primary()
                            .icon(IconName::Plus)
                            .label("添加应用")
                            .on_click(cx.listener(|this, _, _, cx| this.open_add_apps_store(cx))),
                    ),
            );
        } else {
            for entry in &installed_entries {
                list = list.child(self.render_app_card(entry, true, cx));
            }
        }

        v_flex()
            .w_full()
            .gap_5()
            .child(
                h_flex()
                    .w_full()
                    .px_6()
                    .py_5()
                    .gap_5()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .rounded_xl()
                    .bg(cx.theme().primary)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(250.0))
                            .gap_2()
                            .text_color(cx.theme().primary_foreground)
                            .child(div().text_xl().font_bold().child("你的应用，随时就绪"))
                            .child(
                                div()
                                    .text_sm()
                                    .child("启动常用工具、管理安装位置，并从团队仓库获取更新。"),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .flex_wrap()
                                    .pt_1()
                                    .child(
                                        Button::new("home-add-app")
                                            .primary()
                                            .small()
                                            .icon(IconName::Plus)
                                            .label("添加应用")
                                            .on_click(
                                                cx.listener(|this, _, _, cx| this.open_add_apps_store(cx)),
                                            ),
                                    )
                                    .child(
                                        Button::new("home-open-tasks")
                                            .outline()
                                            .small()
                                            .icon(IconName::ArrowDown)
                                            .label("查看任务")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.active_tab = NavTab::Tasks;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(Self::home_metric("已安装", installed_count.to_string(), cx))
                            .child(Self::home_metric("可更新", updatable_count.to_string(), cx))
                            .child(Self::home_metric("进行中", active_task_count.to_string(), cx)),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .flex_wrap()
                    .items_center()
                    .child(
                        div().flex_1().min_w(px(240.0)).child(
                            Input::new(&self.search_input)
                                .prefix(Icon::new(IconName::Search).small())
                                .cleanable(true),
                        ),
                    )
                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(
                        if query.is_empty() {
                            format!("{} 个应用 · 最近使用优先", installed_entries.len())
                        } else {
                            format!("找到 {} 个应用", installed_entries.len())
                        },
                    )),
            )
            .child(list)
    }

    fn home_metric(label: &'static str, value: String, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .w(px(104.0))
            .px_3()
            .py_2()
            .gap_1()
            .rounded_lg()
            .bg(cx.theme().background)
            .child(div().text_lg().font_bold().child(value))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(label),
            )
    }

    fn render_store_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let all_entries = self.snapshot.catalog_apps.clone();

        let mut source_chips: Vec<(String, String)> = Vec::new();
        let mut seen_src = HashSet::new();
        let mut category_chips: Vec<String> = Vec::new();
        let mut seen_cat = HashSet::new();

        for e in &all_entries {
            if seen_src.insert(e.source_id.clone()) {
                source_chips.push((e.source_id.clone(), e.source_name.clone()));
            }
            if !e.summary.category.trim().is_empty() && seen_cat.insert(e.summary.category.clone()) {
                category_chips.push(e.summary.category.clone());
            }
        }

        let query = self.search_query.trim();
        let filtered: Vec<CatalogAppEntry> = all_entries
            .into_iter()
            .filter(|e| {
                let installed = self.snapshot.state.installed.get(&e.summary.id);
                match self.store_filter {
                    StoreFilter::NotInstalled => installed.is_none(),
                    StoreFilter::All => true,
                    StoreFilter::Installed => installed.is_some(),
                    StoreFilter::Updatable => {
                        installed.is_some_and(|i| i.version != e.summary.latest_version)
                    }
                }
            })
            .filter(|e| self.source_filter.as_ref().is_none_or(|sid| &e.source_id == sid))
            .filter(|e| {
                self.category_filter
                    .as_ref()
                    .is_none_or(|cat| &e.summary.category == cat)
            })
            .filter(|e| {
                let mut extras: Vec<&str> = vec![
                    &e.summary.id,
                    &e.summary.category,
                    &e.summary.summary,
                    &e.source_name,
                ];
                for t in &e.summary.tags {
                    extras.push(t.as_str());
                }
                matches_pinyin_query(query, &e.summary.name, &extras)
            })
            .collect();

        let status_bar = {
            let status_chip = |id: &'static str, label: &'static str, f: StoreFilter| {
                let mut b =
                    Button::new(id)
                        .xsmall()
                        .label(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.store_filter = f;
                            cx.notify();
                        }));
                b = if self.store_filter == f {
                    b.primary()
                } else {
                    b.outline()
                };
                b
            };
            h_flex()
                .gap_1()
                .items_center()
                .flex_wrap()
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .mr_1()
                        .child("状态:"),
                )
                .child(status_chip("f-st-uninst", "未安装", StoreFilter::NotInstalled))
                .child(status_chip("f-st-all", "全部", StoreFilter::All))
                .child(status_chip("f-st-upd", "可更新", StoreFilter::Updatable))
                .child(status_chip("f-st-inst", "已安装", StoreFilter::Installed))
        };

        let show_sources = source_chips.len() > 1;
        let source_bar = if show_sources {
            let mut bar = h_flex().gap_1().items_center().flex_wrap().child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .mr_1()
                    .child("来源:"),
            );
            let mut all_btn = Button::new("f-src-all")
                .xsmall()
                .label("全部源")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.source_filter = None;
                    cx.notify();
                }));
            all_btn = if self.source_filter.is_none() {
                all_btn.primary()
            } else {
                all_btn.outline()
            };
            bar = bar.child(all_btn);
            for (sid, sname) in source_chips {
                let active = self.source_filter.as_deref() == Some(sid.as_str());
                let sid_click = sid.clone();
                let mut b = Button::new(SharedString::from(format!("f-src-{sid}")))
                    .xsmall()
                    .label(sname)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.source_filter = Some(sid_click.clone());
                        cx.notify();
                    }));
                b = if active { b.primary() } else { b.outline() };
                bar = bar.child(b);
            }
            Some(bar)
        } else {
            None
        };

        let show_cats = category_chips.len() > 1;
        let cat_bar = if show_cats {
            let mut bar = h_flex().gap_1().items_center().flex_wrap().child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .mr_1()
                    .child("分类:"),
            );
            let mut all_btn = Button::new("f-cat-all")
                .xsmall()
                .label("全部分类")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.category_filter = None;
                    cx.notify();
                }));
            all_btn = if self.category_filter.is_none() {
                all_btn.primary()
            } else {
                all_btn.outline()
            };
            bar = bar.child(all_btn);
            for cat in category_chips {
                let active = self.category_filter.as_deref() == Some(cat.as_str());
                let cat_click = cat.clone();
                let mut b = Button::new(SharedString::from(format!("f-cat-{cat}")))
                    .xsmall()
                    .label(cat)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.category_filter = Some(cat_click.clone());
                        cx.notify();
                    }));
                b = if active { b.primary() } else { b.outline() };
                bar = bar.child(b);
            }
            Some(bar)
        } else {
            None
        };

        let mut list = v_flex().w_full().gap_3();
        if filtered.is_empty() {
            list = list.child(
                v_flex()
                    .w_full()
                    .py_12()
                    .px_6()
                    .gap_2()
                    .items_center()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(
                        Icon::new(IconName::Inbox)
                            .large()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(div().text_base().font_semibold().child("当前筛选下暂无应用"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("可以切换上方筛选条件，或前往「设置与分发源」添加新的分发源。"),
                    ),
            );
        } else {
            for entry in &filtered {
                list = list.child(self.render_app_card(entry, false, cx));
            }
        }

        v_flex()
            .w_full()
            .gap_4()
            .child(
                h_flex()
                    .w_full()
                    .px_5()
                    .py_4()
                    .gap_4()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w(px(240.0))
                            .gap_3()
                            .items_center()
                            .child(
                                h_flex()
                                    .size(px(44.0))
                                    .flex_shrink_0()
                                    .rounded_xl()
                                    .bg(cx.theme().background)
                                    .items_center()
                                    .justify_center()
                                    .child(Icon::new(IconName::Inbox).large().text_color(cx.theme().primary)),
                            )
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(div().text_xl().font_bold().child("应用库"))
                                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(
                                        format!("浏览团队仓库中的应用，已匹配 {} 项", filtered.len()),
                                    )),
                            ),
                    )
                    .child(
                        Button::new("back-to-installed")
                            .outline()
                            .small()
                            .icon(IconName::ArrowLeft)
                            .label("我的应用")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.active_tab = NavTab::Installed;
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .flex_wrap()
                    .items_center()
                    .child(
                        div().flex_1().min_w(px(240.0)).child(
                            Input::new(&self.search_input)
                                .prefix(Icon::new(IconName::Search).small())
                                .cleanable(true),
                        ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("{} 个应用", filtered.len())),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .px_4()
                    .py_3()
                    .gap_2()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(status_bar)
                    .when_some(source_bar, |el, bar| el.child(bar))
                    .when_some(cat_bar, |el, bar| el.child(bar)),
            )
            .child(list)
    }

    fn render_app_card(
        &self,
        entry: &CatalogAppEntry,
        allow_repository_migration: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let app = &entry.summary;
        let installed = self.snapshot.state.installed.get(&app.id);
        let manifest_format = self.snapshot.manifests.get(&app.id).and_then(|m| match m {
            AppManifest::Portable(p) => p.latest_release().map(|r| r.artifact.format),
            _ => None,
        });

        let has_update = installed.is_some_and(|i| i.version != app.latest_version);
        let badge = kind_badge(app.kind, manifest_format);

        let avatar_icon = match (app.kind, manifest_format) {
            (AppKind::UnityEditor, _) => IconName::Cpu,
            (AppKind::Portable, Some(ArtifactFormat::RawExe)) => IconName::SquareTerminal,
            (AppKind::Portable, _) => IconName::Folder,
            (AppKind::Installer, _) => IconName::HardDrive,
        };

        let status_tag = match (installed.is_some(), has_update) {
            (true, true) => Tag::warning().xsmall().child("可更新"),
            (true, false) => Tag::success().xsmall().child("已安装"),
            (false, _) => Tag::secondary().xsmall().child("未安装"),
        };

        let install_dir = installed.map(|i| self.engine.layout().resolve_stored_path(&i.install_dir));
        let install_path_text = installed
            .zip(install_dir.as_ref())
            .map(|(i, dir)| format!("v{} · {}", i.version, dir.display()));

        let menu_expanded = self.expanded_app_menu.as_deref() == Some(app.id.as_str());
        let pin_key = format!("drydock:{}", app.id);
        let is_pinned = self
            .snapshot
            .config
            .pinned_quick_keys
            .iter()
            .any(|k| k == &pin_key);

        let mut primary_actions = h_flex().flex_shrink_0().flex_wrap().gap_2().items_center();
        if install_dir.is_some() {
            let launch_id = app.id.clone();
            primary_actions = primary_actions.child(
                Button::new(SharedString::from(format!("launch-{}", app.id)))
                    .primary()
                    .small()
                    .icon(IconName::Play)
                    .label("启动")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.trigger_launch(launch_id.clone(), cx);
                    })),
            );
            if has_update {
                let entry_clone = entry.clone();
                primary_actions = primary_actions.child(
                    Button::new(SharedString::from(format!("upgrade-{}", app.id)))
                        .outline()
                        .small()
                        .icon(IconName::ArrowUp)
                        .label(format!("升级 {}", app.latest_version))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_install_dialog(&entry_clone, window, cx);
                        })),
                );
            }
            let toggle_id = app.id.clone();
            primary_actions = primary_actions.child(
                Button::new(SharedString::from(format!("more-{}", app.id)))
                    .ghost()
                    .small()
                    .icon(if menu_expanded {
                        IconName::ChevronUp
                    } else {
                        IconName::Ellipsis
                    })
                    .label("更多")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.expanded_app_menu.as_deref() == Some(toggle_id.as_str()) {
                            this.expanded_app_menu = None;
                        } else {
                            this.expanded_app_menu = Some(toggle_id.clone());
                        }
                        cx.notify();
                    })),
            );
        } else {
            let entry_clone = entry.clone();
            primary_actions = primary_actions.child(
                Button::new(SharedString::from(format!("install-{}", app.id)))
                    .primary()
                    .small()
                    .icon(IconName::ArrowDown)
                    .label("安装...")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_install_dialog(&entry_clone, window, cx);
                    })),
            );
        }

        let overflow_bar = install_dir.filter(|_| menu_expanded).map(|dir| {
            let reloc_id = app.id.clone();
            let reloc_name = app.name.clone();
            let reloc_dir = dir.display().to_string();
            let uninstall_id = app.id.clone();
            let pin_k = pin_key;
            let package_id = app.id.clone();
            let package_name = app.name.clone();
            let can_relocate = match self.snapshot.manifests.get(&app.id) {
                Some(AppManifest::Portable(manifest)) => manifest.allow_custom_dir,
                Some(AppManifest::UnityEditor(manifest)) => manifest.allow_custom_dir,
                _ => app.kind != AppKind::Installer,
            };
            h_flex()
                .w_full()
                .px_4()
                .py_2()
                .gap_2()
                .flex_wrap()
                .justify_end()
                .items_center()
                .border_t_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().background)
                .child(
                    Button::new(SharedString::from(format!("pin-app-{}", app.id)))
                        .outline()
                        .xsmall()
                        .icon(if is_pinned {
                            IconName::StarOff
                        } else {
                            IconName::Star
                        })
                        .label(if is_pinned {
                            "取消置顶"
                        } else {
                            "快速启动置顶"
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let eng = Arc::clone(&this.engine);
                            let k = pin_k.clone();
                            this.tokio.spawn(async move {
                                let _ = eng.toggle_pin_quick_key(&k).await;
                            });
                            cx.notify();
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("open-dir-{}", app.id)))
                        .outline()
                        .xsmall()
                        .icon(IconName::FolderOpen)
                        .label("打开目录")
                        .on_click(cx.listener(move |_, _, _, _| {
                            open_folder_in_file_manager(&dir);
                        })),
                )
                .when(can_relocate, |bar| {
                    bar.child(
                        Button::new(SharedString::from(format!("reloc-{}", app.id)))
                            .outline()
                            .xsmall()
                            .icon(IconName::Replace)
                            .label("迁移目录")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_relocate_dialog(
                                    reloc_id.clone(),
                                    reloc_name.clone(),
                                    reloc_dir.clone(),
                                    window,
                                    cx,
                                );
                            })),
                    )
                })
                .when(
                    allow_repository_migration && app.kind == AppKind::Portable,
                    |bar| {
                        bar.child(
                            Button::new(SharedString::from(format!("repo-migrate-{}", app.id)))
                                .outline()
                                .xsmall()
                                .icon(IconName::Package)
                                .label("打包到内部仓库")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let engine = Arc::clone(&this.engine);
                                    let tokio = this.tokio.clone();
                                    let package_id = package_id.clone();
                                    this.expanded_app_menu = None;
                                    this.status_toast =
                                        Some(format!("正在将「{package_name}」打包到内部仓库…"));
                                    cx.notify();
                                    tokio.spawn(async move {
                                        match engine.pack_installed_app_to_repository(&package_id).await {
                                            Ok(path) => {
                                                engine
                                                    .set_notice(Some(format!(
                                                        "已打包到内部仓库：{}",
                                                        path.display()
                                                    )))
                                                    .await
                                            }
                                            Err(error) => {
                                                engine
                                                    .set_notice(Some(format!("打包到仓库失败：{error}")))
                                                    .await
                                            }
                                        }
                                    });
                                })),
                        )
                    },
                )
                .child(
                    Button::new(SharedString::from(format!("uninstall-{}", app.id)))
                        .danger()
                        .xsmall()
                        .icon(IconName::Delete)
                        .label("卸载")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.trigger_uninstall(uninstall_id.clone(), cx);
                        })),
                )
        });

        let icon_source = if let Some(inst) = installed {
            self.snapshot
                .installed_app_icon_path(self.engine.layout(), &app.id, inst)
        } else {
            self.snapshot.catalog_icon_path(&app.id)
        };
        let native_icon = icon_source
            .as_deref()
            .and_then(|p| self.icon_cache.get(p, &self.snapshot.file_icons));

        v_flex()
            .w_full()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .overflow_hidden()
            .child(
                h_flex()
                    .w_full()
                    .p_4()
                    .justify_between()
                    .items_center()
                    .gap_4()
                    .flex_wrap()
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w(px(220.0))
                            .gap_3()
                            .items_center()
                            .overflow_hidden()
                            .child(
                                h_flex()
                                    .size(px(42.0))
                                    .flex_shrink_0()
                                    .rounded_xl()
                                    .bg(cx.theme().background)
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .items_center()
                                    .justify_center()
                                    .map(|tile| match native_icon {
                                        Some(icon_img) => {
                                            tile.child(img(icon_img).size(px(26.0)).rounded_md())
                                        }
                                        None => tile.child(Icon::new(avatar_icon)),
                                    }),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .overflow_hidden()
                                    .gap_1()
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .flex_wrap()
                                            .child(div().text_base().font_semibold().child(app.name.clone()))
                                            .child(status_tag)
                                            .child(Tag::secondary().xsmall().child(badge))
                                            .when(!app.category.is_empty(), |el| {
                                                el.child(
                                                    Tag::secondary()
                                                        .xsmall()
                                                        .outline()
                                                        .child(app.category.clone()),
                                                )
                                            })
                                            .when(is_pinned, |el| {
                                                el.child(Tag::warning().xsmall().outline().child("置顶"))
                                            }),
                                    )
                                    .when(!app.summary.is_empty(), |el| {
                                        el.child(
                                            div()
                                                .text_sm()
                                                .text_color(cx.theme().muted_foreground)
                                                .truncate()
                                                .child(app.summary.clone()),
                                        )
                                    })
                                    .child(h_flex().gap_2().items_center().flex_wrap().child(
                                        div().text_xs().text_color(cx.theme().muted_foreground).child(
                                            format!("{} · v{}", entry.source_name, app.latest_version),
                                        ),
                                    ))
                                    .when_some(install_path_text, |el, txt| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .truncate()
                                                .child(txt),
                                        )
                                    }),
                            ),
                    )
                    .child(primary_actions),
            )
            .when_some(overflow_bar, |el, bar| el.child(bar))
    }

    fn render_install_panel(&self, dlg: &PendingInstallDialog, cx: &mut Context<Self>) -> impl IntoElement {
        let manifest = self.snapshot.manifests.get(&dlg.app_id);
        let is_installer = matches!(manifest, Some(AppManifest::Installer(_)));
        let allow_custom_dir = match manifest {
            Some(AppManifest::UnityEditor(manifest)) => manifest.allow_custom_dir,
            Some(AppManifest::Portable(manifest)) => manifest.allow_custom_dir,
            _ => false,
        };
        let operation = if dlg.is_upgrade { "升级" } else { "安装" };
        let unity_manifest = match self.snapshot.manifests.get(&dlg.app_id) {
            Some(AppManifest::UnityEditor(u)) => Some(u),
            _ => None,
        };

        let total_bytes: u64 = match self.snapshot.manifests.get(&dlg.app_id) {
            Some(AppManifest::UnityEditor(u)) => {
                let mut sum = u.base.artifact.size;
                for m in &u.modules {
                    if dlg.selected_modules.contains(&m.id) {
                        sum = sum.saturating_add(m.artifact.size);
                    }
                }
                sum
            }
            Some(AppManifest::Portable(p)) => p.latest_release().map(|r| r.artifact.size).unwrap_or(0),
            Some(AppManifest::Installer(n)) => n.install.artifact.size,
            None => 0,
        };

        let mut modules_section = v_flex().w_full().gap_2();
        if let Some(unity) = unity_manifest
            && !unity.modules.is_empty()
        {
            modules_section = modules_section.child(
                div()
                    .text_sm()
                    .font_semibold()
                    .child("选择要同时安装的 Unity 模块（自动合并单次 UAC 静默安装）："),
            );
            for m in &unity.modules {
                let mid = m.id.clone();
                let deps = m.depends_on.clone();
                let checked = dlg.selected_modules.contains(&m.id);
                let label = format!("{} ({})", m.name, format_bytes(m.artifact.size));
                modules_section = modules_section.child(
                    Checkbox::new(SharedString::from(format!("mod-{mid}")))
                        .label(label)
                        .checked(checked)
                        .on_change(cx.listener(move |this, is_checked, _, cx| {
                            if let Some(active) = &mut this.install_dialog {
                                if *is_checked {
                                    active.selected_modules.insert(mid.clone());
                                    for d in &deps {
                                        active.selected_modules.insert(d.clone());
                                    }
                                } else {
                                    active.selected_modules.remove(&mid);
                                }
                                cx.notify();
                            }
                        })),
                );
            }
        }

        let default_dir_reset = dlg.default_dir.clone();
        let dir_input_browse = dlg.target_dir_input.clone();
        let app_id_sub = dlg.app_id.clone();
        let heading = if dlg.is_upgrade {
            "升级前检查"
        } else {
            "安装前检查"
        };

        v_flex()
            .w_full()
            .p_4()
            .gap_3()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().primary)
            .bg(cx.theme().secondary)
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_base()
                            .font_bold()
                            .child(format!("{operation}配置 · {}", dlg.app_name)),
                    )
                    .child(
                        Tag::info()
                            .xsmall()
                            .outline()
                            .child(format!("下载量 {}", format_bytes(total_bytes))),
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
                    .child(if is_installer {
                        "此应用由系统安装器管理，安装位置由安装器决定。"
                    } else if dlg.is_upgrade && unity_manifest.is_some() {
                        "升级默认使用当前安装目录，已安装的 Unity 模块已为你选中。"
                    } else if dlg.is_upgrade {
                        "升级默认使用当前安装目录。需要更换安装位置时，可在应用的更多菜单中迁移目录。"
                    } else if allow_custom_dir {
                        "应用将安装到独立目录。选择上级目录时会自动避开 Drydock 数据目录。"
                    } else {
                        "此应用使用仓库指定的安装目录。"
                    }),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(180.0))
                            .p_3()
                            .gap_1()
                            .rounded_lg()
                            .bg(cx.theme().background)
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("操作"),
                            )
                            .child(div().text_sm().font_semibold().child(operation)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(180.0))
                            .p_3()
                            .gap_1()
                            .rounded_lg()
                            .bg(cx.theme().background)
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("预计下载"),
                            )
                            .child(div().text_sm().font_semibold().child(format_bytes(total_bytes))),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(180.0))
                            .p_3()
                            .gap_1()
                            .rounded_lg()
                            .bg(cx.theme().background)
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("安装位置"),
                            )
                            .child(div().text_sm().font_semibold().child(if allow_custom_dir {
                                "可自定义"
                            } else if is_installer {
                                "由安装程序管理"
                            } else {
                                "仓库默认路径"
                            })),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .font_semibold()
                            .text_color(cx.theme().muted_foreground)
                            .child(heading),
                    )
                    .child(div().flex_1().h(px(1.0)).bg(cx.theme().border)),
            )
            .when(!is_installer, |panel| {
                panel.child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .text_xs()
                                .font_semibold()
                                .text_color(cx.theme().muted_foreground)
                                .child(if dlg.is_upgrade {
                                    "当前安装目录"
                                } else {
                                    "独立目标安装目录"
                                }),
                        )
                        .when(!allow_custom_dir, |section| {
                            section.child(div().text_sm().child(dlg.default_dir.clone()))
                        })
                        .when(allow_custom_dir, |section| {
                            section.child(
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
                                        Button::new("browse-install-dir")
                                            .outline()
                                            .small()
                                            .icon(IconName::FolderOpen)
                                            .label("选择目录")
                                            .on_click(cx.listener(move |_, _, window, cx| {
                                                Self::browse_folder_into(
                                                    dir_input_browse.clone(),
                                                    "选择应用安装目录",
                                                    Some(app_id_sub.clone()),
                                                    false,
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                    .child(
                                        Button::new("reset-install-dir")
                                            .ghost()
                                            .small()
                                            .label(if dlg.is_upgrade {
                                                "恢复当前目录"
                                            } else {
                                                "恢复默认"
                                            })
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                if let Some(active) = &this.install_dialog {
                                                    active.target_dir_input.update(cx, |input, cx| {
                                                        input.set_value(
                                                            default_dir_reset.clone(),
                                                            window,
                                                            cx,
                                                        );
                                                    });
                                                }
                                            })),
                                    ),
                            )
                        }),
                )
            })
            .child(modules_section)
            .child(
                h_flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("cancel-install-dlg")
                            .ghost()
                            .small()
                            .label("取消")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.install_dialog = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("confirm-install-dlg")
                            .primary()
                            .small()
                            .icon(if dlg.is_upgrade {
                                IconName::ArrowUp
                            } else {
                                IconName::ArrowDown
                            })
                            .label(if dlg.is_upgrade {
                                "开始升级"
                            } else {
                                "开始安装"
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_install(cx))),
                    ),
            )
    }

    fn render_relocate_panel(&self, dlg: &PendingRelocateDialog, cx: &mut Context<Self>) -> impl IntoElement {
        let dir_input_browse = dlg.target_dir_input.clone();
        let current_path = PathBuf::from(&dlg.current_dir);
        let app_subdir = current_path
            .file_name()
            .map(|name| name.to_owned())
            .unwrap_or_else(|| dlg.app_id.clone().into());
        let destination_hint = sanitize_user_path(&dlg.target_dir_input.read(cx).value());
        v_flex()
            .w_full()
            .p_4()
            .gap_3()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().success)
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
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.relocate_dialog = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("confirm-reloc")
                            .primary()
                            .small()
                            .icon(IconName::Replace)
                            .label("开始迁移")
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_relocate(cx))),
                    ),
            )
    }

    fn render_local_apps_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pinned_set: HashSet<&str> = self
            .snapshot
            .config
            .pinned_quick_keys
            .iter()
            .map(String::as_str)
            .collect();
        let hidden_set: HashSet<&str> = self
            .snapshot
            .config
            .hidden_start_menu_ids
            .iter()
            .map(String::as_str)
            .collect();

        // 1. Custom local apps
        let mut custom_list = v_flex().w_full().gap_2();
        if self.snapshot.config.custom_apps.is_empty() {
            custom_list = custom_list.child(
                div()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("尚未手动登记本机绿色应用。添加后可直接在 Alt+Space 中用拼音秒搜启动。"),
            );
        } else {
            for app in &self.snapshot.config.custom_apps {
                let launch_id = app.id.clone();
                let remove_id = app.id.clone();
                let pin_key = format!("custom:{}", app.id);
                let is_pinned = pinned_set.contains(pin_key.as_str());
                let exe_path_buf = PathBuf::from(&app.exe_path);
                let open_dir = exe_path_buf.parent().map(std::path::Path::to_path_buf);
                let custom_icon = self.icon_cache.get(&exe_path_buf, &self.snapshot.file_icons);
                custom_list = custom_list.child(
                    h_flex()
                        .w_full()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().background)
                        .justify_between()
                        .items_center()
                        .gap_3()
                        .child(
                            h_flex()
                                .flex_1()
                                .gap_3()
                                .items_center()
                                .overflow_hidden()
                                .child(
                                    h_flex()
                                        .size(px(34.0))
                                        .flex_shrink_0()
                                        .rounded_lg()
                                        .bg(cx.theme().secondary)
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .items_center()
                                        .justify_center()
                                        .map(|tile| match custom_icon {
                                            Some(icon_img) => {
                                                tile.child(img(icon_img).size(px(22.0)).rounded_sm())
                                            }
                                            None => tile.child(Icon::new(IconName::SquareTerminal).small()),
                                        }),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .overflow_hidden()
                                        .gap(px(2.0))
                                        .child(
                                            h_flex()
                                                .gap_2()
                                                .items_center()
                                                .child(
                                                    div().text_sm().font_semibold().child(app.name.clone()),
                                                )
                                                .child(Tag::secondary().xsmall().child(app.category.clone()))
                                                .when(is_pinned, |el| {
                                                    el.child(Tag::warning().xsmall().outline().child("置顶"))
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .truncate()
                                                .child(app.exe_path.clone()),
                                        ),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_shrink_0()
                                .gap_1()
                                .child(
                                    Button::new(SharedString::from(format!("run-custom-{}", app.id)))
                                        .primary()
                                        .xsmall()
                                        .icon(IconName::Play)
                                        .label("启动")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let eng = Arc::clone(&this.engine);
                                            let id = launch_id.clone();
                                            this.tokio.spawn(async move {
                                                if let Err(e) = eng.launch_custom_app(&id).await {
                                                    eng.set_notice(Some(format!("启动失败: {e}"))).await;
                                                }
                                            });
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("pin-custom-{}", app.id)))
                                        .outline()
                                        .xsmall()
                                        .label(if is_pinned { "取消置顶" } else { "置顶" })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let eng = Arc::clone(&this.engine);
                                            let k = pin_key.clone();
                                            this.tokio.spawn(async move {
                                                let _ = eng.toggle_pin_quick_key(&k).await;
                                            });
                                            cx.notify();
                                        })),
                                )
                                .when_some(open_dir, |el, dir| {
                                    el.child(
                                        Button::new(SharedString::from(format!("dir-custom-{}", app.id)))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::FolderOpen)
                                            .on_click(cx.listener(move |_, _, _, _| {
                                                open_folder_in_file_manager(&dir);
                                            })),
                                    )
                                })
                                .child(
                                    Button::new(SharedString::from(format!("rm-custom-{}", app.id)))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Delete)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let eng = Arc::clone(&this.engine);
                                            let id = remove_id.clone();
                                            this.tokio.spawn(async move {
                                                let _ = eng.remove_custom_app(&id).await;
                                            });
                                            cx.notify();
                                        })),
                                ),
                        ),
                );
            }
        }

        // 2. Scanned Start Menu apps viewer & manager
        let sm_query = self.sm_search_query.trim();
        let total_sm = self.snapshot.start_menu_apps.len();
        let hidden_count = self
            .snapshot
            .start_menu_apps
            .iter()
            .filter(|a| hidden_set.contains(a.id.as_str()))
            .count();

        let filtered_sm: Vec<_> = self
            .snapshot
            .start_menu_apps
            .iter()
            .filter(|a| self.sm_show_hidden || !hidden_set.contains(a.id.as_str()))
            .filter(|a| matches_pinyin_query(sm_query, &a.name, &[&a.folder_category]))
            .collect();

        let mut sm_rows = v_flex().w_full().gap_2();
        if filtered_sm.is_empty() {
            sm_rows = sm_rows.child(
                div()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(if total_sm == 0 {
                        "当前没有扫描到 Windows 开始菜单应用（可在右上角点击「重新扫描」）。"
                    } else {
                        "没有匹配的开始菜单应用。"
                    }),
            );
        } else {
            for sm in filtered_sm.iter().take(60) {
                let is_hidden = hidden_set.contains(sm.id.as_str());
                let is_pinned = pinned_set.contains(sm.id.as_str());
                let sm_launch_id = sm.id.clone();
                let sm_pin_id = sm.id.clone();
                let sm_hide_id = sm.id.clone();
                let sm_dir = sm.shortcut_path.parent().map(std::path::Path::to_path_buf);
                let sm_icon = self.icon_cache.get(&sm.shortcut_path, &self.snapshot.file_icons);

                sm_rows = sm_rows.child(
                    h_flex()
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().background)
                        .justify_between()
                        .items_center()
                        .gap_3()
                        .child(
                            h_flex()
                                .flex_1()
                                .gap_3()
                                .items_center()
                                .overflow_hidden()
                                .child(
                                    h_flex()
                                        .size(px(34.0))
                                        .flex_shrink_0()
                                        .rounded_lg()
                                        .bg(cx.theme().secondary)
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .items_center()
                                        .justify_center()
                                        .map(|tile| match sm_icon {
                                            Some(icon_img) => {
                                                tile.child(img(icon_img).size(px(22.0)).rounded_sm())
                                            }
                                            None => tile.child(Icon::new(IconName::Folder).small()),
                                        }),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .overflow_hidden()
                                        .gap(px(2.0))
                                        .child(
                                            h_flex()
                                                .gap_2()
                                                .items_center()
                                                .child(div().text_sm().font_semibold().child(sm.name.clone()))
                                                .child(
                                                    Tag::secondary()
                                                        .xsmall()
                                                        .child(sm.folder_category.clone()),
                                                )
                                                .when(is_pinned, |el| {
                                                    el.child(Tag::warning().xsmall().outline().child("置顶"))
                                                })
                                                .when(is_hidden, |el| {
                                                    el.child(Tag::danger().xsmall().outline().child("已屏蔽"))
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .truncate()
                                                .child(sm.shortcut_path.display().to_string()),
                                        ),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_shrink_0()
                                .gap_1()
                                .child(
                                    Button::new(SharedString::from(format!("sm-run-{}", sm.id)))
                                        .primary()
                                        .xsmall()
                                        .icon(IconName::Play)
                                        .label("启动")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let eng = Arc::clone(&this.engine);
                                            let id = sm_launch_id.clone();
                                            this.tokio.spawn(async move {
                                                if let Err(e) = eng.launch_start_menu_app(&id).await {
                                                    eng.set_notice(Some(format!("启动失败: {e}"))).await;
                                                }
                                            });
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("sm-pin-{}", sm.id)))
                                        .outline()
                                        .xsmall()
                                        .label(if is_pinned { "取消置顶" } else { "置顶" })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let eng = Arc::clone(&this.engine);
                                            let id = sm_pin_id.clone();
                                            this.tokio.spawn(async move {
                                                let _ = eng.toggle_pin_quick_key(&id).await;
                                            });
                                            cx.notify();
                                        })),
                                )
                                .when_some(sm_dir, |el, dir| {
                                    el.child(
                                        Button::new(SharedString::from(format!("sm-dir-{}", sm.id)))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::FolderOpen)
                                            .on_click(cx.listener(move |_, _, _, _| {
                                                open_folder_in_file_manager(&dir);
                                            })),
                                    )
                                })
                                .child(
                                    Button::new(SharedString::from(format!("sm-hide-{}", sm.id)))
                                        .ghost()
                                        .xsmall()
                                        .icon(if is_hidden {
                                            IconName::Eye
                                        } else {
                                            IconName::EyeOff
                                        })
                                        .label(if is_hidden { "恢复" } else { "屏蔽" })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let eng = Arc::clone(&this.engine);
                                            let id = sm_hide_id.clone();
                                            this.tokio.spawn(async move {
                                                let _ = eng.toggle_hide_start_menu_app(&id).await;
                                            });
                                            cx.notify();
                                        })),
                                ),
                        ),
                );
            }
            if filtered_sm.len() > 60 {
                sm_rows = sm_rows.child(div().text_xs().text_color(cx.theme().muted_foreground).child(
                    format!(
                        "当前展示前 60 / {} 项，输入关键词或拼音缩写可精准定位。",
                        filtered_sm.len()
                    ),
                ));
            }
        }

        v_flex()
            .w_full()
            .gap_5()
            .child(
                h_flex()
                    .w_full()
                    .px_5()
                    .py_4()
                    .gap_4()
                    .flex_wrap()
                    .items_center()
                    .rounded_xl()
                    .bg(cx.theme().secondary)
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .size(px(46.0))
                            .flex_shrink_0()
                            .rounded_xl()
                            .bg(cx.theme().background)
                            .items_center()
                            .justify_center()
                            .child(
                                Icon::new(IconName::SquareTerminal)
                                    .large()
                                    .text_color(cx.theme().primary),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(240.0))
                            .gap_1()
                            .child(div().text_xl().font_bold().child("本机应用"))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("导入独立工具，或管理 Windows 开始菜单中已安装的软件。"),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(Self::home_metric(
                                "手动导入",
                                self.snapshot.config.custom_apps.len().to_string(),
                                cx,
                            ))
                            .child(Self::home_metric("开始菜单", total_sm.to_string(), cx)),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_4()
                    .flex_wrap()
                    .items_start()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(340.0))
                            .p_4()
                            .gap_3()
                            .rounded_xl()
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(cx.theme().secondary)
                            .child(
                                h_flex()
                                    .gap_3()
                                    .items_center()
                                    .child(
                                        h_flex()
                                            .size(px(38.0))
                                            .rounded_lg()
                                            .bg(cx.theme().background)
                                            .items_center()
                                            .justify_center()
                                            .child(
                                                Icon::new(IconName::FolderOpen)
                                                    .text_color(cx.theme().primary),
                                            ),
                                    )
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .gap(px(2.0))
                                            .child(div().text_base().font_semibold().child("导入本机应用"))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child("登记绿色软件或便携工具，之后可一键启动。"),
                                            ),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .flex_wrap()
                                    .items_center()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(200.0))
                                            .child(Input::new(&self.custom_exe_input)),
                                    )
                                    .child(
                                        Button::new("browse-custom-exe")
                                            .outline()
                                            .small()
                                            .icon(IconName::FolderOpen)
                                            .label("选择启动文件")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.browse_custom_exe(window, cx);
                                            })),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .flex_wrap()
                                    .items_center()
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(150.0))
                                            .child(Input::new(&self.custom_name_input)),
                                    )
                                    .child(div().w(px(136.0)).child(Input::new(&self.custom_category_input)))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(180.0))
                                            .child(Input::new(&self.custom_args_input)),
                                    )
                                    .child(
                                        Button::new("add-custom-app")
                                            .primary()
                                            .small()
                                            .icon(IconName::Plus)
                                            .label("导入")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.add_custom_local_app(window, cx);
                                            })),
                                    ),
                            )
                            .child(custom_list),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(340.0))
                            .p_4()
                            .gap_3()
                            .rounded_xl()
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(cx.theme().secondary)
                            .child(
                                h_flex()
                                    .gap_3()
                                    .items_center()
                                    .justify_between()
                                    .flex_wrap()
                                    .child(
                                        h_flex()
                                            .flex_1()
                                            .min_w(px(190.0))
                                            .gap_3()
                                            .items_center()
                                            .child(
                                                h_flex()
                                                    .size(px(38.0))
                                                    .rounded_lg()
                                                    .bg(cx.theme().background)
                                                    .items_center()
                                                    .justify_center()
                                                    .child(
                                                        Icon::new(IconName::Inbox)
                                                            .text_color(cx.theme().primary),
                                                    ),
                                            )
                                            .child(
                                                v_flex()
                                                    .gap(px(2.0))
                                                    .child(
                                                        div()
                                                            .text_base()
                                                            .font_semibold()
                                                            .child("开始菜单扫描"),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(cx.theme().muted_foreground)
                                                            .child(format!(
                                                                "{total_sm} 项 · {hidden_count} 项已屏蔽"
                                                            )),
                                                    ),
                                            ),
                                    )
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .flex_wrap()
                                            .child(
                                                Button::new("sm-toggle-hidden")
                                                    .outline()
                                                    .small()
                                                    .icon(if self.sm_show_hidden {
                                                        IconName::EyeOff
                                                    } else {
                                                        IconName::Eye
                                                    })
                                                    .label(if self.sm_show_hidden {
                                                        "隐藏已屏蔽项".to_owned()
                                                    } else {
                                                        format!("已屏蔽 ({hidden_count})")
                                                    })
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.sm_show_hidden = !this.sm_show_hidden;
                                                        cx.notify();
                                                    })),
                                            )
                                            .child(
                                                Button::new("rescan-start-menu")
                                                    .outline()
                                                    .small()
                                                    .icon(IconName::RefreshCw)
                                                    .label("重新扫描")
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        let eng = Arc::clone(&this.engine);
                                                        this.tokio.spawn(async move {
                                                            eng.refresh_start_menu_index().await;
                                                        });
                                                        this.status_toast =
                                                            Some("已重新扫描 Windows 开始菜单应用".into());
                                                        cx.notify();
                                                    })),
                                            ),
                                    ),
                            )
                            .child(
                                Input::new(&self.sm_search_input)
                                    .prefix(Icon::new(IconName::Search).small())
                                    .cleanable(true),
                            )
                            .child(sm_rows),
                    ),
            )
    }

    fn render_tasks_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_tasks: Vec<_> = self
            .snapshot
            .tasks
            .iter()
            .filter(|task| !task.phase.is_terminal())
            .rev()
            .collect();
        let finished_tasks: Vec<_> = self
            .snapshot
            .tasks
            .iter()
            .filter(|task| task.phase.is_terminal())
            .rev()
            .collect();

        let mut active_list = v_flex().w_full().gap_2();
        if active_tasks.is_empty() {
            active_list = active_list.child(
                v_flex()
                    .w_full()
                    .py_8()
                    .px_5()
                    .gap_2()
                    .items_center()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .child(
                        Icon::new(IconName::ArrowDown)
                            .small()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(div().text_sm().font_semibold().child("当前没有进行中的任务"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("安装和升级任务会在这里显示实时进度。"),
                    ),
            );
        } else {
            for task in &active_tasks {
                active_list = active_list.child(self.render_task_row(task, cx));
            }
        }

        let mut history_list = v_flex().w_full().gap_2();
        for task in &finished_tasks {
            history_list = history_list.child(self.render_task_row(task, cx));
        }

        let active_count = active_tasks.len();
        let finished_count = finished_tasks.len();
        let has_finished = finished_count > 0;

        v_flex()
            .w_full()
            .gap_5()
            .child(
                h_flex()
                    .w_full()
                    .px_5()
                    .py_4()
                    .gap_4()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w(px(250.0))
                            .gap_3()
                            .items_center()
                            .child(
                                h_flex()
                                    .size(px(44.0))
                                    .flex_shrink_0()
                                    .rounded_xl()
                                    .bg(cx.theme().background)
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        Icon::new(IconName::ArrowDown)
                                            .large()
                                            .text_color(cx.theme().primary),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(div().text_xl().font_bold().child("任务队列"))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child("查看安装、升级和发布操作的实时状态。"),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(Self::home_metric("进行中", active_count.to_string(), cx))
                            .child(Self::home_metric("历史", finished_count.to_string(), cx)),
                    )
                    .when(has_finished, |el| {
                        el.child(
                            Button::new("clear-finished-tasks")
                                .outline()
                                .small()
                                .icon(IconName::Delete)
                                .label("清空已完成 / 失败记录")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let eng = Arc::clone(&this.engine);
                                    this.tokio.spawn(async move {
                                        eng.clear_finished_tasks().await;
                                    });
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                v_flex()
                    .w_full()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().text_base().font_semibold().child("正在进行"))
                            .child(
                                Tag::primary()
                                    .xsmall()
                                    .rounded_full()
                                    .child(active_count.to_string()),
                            ),
                    )
                    .child(active_list),
            )
            .when(!finished_tasks.is_empty(), |el| {
                el.child(
                    v_flex()
                        .w_full()
                        .gap_3()
                        .pt_2()
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(div().text_base().font_semibold().child("最近完成"))
                                .child(
                                    Tag::secondary()
                                        .xsmall()
                                        .rounded_full()
                                        .child(finished_count.to_string()),
                                ),
                        )
                        .child(history_list),
                )
            })
    }

    fn render_task_row(&self, task: &TaskInfo, cx: &mut Context<Self>) -> impl IntoElement {
        let pct = match task.total_bytes {
            Some(total) if total > 0 => (task.downloaded_bytes as f32 / total as f32) * 100.0,
            _ if task.phase == TaskPhase::Completed => 100.0,
            _ => 0.0,
        };
        let is_indeterminate = matches!(
            task.phase,
            TaskPhase::Verifying
                | TaskPhase::Extracting
                | TaskPhase::RunningInstaller
                | TaskPhase::Finalizing
                | TaskPhase::Cancelling
        );
        let is_active = !task.phase.is_terminal();

        let progress_el = if is_indeterminate {
            Progress::new(SharedString::from(format!("prog-{}", task.id))).loading(true)
        } else {
            Progress::new(SharedString::from(format!("prog-{}", task.id))).value(pct)
        };

        let detail = match task.total_bytes {
            Some(total) if task.phase == TaskPhase::Downloading => {
                format!(
                    "{} · {} / {} ({:.0}%)",
                    task_phase_label(&task.phase),
                    format_bytes(task.downloaded_bytes),
                    format_bytes(total),
                    pct
                )
            }
            _ => task_phase_label(&task.phase).to_owned(),
        };

        let phase_tag = match task.phase {
            TaskPhase::Completed => Tag::success().xsmall().child(detail),
            TaskPhase::Failed => Tag::danger().xsmall().child(detail),
            TaskPhase::Cancelled => Tag::secondary().xsmall().child(detail),
            _ => Tag::info().xsmall().outline().child(detail),
        };

        let cancel_id = task.id.clone();
        let dismiss_id = task.id.clone();
        let task_id = task.app_id.clone();

        v_flex()
            .w_full()
            .p_3()
            .gap_2()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(if is_active {
                cx.theme().secondary
            } else {
                cx.theme().background
            })
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(220.0))
                            .gap(px(2.0))
                            .child(div().text_sm().font_semibold().child(task.title.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("应用 ID · {task_id}")),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(phase_tag)
                            .when(is_active, |el| {
                                el.child(
                                    Button::new(SharedString::from(format!("cancel-{cancel_id}")))
                                        .danger()
                                        .xsmall()
                                        .label(if task.phase == TaskPhase::Cancelling {
                                            "取消中..."
                                        } else {
                                            "取消"
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let eng = Arc::clone(&this.engine);
                                            let tid = cancel_id.clone();
                                            this.tokio.spawn(async move {
                                                eng.cancel_task(&tid).await;
                                            });
                                            cx.notify();
                                        })),
                                )
                            })
                            .when(!is_active, |el| {
                                el.child(
                                    Button::new(SharedString::from(format!("rm-task-{dismiss_id}")))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Close)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let eng = Arc::clone(&this.engine);
                                            let tid = dismiss_id.clone();
                                            this.tokio.spawn(async move {
                                                eng.remove_task(&tid).await;
                                            });
                                            cx.notify();
                                        })),
                                )
                            }),
                    ),
            )
            .when(is_active || task.phase == TaskPhase::Completed, |el| {
                el.child(progress_el)
            })
            .when_some(task.error.clone(), |el, err| {
                el.child(div().text_xs().text_color(cx.theme().danger).child(err))
            })
    }

    fn render_settings_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = self.engine.layout();
        let mode_desc = match &layout.mode {
            RunMode::Portable { root } => format!("便携模式 — 根目录：{}", root.display()),
            RunMode::Standard => format!("标准模式 — 数据目录：{}", layout.data_dir().display()),
        };
        let resolved_install_root = layout
            .default_install_root(&self.snapshot.config)
            .display()
            .to_string();

        let current_conc = self.snapshot.config.downloads.max_concurrent;
        let mut concurrency_row = h_flex().gap_2();
        for n in 1..=4 {
            let mut b = Button::new(SharedString::from(format!("conc-{n}")))
                .xsmall()
                .label(format!("{n} 线程"))
                .on_click(cx.listener(move |this, _, _, cx| this.set_download_concurrency(n, cx)));
            b = if n == current_conc {
                b.primary()
            } else {
                b.outline()
            };
            concurrency_row = concurrency_row.child(b);
        }

        let mut source_rows = v_flex().w_full().gap_2();
        if self.snapshot.sources.is_empty() {
            source_rows = source_rows.child(
                div()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("尚未配置任何分发源，请在下方添加 SMB 内网共享、HTTP 服务或本地目录。"),
            );
        } else {
            for src in &self.snapshot.sources {
                let sid = src.config.id.clone();
                let sid_rm = sid.clone();
                let sid_toggle = sid.clone();
                let is_builtin = sid == drydock_manifest::BUILTIN_REPOSITORY_ID;
                let needs_login =
                    src.config.enabled && matches!(src.health, SourceHealth::AuthRequired { .. });
                let has_conflict =
                    src.config.enabled && matches!(src.health, SourceHealth::CredentialConflict { .. });
                let health_tag = match &src.health {
                    SourceHealth::Connected => Tag::success().xsmall().child("已连接"),
                    SourceHealth::AuthRequired { .. } => Tag::warning().xsmall().child("待登录"),
                    SourceHealth::CredentialConflict { .. } => Tag::danger().xsmall().child("凭据冲突"),
                    SourceHealth::Unreachable { .. } => Tag::danger()
                        .xsmall()
                        .outline()
                        .child(source_health_label(&src.health)),
                    _ => Tag::secondary().xsmall().child(source_health_label(&src.health)),
                };

                source_rows = source_rows.child(
                    h_flex()
                        .w_full()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().background)
                        .justify_between()
                        .items_center()
                        .gap_3()
                        .flex_wrap()
                        .child(
                            v_flex()
                                .flex_1()
                                .overflow_hidden()
                                .gap(px(2.0))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .flex_wrap()
                                        .child(div().text_sm().font_semibold().child(src.config.name.clone()))
                                        .child(
                                            Tag::secondary()
                                                .xsmall()
                                                .outline()
                                                .child(source_kind_label(src.config.kind)),
                                        )
                                        .child(health_tag),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .truncate()
                                        .child(src.config.url.clone()),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_shrink_0()
                                .gap_2()
                                .items_center()
                                .flex_wrap()
                                .when(is_builtin, |row| {
                                    row.child(Tag::info().xsmall().outline().child("内置"))
                                })
                                .child(
                                    Switch::new(SharedString::from(format!("enable-src-{sid_toggle}")))
                                        .accessibility_label(format!("启用分发源 {}", src.config.name))
                                        .checked(src.config.enabled)
                                        .on_change(cx.listener(move |this, enabled, _, cx| {
                                            let engine = Arc::clone(&this.engine);
                                            let source_id = sid_toggle.clone();
                                            let enabled = *enabled;
                                            this.tokio.spawn(async move {
                                                if let Err(error) =
                                                    engine.set_source_enabled(&source_id, enabled).await
                                                {
                                                    engine
                                                        .set_notice(Some(format!(
                                                            "更新分发源状态失败：{error}"
                                                        )))
                                                        .await;
                                                }
                                            });
                                            cx.notify();
                                        })),
                                )
                                .when(needs_login, |el| {
                                    let sid_l = sid.clone();
                                    el.child(
                                        Button::new(SharedString::from(format!("set-login-{sid_l}")))
                                            .primary()
                                            .xsmall()
                                            .label("登录")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.trigger_smb_login(sid_l.clone(), false, cx);
                                            })),
                                    )
                                })
                                .when(has_conflict, |el| {
                                    let sid_c = sid.clone();
                                    el.child(
                                        Button::new(SharedString::from(format!("set-fix-{sid_c}")))
                                            .danger()
                                            .xsmall()
                                            .label("清冲突重连")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.trigger_smb_login(sid_c.clone(), true, cx);
                                            })),
                                    )
                                })
                                .when(!is_builtin, |row| {
                                    row.child(
                                        Button::new(SharedString::from(format!("rm-src-{sid_rm}")))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Delete)
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let eng = Arc::clone(&this.engine);
                                                let id = sid_rm.clone();
                                                this.tokio.spawn(async move {
                                                    let _ = eng.remove_source(&id).await;
                                                    let _ = eng.refresh_catalog().await;
                                                });
                                                cx.notify();
                                            })),
                                    )
                                }),
                        ),
                );
            }
        }

        let kind_btn = |id: &'static str, icon: IconName, label: &'static str, kind: SourceKind| {
            let mut b = Button::new(id)
                .small()
                .icon(icon)
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.new_source_kind = kind;
                    cx.notify();
                }));
            b = if self.new_source_kind == kind {
                b.primary()
            } else {
                b.outline()
            };
            b
        };

        let root_browse = self.install_root_input.clone();
        let src_url_browse = self.new_source_url.clone();
        let ui_cfg = &self.snapshot.config.ui;
        let is_dark = ui_cfg.theme == ThemePreference::Dark;

        let current_section = self.settings_section;
        let section_button = |id: &'static str, label: &'static str, section: SettingsSection| {
            let mut button =
                Button::new(id)
                    .small()
                    .label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings_section = section;
                        cx.notify();
                    }));
            button = if current_section == section {
                button.primary()
            } else {
                button.outline()
            };
            button
        };

        let sources_card = v_flex()
            .w_full()
            .p_4()
            .gap_3()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(div().text_base().font_semibold().child("仓库连接"))
            .child(source_rows)
            .child(
                v_flex()
                    .pt_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .gap_2()
                    .child(div().text_sm().font_semibold().child("添加仓库"))
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(kind_btn(
                                "kind-smb",
                                IconName::Network,
                                "SMB 共享",
                                SourceKind::Smb,
                            ))
                            .child(kind_btn(
                                "kind-http",
                                IconName::Globe,
                                "HTTP / HTTPS",
                                SourceKind::Http,
                            ))
                            .child(kind_btn(
                                "kind-local",
                                IconName::Folder,
                                "本地目录",
                                SourceKind::Local,
                            )),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                div()
                                    .w(px(190.0))
                                    .min_w(px(160.0))
                                    .child(Input::new(&self.new_source_name)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(220.0))
                                    .child(Input::new(&self.new_source_url)),
                            )
                            .when(self.new_source_kind == SourceKind::Local, |el| {
                                el.child(
                                    Button::new("browse-local-src")
                                        .outline()
                                        .small()
                                        .icon(IconName::FolderOpen)
                                        .label("选择目录")
                                        .on_click(cx.listener(move |_, _, window, cx| {
                                            Self::browse_folder_into(
                                                src_url_browse.clone(),
                                                "选择本地分发源目录",
                                                None,
                                                true,
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                            })
                            .child(
                                Button::new("add-source")
                                    .primary()
                                    .small()
                                    .icon(IconName::Plus)
                                    .label("添加并刷新")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_new_source(window, cx);
                                    })),
                            ),
                    ),
            );

        let install_card = v_flex()
            .w_full()
            .p_4()
            .gap_3()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(div().text_base().font_semibold().child("默认安装目录"))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{mode_desc} · 当前路径 {}", resolved_install_root)),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(240.0))
                            .child(Input::new(&self.install_root_input)),
                    )
                    .child(
                        Button::new("browse-install-root")
                            .outline()
                            .small()
                            .icon(IconName::FolderOpen)
                            .label("选择目录")
                            .on_click(cx.listener(move |_, _, window, cx| {
                                Self::browse_folder_into(
                                    root_browse.clone(),
                                    "选择默认安装根目录",
                                    None,
                                    false,
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("save-install-root")
                            .primary()
                            .small()
                            .label("保存")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save_paths_settings(cx);
                            })),
                    ),
            )
            .child(
                h_flex()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .justify_between()
                    .items_center()
                    .flex_wrap()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(div().text_sm().font_semibold().child("下载并发"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("设置同时下载的任务数量"),
                            ),
                    )
                    .child(concurrency_row),
            );

        let app_settings_card = v_flex()
            .w_full()
            .p_4()
            .gap_3()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(div().text_base().font_semibold().child("快速启动与应用行为"))
            .child(
                h_flex()
                    .p_3()
                    .rounded_lg()
                    .bg(cx.theme().background)
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(div().text_sm().font_semibold().child("关闭时最小化到系统托盘"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("通过托盘图标或全局快捷键重新打开"),
                            ),
                    )
                    .child(
                        Switch::new("cfg-close-tray")
                            .accessibility_label("关闭时最小化到系统托盘")
                            .checked(ui_cfg.close_to_tray)
                            .on_change(cx.listener(|this, checked, _, cx| {
                                let mut ui = this.snapshot.config.ui.clone();
                                ui.close_to_tray = *checked;
                                let eng = Arc::clone(&this.engine);
                                this.tokio.spawn(async move {
                                    let _ = eng.update_ui_config(ui).await;
                                });
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .p_3()
                    .rounded_lg()
                    .bg(cx.theme().background)
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(div().text_sm().font_semibold().child("索引开始菜单应用"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("扫描后可在 Drydock 快速启动器中搜索"),
                            ),
                    )
                    .child(
                        Switch::new("cfg-index-sm")
                            .accessibility_label("自动索引开始菜单应用")
                            .checked(ui_cfg.index_start_menu)
                            .on_change(cx.listener(|this, checked, _, cx| {
                                let mut ui = this.snapshot.config.ui.clone();
                                ui.index_start_menu = *checked;
                                let eng = Arc::clone(&this.engine);
                                this.tokio.spawn(async move {
                                    let _ = eng.update_ui_config(ui).await;
                                });
                                cx.notify();
                            })),
                    ),
            )
            .child(
                v_flex()
                    .p_3()
                    .gap_2()
                    .rounded_lg()
                    .bg(cx.theme().background)
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(div().text_sm().font_semibold().child("快速启动快捷键"))
                            .when(!ui_cfg.quick_launch_hotkey.is_empty(), |el| {
                                el.child(Kbd::label(ui_cfg.quick_launch_hotkey.clone()))
                            }),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .flex_wrap()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(220.0))
                                    .child(Input::new(&self.hotkey_input)),
                            )
                            .child(
                                Button::new("save-hotkey")
                                    .primary()
                                    .small()
                                    .label("保存快捷键")
                                    .on_click(cx.listener(|this, _, _, cx| this.save_hotkey(cx))),
                            )
                            .child(
                                Button::new("hk-alt-space")
                                    .outline()
                                    .xsmall()
                                    .label("Alt+Space")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.set_hotkey_preset("Alt+Space", window, cx);
                                    })),
                            )
                            .child(
                                Button::new("hk-alt-q")
                                    .outline()
                                    .xsmall()
                                    .label("Alt+Q")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.set_hotkey_preset("Alt+Q", window, cx);
                                    })),
                            )
                            .child(
                                Button::new("hk-ctrl-shift-space")
                                    .outline()
                                    .xsmall()
                                    .label("Ctrl+Shift+Space")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.set_hotkey_preset("Ctrl+Shift+Space", window, cx);
                                    })),
                            ),
                    ),
            );

        let appearance_card = v_flex()
            .w_full()
            .p_4()
            .gap_3()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(div().text_base().font_semibold().child("外观"))
            .child(
                h_flex()
                    .p_3()
                    .rounded_lg()
                    .bg(cx.theme().background)
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(div().text_sm().font_semibold().child("深色主题"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("切换明亮或深色界面"),
                            ),
                    )
                    .child(
                        Switch::new("cfg-dark-theme")
                            .accessibility_label("深色主题模式")
                            .checked(is_dark)
                            .on_change(cx.listener(|this, _, window, cx| {
                                this.toggle_theme(window, cx);
                            })),
                    ),
            );

        let section_content = match current_section {
            SettingsSection::Repositories => sources_card.into_any_element(),
            SettingsSection::Install => install_card.into_any_element(),
            SettingsSection::QuickLaunch => app_settings_card.into_any_element(),
            SettingsSection::Appearance => appearance_card.into_any_element(),
        };

        v_flex()
            .w_full()
            .gap_4()
            .child(
                v_flex()
                    .gap(px(2.0))
                    .child(div().text_xl().font_bold().child("设置与分发源"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("配置多源分发仓库、全局快速启动快捷键、系统托盘行为与默认安装目录。"),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .flex_wrap()
                    .p_2()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(section_button(
                        "settings-repositories",
                        "仓库",
                        SettingsSection::Repositories,
                    ))
                    .child(section_button(
                        "settings-install",
                        "安装与下载",
                        SettingsSection::Install,
                    ))
                    .child(section_button(
                        "settings-quick",
                        "快捷启动",
                        SettingsSection::QuickLaunch,
                    ))
                    .child(section_button(
                        "settings-appearance",
                        "外观",
                        SettingsSection::Appearance,
                    )),
            )
            .child(section_content)
    }
}

pub fn apply_theme_preference(pref: ThemePreference, window: &mut Window, cx: &mut gpui_kit::App) {
    let mode = match pref {
        ThemePreference::Dark => ThemeMode::Dark,
        ThemePreference::Light => ThemeMode::Light,
    };
    Theme::change(mode, Some(window), cx);
}

fn chrono_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

impl Render for DrydockApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body =
            if let Some(dialog) = self.install_dialog.as_ref() {
                let name = dialog.app_name.clone();
                let operation = if dialog.is_upgrade {
                    "升级应用"
                } else {
                    "安装应用"
                };
                v_flex()
                    .w_full()
                    .gap_4()
                    .child(
                        h_flex()
                            .w_full()
                            .gap_3()
                            .items_center()
                            .justify_between()
                            .child(
                                h_flex()
                                    .gap_3()
                                    .items_center()
                                    .child(
                                        div().p_2().rounded_lg().bg(cx.theme().secondary).child(
                                            Icon::new(IconName::ArrowDown).text_color(cx.theme().primary),
                                        ),
                                    )
                                    .child(
                                        v_flex()
                                            .gap(px(2.0))
                                            .child(div().text_xl().font_bold().child(operation))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(name),
                                            ),
                                    ),
                            )
                            .child(
                                Button::new("close-install-workspace")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Close)
                                    .label("返回")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.install_dialog = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(self.render_install_panel(dialog, cx))
                    .into_any_element()
            } else if let Some(dialog) = self.relocate_dialog.as_ref() {
                let name = dialog.app_name.clone();
                v_flex()
                    .w_full()
                    .gap_4()
                    .child(
                        h_flex()
                            .w_full()
                            .gap_3()
                            .items_center()
                            .justify_between()
                            .child(
                                h_flex()
                                    .gap_3()
                                    .items_center()
                                    .child(
                                        div().p_2().rounded_lg().bg(cx.theme().secondary).child(
                                            Icon::new(IconName::Replace).text_color(cx.theme().primary),
                                        ),
                                    )
                                    .child(
                                        v_flex()
                                            .gap(px(2.0))
                                            .child(div().text_xl().font_bold().child("迁移应用目录"))
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(name),
                                            ),
                                    ),
                            )
                            .child(
                                Button::new("close-relocate-workspace")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Close)
                                    .label("返回")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.relocate_dialog = None;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(self.render_relocate_panel(dialog, cx))
                    .into_any_element()
            } else {
                match self.active_tab {
                    NavTab::Installed => self.render_installed_home_view(cx).into_any_element(),
                    NavTab::Store => self.render_store_view(cx).into_any_element(),
                    NavTab::UnityProjects => self.unity_projects_view.clone().into_any_element(),
                    NavTab::LocalApps => self.render_local_apps_view(cx).into_any_element(),
                    NavTab::Tasks => self.render_tasks_view(cx).into_any_element(),
                    NavTab::Settings => self.render_settings_view(cx).into_any_element(),
                    NavTab::Packager => match &self.packager_view {
                        Some(view) => view.clone().into_any_element(),
                        None => div().child("未启用 --pack 模式").into_any_element(),
                    },
                }
            };

        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(self.render_titlebar(cx))
            .child(
                h_flex()
                    .flex_1()
                    .w_full()
                    .overflow_hidden()
                    .child(self.render_sidebar(cx))
                    .child(
                        v_flex()
                            .id("main-scroll")
                            .flex_1()
                            .h_full()
                            .px_6()
                            .py_5()
                            .overflow_y_scrollbar()
                            .child(
                                v_flex()
                                    .w_full()
                                    .max_w(px(1180.0))
                                    .mx_auto()
                                    .gap_4()
                                    .pb_6()
                                    .child(self.render_banners(cx))
                                    .child(body),
                            ),
                    ),
            )
    }
}
