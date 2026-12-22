use std::collections::{BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use drydock_core::{
    CatalogAppEntry, Engine, EngineSnapshot, InstallRequest, RunMode, TaskInfo, TaskPhase,
    matches_pinyin_query,
};
use drydock_manifest::{
    AppKind, AppManifest, CustomLocalApp, SourceConfig, SourceKind, ThemePreference, sanitize_user_path,
};
use drydock_transport::SourceHealth;
use drydock_win::{DesktopEvent, DesktopService, SingleInstanceGuard, pick_file_async, pick_folder_async};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::component::{StyledExt, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AppContext, Context, Entity, Image, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, img, px, rgb,
};
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::mpsc::UnboundedSender;

use crate::format::{
    format_bytes, kind_badge, load_brand_icon, open_folder_in_file_manager, source_health_label,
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

struct PendingInstallDialog {
    app_id: String,
    app_name: String,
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
            cx.new(|cx| UnityProjectsView::new(eng_u, tk_u, install_req_tx, window, cx))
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

        Self {
            engine,
            tokio,
            single_instance,
            desktop,
            desktop_tx,
            brand_icon: load_brand_icon(),
            packager_enabled,
            packager_view,
            unity_projects_view,
            snapshot,
            active_tab: NavTab::Installed,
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

    fn open_install_dialog(&mut self, entry: &CatalogAppEntry, window: &mut Window, cx: &mut Context<Self>) {
        let summary = &entry.summary;
        let default_dir = self
            .snapshot
            .manifests
            .get(&summary.id)
            .and_then(|m| match m {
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
                AppManifest::Installer(_) => {
                    Some(self.engine.layout().default_install_root(&self.snapshot.config))
                }
            })
            .map(|p| p.display().to_string())
            .unwrap_or_default();

        let mut selected_modules = BTreeSet::new();
        if let Some(AppManifest::UnityEditor(u)) = self.snapshot.manifests.get(&summary.id) {
            for m in &u.modules {
                if m.default_selected {
                    selected_modules.insert(m.id.clone());
                }
            }
        }

        let target_dir_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入或浏览该应用的自定义安装目录")
                .default_value(default_dir.clone())
        });

        self.relocate_dialog = None;
        self.install_dialog = Some(PendingInstallDialog {
            app_id: summary.id.clone(),
            app_name: summary.name.clone(),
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
        let dir_text = sanitize_user_path(&dlg.target_dir_input.read(cx).value());
        let custom_dir = if dir_text.is_empty() {
            None
        } else {
            Some(PathBuf::from(dir_text))
        };
        let modules: Vec<String> = dlg.selected_modules.into_iter().collect();
        let app_id = dlg.app_id;

        self.active_tab = NavTab::Tasks;
        self.status_toast = Some(format!("已加入安装队列: {}", dlg.app_name));
        cx.notify();

        let eng = Arc::clone(&self.engine);
        self.tokio.spawn(async move {
            let req = InstallRequest {
                app_id,
                custom_target_dir: custom_dir,
                unity_modules: modules,
            };
            if let Err(e) = eng.install_app(req).await {
                eng.set_notice(Some(format!("安装失败: {e}"))).await;
            }
        });
    }

    fn confirm_relocate(&mut self, cx: &mut Context<Self>) {
        let Some(dlg) = self.relocate_dialog.take() else {
            return;
        };
        let dir_text = sanitize_user_path(&dlg.target_dir_input.read(cx).value());
        if dir_text.is_empty() || dir_text == dlg.current_dir {
            self.status_toast = Some("目标目录未变化，已取消迁移。".into());
            cx.notify();
            return;
        }
        let app_id = dlg.app_id;
        let app_name = dlg.app_name;
        self.status_toast = Some(format!("正在安全迁移 {app_name}（先复制校验再切换）..."));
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

    fn add_new_source(&mut self, cx: &mut Context<Self>) {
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
    fn browse_folder_into(
        target: Entity<InputState>,
        title: &'static str,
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
            let Ok(Some(dir)) = rx.await else {
                return;
            };
            let _ = this.update_in(cx, |_, window, cx| {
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
            &["exe", "lnk", "bat", "cmd"],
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

    fn render_banners(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut container = v_flex().w_full().gap_2();

        if let Some(upd) = &self.snapshot.update_available {
            let text = format!(
                "发现 Drydock 新版本 v{}（当前 v{}）{}",
                upd.target_version,
                upd.current_version,
                if upd.mandatory { " [必须更新]" } else { "" }
            );
            container = container.child(
                h_flex()
                    .w_full()
                    .px_4()
                    .py_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(0x38bdf8))
                    .bg(cx.theme().secondary)
                    .justify_between()
                    .items_center()
                    .child(div().text_sm().font_semibold().child(text))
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
                            .rounded_lg()
                            .border_1()
                            .border_color(rgb(0xf59e0b))
                            .bg(cx.theme().secondary)
                            .justify_between()
                            .items_center()
                            .child(div().text_sm().child(label))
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
                    let label = format!(
                        "检测到 Windows SMB 会话冲突 (1219): {}，需断开旧连接后重新登录",
                        share
                    );
                    container = container.child(
                        h_flex()
                            .w_full()
                            .px_4()
                            .py_2()
                            .rounded_lg()
                            .border_1()
                            .border_color(cx.theme().danger)
                            .bg(cx.theme().secondary)
                            .justify_between()
                            .items_center()
                            .child(div().text_sm().child(label))
                            .child(
                                Button::new(SharedString::from(format!("smb-conflict-{sid}")))
                                    .danger()
                                    .small()
                                    .label("清除冲突并重新登录")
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
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(notice.clone()),
                    )
                    .child(
                        Button::new("dismiss-notice")
                            .ghost()
                            .xsmall()
                            .label("关闭")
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

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active_tasks = self
            .snapshot
            .tasks
            .iter()
            .filter(|t| !t.phase.is_terminal())
            .count();
        let connected_sources = self
            .snapshot
            .sources
            .iter()
            .filter(|s| matches!(s.health, SourceHealth::Connected))
            .count();
        let installed_count = self.snapshot.state.installed.len();
        let unity_proj_count = self.snapshot.config.unity_projects.len();

        let installed_label = if installed_count > 0 {
            format!("我的应用 ({installed_count})")
        } else {
            "我的应用".to_owned()
        };
        let unity_label = if unity_proj_count > 0 {
            format!("Unity 项目 ({unity_proj_count})")
        } else {
            "Unity 项目".to_owned()
        };
        let tasks_label = if active_tasks > 0 {
            format!("下载与任务 ({active_tasks})")
        } else {
            "下载与任务".to_owned()
        };

        let nav_btn = |id: &'static str, label: String, tab: NavTab| {
            let selected = self.active_tab == tab;
            let mut btn =
                Button::new(id)
                    .w_full()
                    .label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_tab = tab;
                        cx.notify();
                    }));
            if selected {
                btn = btn.primary();
            } else {
                btn = btn.ghost();
            }
            btn
        };

        let hotkey_label = self.snapshot.config.ui.quick_launch_hotkey.clone();
        let is_dark = self.snapshot.config.ui.theme == ThemePreference::Dark;
        let quick_tx = self.desktop_tx.clone();

        v_flex()
            .w(px(236.0))
            .h_full()
            .p_4()
            .gap_3()
            .border_r_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .justify_between()
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .pb_2()
                            .child(img(Arc::clone(&self.brand_icon)).size(px(36.0)).rounded_lg())
                            .child(
                                v_flex()
                                    .gap(px(2.0))
                                    .child(div().text_base().font_bold().child("Drydock"))
                                    .child(div().text_xs().text_color(cx.theme().muted_foreground).child(
                                        format!(
                                            "v{} · {} 源在线",
                                            env!("CARGO_PKG_VERSION"),
                                            connected_sources
                                        ),
                                    )),
                            ),
                    )
                    .child(
                        Button::new("open-quick-launcher")
                            .outline()
                            .small()
                            .w_full()
                            .label(if hotkey_label.is_empty() {
                                "快速启动器".to_owned()
                            } else {
                                format!("快速启动 ({hotkey_label})")
                            })
                            .on_click(cx.listener(move |_, _, _, _| {
                                let _ = quick_tx.send(DesktopEvent::ToggleQuickLauncher);
                            })),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .pt_1()
                            .child(nav_btn("nav-installed", installed_label, NavTab::Installed))
                            .child(nav_btn("nav-store", "应用库 / 添加".into(), NavTab::Store))
                            .child(nav_btn("nav-unity-proj", unity_label, NavTab::UnityProjects))
                            .child(nav_btn("nav-local", "本机与扫描应用".into(), NavTab::LocalApps))
                            .child(nav_btn("nav-tasks", tasks_label, NavTab::Tasks))
                            .child(nav_btn("nav-settings", "设置与分发源".into(), NavTab::Settings))
                            .when(self.packager_enabled, |el| {
                                el.child(nav_btn(
                                    "nav-pack",
                                    "打包与发布 (--pack)".into(),
                                    NavTab::Packager,
                                ))
                            }),
                    ),
            )
            .child(
                v_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                Button::new("refresh-catalog")
                                    .outline()
                                    .small()
                                    .flex_1()
                                    .label("刷新目录")
                                    .on_click(cx.listener(|this, _, _, cx| this.trigger_refresh(cx))),
                            )
                            .child(
                                Button::new("toggle-theme")
                                    .ghost()
                                    .small()
                                    .label(if is_dark { "浅色" } else { "深色" })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.toggle_theme(window, cx);
                                    })),
                            ),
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

        let installed_entries: Vec<CatalogAppEntry> = all_entries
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

        let mut list = v_flex().w_full().gap_3();
        if installed_entries.is_empty() {
            list = list.child(
                v_flex()
                    .w_full()
                    .p_8()
                    .gap_3()
                    .items_center()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(div().text_base().font_semibold().child(if query.is_empty() {
                        "还没有通过 Drydock 安装应用"
                    } else {
                        "没有匹配的已安装应用"
                    }))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("点击下方按钮前往应用库，从内网 SMB / HTTP / 本地分发源安装应用。"),
                    )
                    .child(
                        Button::new("empty-go-store")
                            .primary()
                            .label("+ 添加应用")
                            .on_click(cx.listener(|this, _, _, cx| this.open_add_apps_store(cx))),
                    ),
            );
        } else {
            for entry in &installed_entries {
                list = list.child(self.render_app_card(entry, cx));
            }
        }

        v_flex()
            .w_full()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(div().text_lg().font_bold().child("我的应用"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!(
                                        "默认仅展示已安装应用（共 {} 项），点 ··· 展开更多操作",
                                        installed_entries.len()
                                    )),
                            ),
                    )
                    .child(
                        Button::new("home-add-app")
                            .primary()
                            .small()
                            .label("+ 添加应用")
                            .on_click(cx.listener(|this, _, _, cx| this.open_add_apps_store(cx))),
                    ),
            )
            .child(Input::new(&self.search_input))
            .child(list)
    }

    fn render_store_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let all_entries = self.collect_catalog_entries();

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

        let mut source_bar = h_flex().gap_1().items_center().flex_wrap().child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .mr_1()
                .child("来源:"),
        );
        {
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
            source_bar = source_bar.child(all_btn);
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
                source_bar = source_bar.child(b);
            }
        }

        let mut cat_bar = h_flex().gap_1().items_center().flex_wrap().child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .mr_1()
                .child("分类:"),
        );
        {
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
            cat_bar = cat_bar.child(all_btn);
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
                cat_bar = cat_bar.child(b);
            }
        }

        let mut list = v_flex().w_full().gap_3();
        if filtered.is_empty() {
            list = list.child(
                v_flex()
                    .w_full()
                    .p_8()
                    .gap_2()
                    .items_center()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(div().text_base().font_semibold().child("当前筛选下暂无应用"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("可以切换上方状态/来源/分类筛选，或在「设置与分发源」中添加新的分发源。"),
                    ),
            );
        } else {
            for entry in &filtered {
                list = list.child(self.render_app_card(entry, cx));
            }
        }

        v_flex()
            .w_full()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .child(div().text_lg().font_bold().child("应用库 · 添加未安装应用"))
                    .child(
                        Button::new("back-to-installed")
                            .ghost()
                            .small()
                            .label("返回我的应用")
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
                    .items_center()
                    .child(div().flex_1().child(Input::new(&self.search_input)))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("共 {} 项", filtered.len())),
                    ),
            )
            .child(
                v_flex()
                    .w_full()
                    .p_3()
                    .gap_2()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(status_bar)
                    .child(source_bar)
                    .child(cat_bar),
            )
            .child(list)
    }

    fn render_app_card(&self, entry: &CatalogAppEntry, cx: &mut Context<Self>) -> impl IntoElement {
        let app = &entry.summary;
        let installed = self.snapshot.state.installed.get(&app.id);
        let manifest_format = self.snapshot.manifests.get(&app.id).and_then(|m| match m {
            AppManifest::Portable(p) => p.latest_release().map(|r| r.artifact.format),
            _ => None,
        });

        let has_update = installed.is_some_and(|i| i.version != app.latest_version);
        let badge = kind_badge(app.kind, manifest_format);

        let (status_text, status_color, left_accent) = match (installed.is_some(), has_update) {
            (true, true) => ("可更新", rgb(0xf59e0b), rgb(0xf59e0b)),
            (true, false) => ("已安装", rgb(0x10b981), rgb(0x10b981)),
            (false, _) => ("未安装", rgb(0x64748b), rgb(0x334155)),
        };

        let install_dir = installed.map(|i| self.engine.layout().resolve_stored_path(&i.install_dir));
        let install_path_text = installed
            .zip(install_dir.as_ref())
            .map(|(i, dir)| format!("本地 v{} · {}", i.version, dir.display()));

        let menu_expanded = self.expanded_app_menu.as_deref() == Some(app.id.as_str());
        let pin_key = format!("drydock:{}", app.id);
        let is_pinned = self
            .snapshot
            .config
            .pinned_quick_keys
            .iter()
            .any(|k| k == &pin_key);

        let mut primary_actions = h_flex().gap_2().items_center();
        if install_dir.is_some() {
            let launch_id = app.id.clone();
            primary_actions = primary_actions.child(
                Button::new(SharedString::from(format!("launch-{}", app.id)))
                    .primary()
                    .small()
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
                        .label(format!("升级至 {}", app.latest_version))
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
                    .label(if menu_expanded { "收起" } else { "···" })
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
            let pin_k = pin_key.clone();
            h_flex()
                .w_full()
                .px_4()
                .py_2()
                .gap_2()
                .justify_end()
                .items_center()
                .border_t_1()
                .border_color(cx.theme().border)
                .bg(cx.theme().background)
                .child(
                    Button::new(SharedString::from(format!("pin-app-{}", app.id)))
                        .outline()
                        .xsmall()
                        .label(if is_pinned {
                            "取消快速启动置顶"
                        } else {
                            "置顶到快速启动"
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
                        .label("打开目录")
                        .on_click(cx.listener(move |_, _, _, _| {
                            open_folder_in_file_manager(&dir);
                        })),
                )
                .child(
                    Button::new(SharedString::from(format!("reloc-{}", app.id)))
                        .outline()
                        .xsmall()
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
                .child(
                    Button::new(SharedString::from(format!("uninstall-{}", app.id)))
                        .danger()
                        .xsmall()
                        .label("卸载")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.trigger_uninstall(uninstall_id.clone(), cx);
                        })),
                )
        });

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
                    .child(div().w(px(4.0)).h_full().bg(left_accent))
                    .child(
                        h_flex()
                            .flex_1()
                            .p_4()
                            .justify_between()
                            .items_center()
                            .gap_4()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .gap_1()
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .flex_wrap()
                                            .child(div().text_base().font_semibold().child(app.name.clone()))
                                            .child(
                                                div()
                                                    .px_2()
                                                    .py(px(2.0))
                                                    .rounded_full()
                                                    .bg(status_color)
                                                    .text_xs()
                                                    .font_semibold()
                                                    .text_color(rgb(0xffffff))
                                                    .child(status_text),
                                            )
                                            .child(
                                                div()
                                                    .px_2()
                                                    .py(px(2.0))
                                                    .rounded_md()
                                                    .border_1()
                                                    .border_color(rgb(0x38bdf8))
                                                    .text_xs()
                                                    .child(format!("源: {}", entry.source_name)),
                                            )
                                            .child(
                                                div()
                                                    .px_2()
                                                    .py(px(2.0))
                                                    .rounded_md()
                                                    .bg(cx.theme().background)
                                                    .text_xs()
                                                    .child(badge),
                                            )
                                            .when(!app.category.is_empty(), |el| {
                                                el.child(
                                                    div()
                                                        .px_2()
                                                        .py(px(2.0))
                                                        .rounded_md()
                                                        .bg(cx.theme().background)
                                                        .text_xs()
                                                        .text_color(cx.theme().muted_foreground)
                                                        .child(app.category.clone()),
                                                )
                                            })
                                            .when(is_pinned, |el| {
                                                el.child(
                                                    div().text_xs().text_color(rgb(0xf59e0b)).child("★ 置顶"),
                                                )
                                            })
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(format!("v{}", app.latest_version)),
                                            ),
                                    )
                                    .child(div().text_sm().text_color(cx.theme().muted_foreground).child(
                                        if app.summary.is_empty() {
                                            app.id.clone()
                                        } else {
                                            app.summary.clone()
                                        },
                                    ))
                                    .when_some(install_path_text, |el, txt| {
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(txt),
                                        )
                                    }),
                            )
                            .child(primary_actions),
                    ),
            )
            .when_some(overflow_bar, |el, bar| el.child(bar))
    }

    fn render_install_panel(&self, dlg: &PendingInstallDialog, cx: &mut Context<Self>) -> impl IntoElement {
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

        v_flex()
            .w_full()
            .p_4()
            .gap_3()
            .rounded_xl()
            .border_1()
            .border_color(rgb(0x38bdf8))
            .bg(cx.theme().secondary)
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_base()
                            .font_bold()
                            .child(format!("安装配置：{}", dlg.app_name)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("预计下载总量：{}", format_bytes(total_bytes))),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(div().text_sm().child("目标安装目录（可为本应用单独指定路径）："))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&dlg.target_dir_input)))
                            .child(
                                Button::new("browse-install-dir")
                                    .outline()
                                    .small()
                                    .label("浏览...")
                                    .on_click(cx.listener(move |_, _, window, cx| {
                                        Self::browse_folder_into(
                                            dir_input_browse.clone(),
                                            "选择应用安装目录",
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new("reset-install-dir")
                                    .ghost()
                                    .small()
                                    .label("恢复默认")
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if let Some(active) = &this.install_dialog {
                                            active.target_dir_input.update(cx, |input, cx| {
                                                input.set_value(default_dir_reset.clone(), window, cx);
                                            });
                                        }
                                    })),
                            ),
                    ),
            )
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
                            .label("开始安装")
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_install(cx))),
                    ),
            )
    }

    fn render_relocate_panel(&self, dlg: &PendingRelocateDialog, cx: &mut Context<Self>) -> impl IntoElement {
        let dir_input_browse = dlg.target_dir_input.clone();
        v_flex()
            .w_full()
            .p_4()
            .gap_3()
            .rounded_xl()
            .border_1()
            .border_color(rgb(0x10b981))
            .bg(cx.theme().secondary)
            .child(
                div()
                    .text_base()
                    .font_bold()
                    .child(format!("迁移应用目录：{}", dlg.app_name)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!(
                        "当前目录：{}（Copy-First 策略：先完整复制到新目录并更新状态，确认无误后再清理旧目录）",
                        dlg.current_dir
                    )),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&dlg.target_dir_input)))
                    .child(
                        Button::new("browse-reloc-dir")
                            .outline()
                            .small()
                            .label("浏览...")
                            .on_click(cx.listener(move |_, _, window, cx| {
                                Self::browse_folder_into(
                                    dir_input_browse.clone(),
                                    "选择新的安装目录",
                                    window,
                                    cx,
                                );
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
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("尚未手动添加本机绿色应用。添加后可直接在 Alt+Space 中用拼音秒搜启动。"),
            );
        } else {
            for app in &self.snapshot.config.custom_apps {
                let launch_id = app.id.clone();
                let remove_id = app.id.clone();
                let pin_key = format!("custom:{}", app.id);
                let is_pinned = pinned_set.contains(pin_key.as_str());
                let open_dir = PathBuf::from(&app.exe_path)
                    .parent()
                    .map(std::path::Path::to_path_buf);
                custom_list = custom_list.child(
                    h_flex()
                        .w_full()
                        .p_3()
                        .rounded_xl()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().secondary)
                        .justify_between()
                        .items_center()
                        .child(
                            v_flex()
                                .gap(px(2.0))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(div().text_sm().font_semibold().child(app.name.clone()))
                                        .child(
                                            div()
                                                .px_2()
                                                .py(px(1.0))
                                                .rounded_md()
                                                .bg(cx.theme().background)
                                                .text_xs()
                                                .child(app.category.clone()),
                                        )
                                        .when(is_pinned, |el| {
                                            el.child(
                                                div().text_xs().text_color(rgb(0xf59e0b)).child("★ 置顶"),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(app.exe_path.clone()),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .child(
                                    Button::new(SharedString::from(format!("run-custom-{}", app.id)))
                                        .primary()
                                        .xsmall()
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
                                            .label("目录")
                                            .on_click(cx.listener(move |_, _, _, _| {
                                                open_folder_in_file_manager(&dir);
                                            })),
                                    )
                                })
                                .child(
                                    Button::new(SharedString::from(format!("rm-custom-{}", app.id)))
                                        .ghost()
                                        .xsmall()
                                        .label("移除")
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
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(if total_sm == 0 {
                        "当前没有扫描到 Windows 开始菜单应用（可在上方点击「重新扫描开始菜单」）。"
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
                            v_flex()
                                .flex_1()
                                .gap(px(2.0))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(div().text_sm().font_semibold().child(sm.name.clone()))
                                        .child(
                                            div()
                                                .px_2()
                                                .py(px(1.0))
                                                .rounded_md()
                                                .bg(cx.theme().secondary)
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(sm.folder_category.clone()),
                                        )
                                        .when(is_pinned, |el| {
                                            el.child(
                                                div().text_xs().text_color(rgb(0xf59e0b)).child("★ 置顶"),
                                            )
                                        })
                                        .when(is_hidden, |el| {
                                            el.child(
                                                div().text_xs().text_color(cx.theme().danger).child("已屏蔽"),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(sm.shortcut_path.display().to_string()),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .child(
                                    Button::new(SharedString::from(format!("sm-run-{}", sm.id)))
                                        .primary()
                                        .xsmall()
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
                                            .label("目录")
                                            .on_click(cx.listener(move |_, _, _, _| {
                                                open_folder_in_file_manager(&dir);
                                            })),
                                    )
                                })
                                .child(
                                    Button::new(SharedString::from(format!("sm-hide-{}", sm.id)))
                                        .ghost()
                                        .xsmall()
                                        .label(if is_hidden { "恢复显示" } else { "屏蔽" })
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
                        "当前仅展示前 60 / {} 项，请输入关键词或拼音精准筛选。",
                        filtered_sm.len()
                    ),
                ));
            }
        }

        v_flex()
            .w_full()
            .gap_4()
            .child(div().text_lg().font_bold().child("本机快捷应用与开始菜单扫描管理"))
            // Add custom local exe
            .child(
                v_flex()
                    .w_full()
                    .p_4()
                    .gap_3()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(div().text_sm().font_semibold().child("手动添加本机已有软件 / 绿色工具"))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.custom_exe_input)))
                            .child(
                                Button::new("browse-custom-exe")
                                    .outline()
                                    .small()
                                    .label("浏览文件...")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.browse_custom_exe(window, cx);
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().w(px(220.0)).child(Input::new(&self.custom_name_input)))
                            .child(div().w(px(140.0)).child(Input::new(&self.custom_category_input)))
                            .child(div().flex_1().child(Input::new(&self.custom_args_input)))
                            .child(
                                Button::new("add-custom-app")
                                    .primary()
                                    .small()
                                    .label("加入快速启动")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_custom_local_app(window, cx);
                                    })),
                            ),
                    ),
            )
            .child(custom_list)
            // Scanned Start Menu management section
            .child(
                v_flex()
                    .w_full()
                    .p_4()
                    .gap_3()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .flex_wrap()
                            .gap_2()
                            .child(
                                v_flex()
                                    .gap(px(2.0))
                                    .child(div().text_sm().font_semibold().child("已扫描的 Windows 开始菜单应用"))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!(
                                                "共发现 {total_sm} 项 · 已屏蔽 {hidden_count} 项（屏蔽后不会出现在 Alt+Space 中）"
                                            )),
                                    ),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        Button::new("sm-toggle-hidden")
                                            .outline()
                                            .small()
                                            .label(if self.sm_show_hidden {
                                                "隐藏已屏蔽项".to_owned()
                                            } else {
                                                format!("查看已屏蔽 ({hidden_count})")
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
                                            .label("重新扫描开始菜单")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                let eng = Arc::clone(&this.engine);
                                                this.tokio.spawn(async move {
                                                    eng.refresh_start_menu_index().await;
                                                });
                                                this.status_toast = Some("已重新扫描 Windows 开始菜单应用".into());
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    )
                    .child(Input::new(&self.sm_search_input))
                    .child(sm_rows),
            )
    }

    fn render_tasks_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let has_finished = self.snapshot.tasks.iter().any(|t| t.phase.is_terminal());

        let mut list = v_flex().w_full().gap_3();
        if self.snapshot.tasks.is_empty() {
            list = list.child(
                div()
                    .p_6()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("当前没有下载或安装任务。"),
            );
        } else {
            for task in self.snapshot.tasks.iter().rev() {
                list = list.child(self.render_task_row(task, cx));
            }
        }

        v_flex()
            .w_full()
            .gap_3()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_lg().font_bold().child("下载与安装队列"))
                    .when(has_finished, |el| {
                        el.child(
                            Button::new("clear-finished-tasks")
                                .outline()
                                .small()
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
            .child(list)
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

        let status_dot = match task.phase {
            TaskPhase::Completed => rgb(0x10b981),
            TaskPhase::Failed => rgb(0xef4444),
            TaskPhase::Cancelled => rgb(0x64748b),
            _ => rgb(0x38bdf8),
        };

        let cancel_id = task.id.clone();
        let dismiss_id = task.id.clone();

        v_flex()
            .w_full()
            .p_4()
            .gap_2()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(div().size(px(8.0)).rounded_full().bg(status_dot))
                            .child(div().text_sm().font_semibold().child(task.title.clone())),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(detail),
                            )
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
                                        .label("移除")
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
                .small()
                .label(format!("{n}"))
                .on_click(cx.listener(move |this, _, _, cx| this.set_download_concurrency(n, cx)));
            b = if n == current_conc {
                b.primary()
            } else {
                b.outline()
            };
            concurrency_row = concurrency_row.child(b);
        }

        let mut source_rows = v_flex().w_full().gap_2();
        for src in &self.snapshot.sources {
            let sid = src.config.id.clone();
            let sid_rm = sid.clone();
            let needs_login = matches!(src.health, SourceHealth::AuthRequired { .. });
            let has_conflict = matches!(src.health, SourceHealth::CredentialConflict { .. });
            let dot_color = match src.health {
                SourceHealth::Connected => rgb(0x10b981),
                SourceHealth::AuthRequired { .. } | SourceHealth::CredentialConflict { .. } => rgb(0xf59e0b),
                SourceHealth::Unreachable { .. } => rgb(0xef4444),
                _ => rgb(0x64748b),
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
                    .child(
                        v_flex()
                            .gap_1()
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(div().size(px(8.0)).rounded_full().bg(dot_color))
                                    .child(div().text_sm().font_semibold().child(src.config.name.clone()))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(source_kind_label(src.config.kind)),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(format!("[{}]", source_health_label(&src.health))),
                                    ),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(src.config.url.clone()),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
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
                            .child(
                                Button::new(SharedString::from(format!("rm-src-{sid_rm}")))
                                    .ghost()
                                    .xsmall()
                                    .label("移除")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let eng = Arc::clone(&this.engine);
                                        let id = sid_rm.clone();
                                        this.tokio.spawn(async move {
                                            let _ = eng.remove_source(&id).await;
                                            let _ = eng.refresh_catalog().await;
                                        });
                                        cx.notify();
                                    })),
                            ),
                    ),
            );
        }

        let kind_btn = |id: &'static str, label: &'static str, kind: SourceKind| {
            let mut b = Button::new(id)
                .small()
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

        v_flex()
            .w_full()
            .gap_4()
            .child(div().text_lg().font_bold().child("设置与分发源"))
            // Desktop & Quick Launcher card
            .child(
                v_flex()
                    .w_full()
                    .p_4()
                    .gap_3()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(div().text_base().font_semibold().child("快速启动器、托盘与外观"))
                    .child(
                        h_flex()
                            .gap_4()
                            .flex_wrap()
                            .child(
                                Checkbox::new("cfg-close-tray")
                                    .label("点击关闭按钮时最小化到系统托盘")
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
                            )
                            .child(
                                Checkbox::new("cfg-index-sm")
                                    .label("自动索引 Windows 开始菜单应用（支持拼音搜索）")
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
                            .gap_2()
                            .child(div().text_xs().text_color(cx.theme().muted_foreground).child("全局快速启动快捷键："))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .items_center()
                                    .child(div().w(px(240.0)).child(Input::new(&self.hotkey_input)))
                                    .child(
                                        Button::new("save-hotkey")
                                            .primary()
                                            .small()
                                            .label("应用快捷键")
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
                    ),
            )
            // Directory & Mode card
            .child(
                v_flex()
                    .w_full()
                    .p_4()
                    .gap_3()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(div().text_base().font_semibold().child("运行模式与默认安装目录"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(mode_desc),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("当前解析后的默认安装根目录：{resolved_install_root}")),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&self.install_root_input)))
                            .child(
                                Button::new("browse-install-root")
                                    .outline()
                                    .small()
                                    .label("浏览...")
                                    .on_click(cx.listener(move |_, _, window, cx| {
                                        Self::browse_folder_into(
                                            root_browse.clone(),
                                            "选择默认安装根目录",
                                            window,
                                            cx,
                                        );
                                    })),
                            )
                            .child(
                                Button::new("save-install-root")
                                    .primary()
                                    .small()
                                    .label("保存根目录")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.save_paths_settings(cx);
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .child(div().text_sm().child("最大并发下载数："))
                            .child(concurrency_row),
                    ),
            )
            // Sources card
            .child(
                v_flex()
                    .w_full()
                    .p_4()
                    .gap_3()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(div().text_base().font_semibold().child("分发源（支持多源并行合并展示）"))
                    .child(source_rows)
                    .child(
                        v_flex()
                            .pt_2()
                            .gap_2()
                            .child(div().text_sm().font_semibold().child("新增分发源"))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(kind_btn("kind-smb", "SMB 内网共享", SourceKind::Smb))
                                    .child(kind_btn("kind-http", "HTTP / HTTPS", SourceKind::Http))
                                    .child(kind_btn("kind-local", "本地目录", SourceKind::Local)),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(div().w(px(190.0)).child(Input::new(&self.new_source_name)))
                                    .child(div().flex_1().child(Input::new(&self.new_source_url)))
                                    .when(self.new_source_kind == SourceKind::Local, |el| {
                                        el.child(
                                            Button::new("browse-local-src")
                                                .outline()
                                                .small()
                                                .label("浏览...")
                                                .on_click(cx.listener(move |_, _, window, cx| {
                                                    Self::browse_folder_into(
                                                        src_url_browse.clone(),
                                                        "选择本地分发源目录",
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
                                            .label("添加并刷新")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.add_new_source(cx);
                                            })),
                                    ),
                            ),
                    ),
            )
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
        let body = match self.active_tab {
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
        };

        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                TitleBar::new().child(
                    h_flex()
                        .w_full()
                        .px_2()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(img(Arc::clone(&self.brand_icon)).size(px(16.0)).rounded_sm())
                                .child(div().text_sm().font_semibold().child("Drydock Launcher")),
                        ),
                ),
            )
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
                            .p_5()
                            .gap_4()
                            .overflow_y_scroll()
                            .child(self.render_banners(cx))
                            .when_some(self.install_dialog.as_ref(), |el, dlg| {
                                el.child(self.render_install_panel(dlg, cx))
                            })
                            .when_some(self.relocate_dialog.as_ref(), |el, dlg| {
                                el.child(self.render_relocate_panel(dlg, cx))
                            })
                            .child(body),
                    ),
            )
    }
}
