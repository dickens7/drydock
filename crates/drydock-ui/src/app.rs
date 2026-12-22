use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use drydock_core::{Engine, EngineSnapshot, InstallRequest, RunMode, TaskInfo, TaskPhase};
use drydock_manifest::{AppKind, AppManifest, CatalogAppSummary, SourceConfig, SourceKind};
use drydock_transport::SourceHealth;
use drydock_win::SingleInstanceGuard;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme, IconName, Sizable, StyledExt, TitleBar, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use tokio::runtime::Handle as TokioHandle;

use crate::format::{format_bytes, kind_badge, source_health_label, source_kind_label, task_phase_label};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NavTab {
    All,
    Unity,
    Tools,
    Tasks,
    Settings,
}

struct PendingInstallDialog {
    app_id: String,
    app_name: String,
    target_dir_input: Entity<InputState>,
    default_dir: String,
    selected_modules: BTreeSet<String>,
}

pub struct DrydockApp {
    engine: Arc<Engine>,
    tokio: TokioHandle,
    single_instance: Arc<Mutex<Option<SingleInstanceGuard>>>,
    snapshot: EngineSnapshot,
    active_tab: NavTab,
    search_input: Entity<InputState>,
    search_query: String,
    install_dialog: Option<PendingInstallDialog>,
    // Settings form inputs
    install_root_input: Entity<InputState>,
    new_source_name: Entity<InputState>,
    new_source_url: Entity<InputState>,
    new_source_kind: SourceKind,
    status_toast: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl DrydockApp {
    pub fn new(
        engine: Arc<Engine>,
        tokio: TokioHandle,
        single_instance: Arc<Mutex<Option<SingleInstanceGuard>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let snapshot = engine.snapshot();
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索应用、Unity 版本或标签..."));
        let default_root_str = snapshot.config.paths.default_install_root.clone();
        let install_root_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 D:\\DrydockApps 或相对路径 apps")
                .default_value(default_root_str)
        });
        let new_source_name =
            cx.new(|cx| InputState::new(window, cx).placeholder("源名称，例如 公司内网 NAS"));
        let new_source_url = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("例如 \\\\10.0.0.10\\drydock-repo 或 https://apps.internal/drydock")
        });

        let search_sub = cx.subscribe_in(&search_input, window, |this, state, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.search_query = state.read(cx).value().to_string();
                cx.notify();
            }
        });

        // Bridge Engine watch channel into GPUI entity notifications.
        let mut rx = engine.subscribe();
        cx.spawn(async move |this, cx| {
            while rx.changed().await.is_ok() {
                let snap = rx.borrow().clone();
                let updated = this.update(cx, |app, cx| {
                    app.snapshot = snap;
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();

        // Trigger initial catalog probe on startup (never auto-pops SMB password prompt).
        let eng_init = Arc::clone(&engine);
        tokio.spawn(async move {
            if let Err(e) = eng_init.refresh_catalog().await {
                tracing::warn!("initial catalog refresh failed: {e}");
                eng_init.set_notice(Some(format!("刷新目录失败: {e}"))).await;
            }
        });

        Self {
            engine,
            tokio,
            single_instance,
            snapshot,
            active_tab: NavTab::All,
            search_input,
            search_query: String::new(),
            install_dialog: None,
            install_root_input,
            new_source_name,
            new_source_url,
            new_source_kind: SourceKind::Smb,
            status_toast: None,
            _subscriptions: vec![search_sub],
        }
    }

    fn trigger_refresh(&mut self, cx: &mut Context<Self>) {
        self.status_toast = Some("正在探测分发源并刷新应用目录...".into());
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

    fn open_install_dialog(
        &mut self,
        summary: &CatalogAppSummary,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
                .placeholder("输入该应用的自定义安装目录")
                .default_value(default_dir.clone())
        });

        self.install_dialog = Some(PendingInstallDialog {
            app_id: summary.id.clone(),
            app_name: summary.name.clone(),
            target_dir_input,
            default_dir,
            selected_modules,
        });
        cx.notify();
    }

    fn confirm_install(&mut self, cx: &mut Context<Self>) {
        let Some(dlg) = self.install_dialog.take() else {
            return;
        };
        let dir_text = dlg.target_dir_input.read(cx).value().trim().to_owned();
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
        self.status_toast = Some("正在校验签名并应用更新...".into());
        cx.notify();
        self.tokio.spawn(async move {
            let res = eng
                .apply_pending_self_update(|| {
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

    fn save_paths_settings(&mut self, cx: &mut Context<Self>) {
        let new_root = self.install_root_input.read(cx).value().trim().to_owned();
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
        let url = self.new_source_url.read(cx).value().trim().to_owned();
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

    fn render_banners(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut container = v_flex().w_full().gap_2();

        // 1. Self-update banner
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
                    .rounded_md()
                    .bg(cx.theme().accent)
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

        // 2. Non-intrusive SMB auth & 1219 conflict banners
        for src in &self.snapshot.sources {
            match &src.health {
                SourceHealth::AuthRequired { share } => {
                    let sid = src.config.id.clone();
                    container = container.child(
                        h_flex()
                            .w_full()
                            .px_4()
                            .py_2()
                            .rounded_md()
                            .border_1()
                            .border_color(cx.theme().warning)
                            .bg(cx.theme().secondary)
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .child(format!("内网 SMB 共享未登录：{} ({})", src.config.name, share)),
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
                    container = container.child(
                        h_flex()
                            .w_full()
                            .px_4()
                            .py_2()
                            .rounded_md()
                            .border_1()
                            .border_color(cx.theme().danger)
                            .bg(cx.theme().secondary)
                            .justify_between()
                            .items_center()
                            .child(div().text_sm().child(format!(
                                "SMB 凭据冲突 (1219)：{} ({}) 存在其他账号会话",
                                src.config.name, share
                            )))
                            .child(
                                Button::new(SharedString::from(format!("smb-fix-{sid}")))
                                    .danger()
                                    .small()
                                    .label("断开旧连接并重试")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.trigger_smb_login(sid.clone(), true, cx);
                                    })),
                            ),
                    );
                }
                _ => {}
            }
        }

        // 3. General notice / toast
        if let Some(msg) = self.snapshot.last_notice.as_ref().or(self.status_toast.as_ref()) {
            container = container.child(
                h_flex()
                    .w_full()
                    .px_4()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(msg.clone()),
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
            .filter(|t| {
                !matches!(
                    t.phase,
                    TaskPhase::Completed | TaskPhase::Failed | TaskPhase::Cancelled
                )
            })
            .count();

        let tasks_label = if active_tasks > 0 {
            format!("下载与任务 ({active_tasks})")
        } else {
            "下载与任务".to_owned()
        };

        let nav_item = |id: &'static str, label: String, tab: NavTab| {
            let is_active = self.active_tab == tab;
            let mut btn =
                Button::new(id)
                    .w_full()
                    .label(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_tab = tab;
                        cx.notify();
                    }));
            if is_active {
                btn = btn.primary();
            } else {
                btn = btn.ghost();
            }
            btn
        };

        let mode_label = match &self.engine.layout().mode {
            RunMode::Portable { .. } => "便携模式 (Portable)",
            RunMode::Standard => "标准模式 (Standard)",
        };

        v_flex()
            .w(px(210.0))
            .h_full()
            .p_3()
            .gap_2()
            .border_r_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(
                v_flex()
                    .pb_3()
                    .gap_1()
                    .child(div().text_lg().font_bold().child("Drydock"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("v{} · {mode_label}", env!("CARGO_PKG_VERSION"))),
                    ),
            )
            .child(nav_item("nav-all", "全部应用".to_owned(), NavTab::All))
            .child(nav_item("nav-unity", "Unity 引擎".to_owned(), NavTab::Unity))
            .child(nav_item("nav-tools", "自研工具".to_owned(), NavTab::Tools))
            .child(nav_item("nav-tasks", tasks_label, NavTab::Tasks))
            .child(nav_item(
                "nav-settings",
                "设置与分发源".to_owned(),
                NavTab::Settings,
            ))
            .child(div().flex_1())
            .child(
                Button::new("sidebar-refresh")
                    .outline()
                    .w_full()
                    .icon(IconName::Redo2)
                    .label("刷新目录")
                    .on_click(cx.listener(|this, _, _, cx| this.trigger_refresh(cx))),
            )
    }

    fn render_catalog_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search_query.to_ascii_lowercase();
        let mut apps: Vec<CatalogAppSummary> = self
            .snapshot
            .catalog
            .as_ref()
            .map(|c| c.apps.clone())
            .unwrap_or_default();

        // Ensure locally installed apps remain visible and launchable even when offline or unauthenticated.
        for (id, entry) in &self.snapshot.state.installed {
            if !apps.iter().any(|a| &a.id == id) {
                apps.push(CatalogAppSummary {
                    id: id.clone(),
                    name: id.clone(),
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
                });
            }
        }

        let apps: Vec<CatalogAppSummary> = apps
            .into_iter()
            .filter(|a| match self.active_tab {
                NavTab::Unity => a.kind == AppKind::UnityEditor,
                NavTab::Tools => a.kind != AppKind::UnityEditor,
                _ => true,
            })
            .filter(|a| {
                query.is_empty()
                    || a.name.to_ascii_lowercase().contains(&query)
                    || a.id.to_ascii_lowercase().contains(&query)
                    || a.summary.to_ascii_lowercase().contains(&query)
                    || a.tags.iter().any(|t| t.to_ascii_lowercase().contains(&query))
            })
            .collect();

        let mut list = v_flex().w_full().gap_3();
        if apps.is_empty() {
            list = list.child(
                v_flex()
                    .w_full()
                    .p_8()
                    .gap_2()
                    .items_center()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(div().text_base().font_semibold().child("暂无可展示的应用"))
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("请确认已配置并登录内网 SMB 或 HTTP 分发源，然后点击“刷新目录”。"),
                    ),
            );
        } else {
            for app in apps {
                list = list.child(self.render_app_card(&app, cx));
            }
        }

        v_flex()
            .w_full()
            .gap_4()
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .items_center()
                    .child(div().flex_1().child(Input::new(&self.search_input)))
                    .child(
                        div().text_xs().text_color(cx.theme().muted_foreground).child(
                            self.snapshot
                                .catalog
                                .as_ref()
                                .map(|c| format!("源: {}", c.repo_name))
                                .unwrap_or_else(|| "离线模式".to_owned()),
                        ),
                    ),
            )
            .child(list)
    }

    fn render_app_card(&self, app: &CatalogAppSummary, cx: &mut Context<Self>) -> impl IntoElement {
        let installed = self.snapshot.state.installed.get(&app.id);
        let manifest_format = self.snapshot.manifests.get(&app.id).and_then(|m| match m {
            AppManifest::Portable(p) => p.latest_release().map(|r| r.artifact.format),
            _ => None,
        });

        let has_update = installed.is_some_and(|i| i.version != app.latest_version);
        let badge = kind_badge(app.kind, manifest_format);

        let install_dir = installed.map(|i| self.engine.layout().resolve_stored_path(&i.install_dir));
        let install_path_text = installed
            .zip(install_dir.as_ref())
            .map(|(i, dir)| format!("已装 v{} · {}", i.version, dir.display()));

        let mut actions = h_flex().gap_2().items_center();
        if let Some(dir) = install_dir {
            let launch_id = app.id.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("launch-{}", app.id)))
                    .primary()
                    .small()
                    .label("启动")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.trigger_launch(launch_id.clone(), cx);
                    })),
            );
            if has_update {
                let summary_clone = app.clone();
                actions = actions.child(
                    Button::new(SharedString::from(format!("upgrade-{}", app.id)))
                        .outline()
                        .small()
                        .label(format!("升级至 {}", app.latest_version))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_install_dialog(&summary_clone, window, cx);
                        })),
                );
            }
            actions = actions.child(
                Button::new(SharedString::from(format!("open-dir-{}", app.id)))
                    .outline()
                    .small()
                    .label("打开目录")
                    .on_click(cx.listener(move |_, _, _, _| {
                        open_folder_in_file_manager(&dir);
                    })),
            );
            let uninstall_id = app.id.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("uninstall-{}", app.id)))
                    .ghost()
                    .small()
                    .label("卸载")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.trigger_uninstall(uninstall_id.clone(), cx);
                    })),
            );
        } else {
            let summary_clone = app.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("install-{}", app.id)))
                    .primary()
                    .small()
                    .label("安装...")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open_install_dialog(&summary_clone, window, cx);
                    })),
            );
        }

        h_flex()
            .w_full()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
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
                            .child(div().text_base().font_semibold().child(app.name.clone()))
                            .child(
                                div()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded_sm()
                                    .bg(cx.theme().background)
                                    .text_xs()
                                    .child(badge),
                            )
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
                        el.child(div().text_xs().text_color(cx.theme().muted_foreground).child(txt))
                    }),
            )
            .child(actions)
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

        v_flex()
            .w_full()
            .p_4()
            .gap_3()
            .rounded_lg()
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
                                Button::new("reset-install-dir")
                                    .outline()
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

    fn render_tasks_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut list = v_flex().w_full().gap_3();
        if self.snapshot.tasks.is_empty() {
            list = list.child(
                div()
                    .p_6()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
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
            .child(div().text_lg().font_bold().child("下载与安装队列"))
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
        );
        let is_active = !matches!(
            task.phase,
            TaskPhase::Completed | TaskPhase::Failed | TaskPhase::Cancelled
        );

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

        let cancel_id = task.id.clone();

        v_flex()
            .w_full()
            .p_4()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_sm().font_semibold().child(task.title.clone()))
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
                                        .ghost()
                                        .xsmall()
                                        .label("取消")
                                        .on_click(cx.listener(move |this, _, _, _| {
                                            let eng = Arc::clone(&this.engine);
                                            let tid = cancel_id.clone();
                                            this.tokio.spawn(async move {
                                                eng.cancel_task(&tid).await;
                                            });
                                        })),
                                )
                            }),
                    ),
            )
            .child(progress_el)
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

        let concurrency = self.snapshot.config.downloads.max_concurrent;
        let mut concurrency_row = h_flex().gap_2().items_center();
        for n in 1..=4usize {
            let mut btn = Button::new(SharedString::from(format!("conc-{n}")))
                .small()
                .label(format!("{n}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.set_download_concurrency(n, cx);
                }));
            if concurrency == n {
                btn = btn.primary();
            } else {
                btn = btn.outline();
            }
            concurrency_row = concurrency_row.child(btn);
        }

        let mut source_rows = v_flex().w_full().gap_2();
        for src in &self.snapshot.sources {
            let sid = src.config.id.clone();
            let sid_rm = sid.clone();
            let needs_login = matches!(src.health, SourceHealth::AuthRequired { .. });
            let has_conflict = matches!(src.health, SourceHealth::CredentialConflict { .. });

            source_rows = source_rows.child(
                h_flex()
                    .w_full()
                    .p_3()
                    .rounded_md()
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
            if self.new_source_kind == kind {
                b = b.primary();
            } else {
                b = b.outline();
            }
            b
        };

        v_flex()
            .w_full()
            .gap_4()
            .child(div().text_lg().font_bold().child("设置与分发源"))
            // Directory & Mode card
            .child(
                v_flex()
                    .w_full()
                    .p_4()
                    .gap_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(div().text_base().font_semibold().child("运行模式与目录"))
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
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(div().text_base().font_semibold().child("分发源（SMB / HTTP / 本地）"))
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
                                    .child(div().w(px(200.0)).child(Input::new(&self.new_source_name)))
                                    .child(div().flex_1().child(Input::new(&self.new_source_url)))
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

fn chrono_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn open_folder_in_file_manager(dir: &std::path::Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(dir).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
}

impl Render for DrydockApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.active_tab {
            NavTab::All | NavTab::Unity | NavTab::Tools => self.render_catalog_view(cx).into_any_element(),
            NavTab::Tasks => self.render_tasks_view(cx).into_any_element(),
            NavTab::Settings => self.render_settings_view(cx).into_any_element(),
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
                        .items_center()
                        .justify_between()
                        .child(div().text_sm().font_semibold().child("Drydock Launcher")),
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
                            .child(body),
                    ),
            )
    }
}
