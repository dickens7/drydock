//! Application frame: quiet navigation, visible build identity, and actionable status.
use super::{
    ActiveTheme, Arc, Button, ButtonVariants, ClipboardItem, Context, DesktopEvent, Disableable, DrydockApp,
    FluentBuilder, Icon, IconName, InteractiveElement, IntoElement, NavTab, ParentElement, Sizable,
    SourceHealth, Styled, StyledExt, TaskPhase, ThemePreference, TitleBar, div, h_flex, px, v_flex,
};
use crate::design;
use gpui_kit::component::scroll::ScrollableElement;

impl DrydockApp {
    pub(super) fn render_titlebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let title = match self.active_tab {
            NavTab::Home => "工作台",
            NavTab::Devices => "我的设备",
            NavTab::Screens => "屏幕布局",
            NavTab::Clipboard => "共享剪贴板",
            NavTab::Transfers => "文件传输",
            NavTab::Installed => "我的应用",
            NavTab::Store => "发现应用",
            NavTab::Github => "GitHub 订阅",
            NavTab::UnityProjects => "Unity 项目",
            NavTab::LocalApps => "本机应用",
            NavTab::Tasks => "任务中心",
            NavTab::Settings => "偏好设置",
            NavTab::Packager => "发布中心",
        };
        TitleBar::new().child(
            h_flex()
                .w_full()
                .px_4()
                .gap_2()
                .items_center()
                .text_xs()
                .child(div().font_semibold().child("Drydock"))
                .child(
                    Icon::new(IconName::ChevronRight)
                        .xsmall()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(div().text_color(cx.theme().muted_foreground).child(title)),
        )
    }

    fn workspace_nav(
        &self,
        id: &'static str,
        icon: IconName,
        title: &'static str,
        tab: NavTab,
        key: u8,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let active = self.active_tab == tab;
        let rail = self.compact_navigation;
        let tip = if key < 10 {
            format!("{title}    Ctrl+{key}")
        } else {
            title.to_owned()
        };
        let count = match tab {
            NavTab::Devices => self.sync.snapshot.pending.len(),
            NavTab::Transfers => self.sync.active_count(),
            _ => 0,
        };
        let mut item = Button::new(id)
            .ghost()
            .w_full()
            .h(px(if rail { 34.0 } else { 35.0 }))
            .aria_selected(active)
            .accessibility_label(title)
            .tooltip(tip)
            .when(rail, |b| b.icon(icon))
            .when(!rail, |b| {
                b.child(
                    h_flex()
                        .w_full()
                        .items_center()
                        .gap_3()
                        .child(Icon::new(icon).small())
                        .child(div().text_sm().child(title))
                        .when(count > 0, |r| {
                            r.child(div().flex_1()).child(design::badge(
                                count.to_string(),
                                cx.theme().primary,
                                cx,
                            ))
                        }),
                )
            })
            .when(active, |b| {
                b.bg(cx.theme().accent)
                    .text_color(cx.theme().accent_foreground)
                    .font_semibold()
            });
        if !active {
            item = item.text_color(cx.theme().muted_foreground);
        }
        item.on_click(cx.listener(move |this, _, window, cx| {
            if tab == NavTab::Packager {
                this.open_packager(window, cx);
            } else {
                this.navigate(tab, cx);
            }
        }))
    }

    pub(super) fn render_sidebar(&self, rail: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let quick = self.desktop_tx.clone();
        let group = |label: &'static str, cx: &gpui_kit::App| {
            if rail {
                div().mx_2().my_1().h(px(1.0)).bg(cx.theme().border)
            } else {
                design::section_label(label, cx).pl_3().pt_2().pb_1()
            }
        };
        let mut links = v_flex().w_full().flex_shrink_0().gap(px(2.0));
        for (label, entries) in [
            (
                "工作区",
                [
                    ("nav-home", IconName::Frame, "工作台", NavTab::Home, 0),
                    ("nav-installed", IconName::Inbox, "我的应用", NavTab::Installed, 1),
                    (
                        "nav-unity-proj",
                        IconName::Cpu,
                        "Unity 项目",
                        NavTab::UnityProjects,
                        3,
                    ),
                    ("nav-local", IconName::HardDrive, "本机应用", NavTab::LocalApps, 4),
                ],
            ),
            (
                "跨设备协同",
                [
                    ("nav-devices", IconName::Network, "我的设备", NavTab::Devices, 9),
                    (
                        "nav-screens",
                        IconName::LayoutDashboard,
                        "屏幕布局",
                        NavTab::Screens,
                        10,
                    ),
                    (
                        "nav-clipboard",
                        IconName::Copy,
                        "共享剪贴板",
                        NavTab::Clipboard,
                        10,
                    ),
                    (
                        "nav-transfers",
                        IconName::ArrowUp,
                        "文件传输",
                        NavTab::Transfers,
                        10,
                    ),
                ],
            ),
            (
                "应用与分发",
                [
                    ("nav-store", IconName::Globe, "发现应用", NavTab::Store, 2),
                    ("nav-github", IconName::Github, "GitHub 订阅", NavTab::Github, 7),
                    ("nav-tasks", IconName::CircleCheck, "任务中心", NavTab::Tasks, 5),
                    (
                        "nav-pack",
                        IconName::SquareTerminal,
                        "发布中心",
                        NavTab::Packager,
                        8,
                    ),
                ],
            ),
        ] {
            links = links.child(group(label, cx));
            for (id, icon, title, tab, key) in entries {
                links = links.child(self.workspace_nav(id, icon, title, tab, key, cx));
            }
        }
        let nav = v_flex()
            .id("workspace-navigation")
            .flex_1()
            .min_h_0()
            .overflow_y_scrollbar()
            .child(links);
        v_flex()
            .w(px(if rail {
                design::RAIL_WIDTH
            } else {
                design::SIDEBAR_WIDTH
            }))
            .h_full()
            .flex_shrink_0()
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().sidebar_border)
            .px(px(if rail { 10.0 } else { 14.0 }))
            .py_3()
            .gap_2()
            .child(
                h_flex()
                    .h(px(42.0))
                    .flex_shrink_0()
                    .gap_3()
                    .items_center()
                    .when(rail, |r| r.justify_center())
                    .when(!rail, |r| r.px_2())
                    .child(super::img(Arc::clone(&self.brand_icon)).size(px(36.0)))
                    .when(!rail, |r| r.child(div().text_xl().font_bold().child("Drydock"))),
            )
            .child(
                Button::new("sidebar-quick-launch")
                    .outline()
                    .w_full()
                    .h(px(35.0))
                    .icon(IconName::Search)
                    .accessibility_label("快速启动")
                    .when(!rail, |b| {
                        b.justify_start().label("快速启动").child(div().flex_1()).child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child("Ctrl K"),
                        )
                    })
                    .tooltip(format!(
                        "快速启动    Ctrl+K   {}",
                        self.snapshot.config.ui.quick_launch_hotkey
                    ))
                    .on_click(move |_, _, _| {
                        let _ = quick.send(DesktopEvent::ToggleQuickLauncher);
                    }),
            )
            .child(nav)
            .child(
                v_flex()
                    .gap_1()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(self.workspace_nav(
                        "nav-settings",
                        IconName::Settings,
                        "偏好设置",
                        NavTab::Settings,
                        6,
                        cx,
                    ))
                    .when(!self.narrow_window, |s| {
                        s.child(
                            Button::new("rail")
                                .w_full()
                                .ghost()
                                .text_color(cx.theme().muted_foreground)
                                .when(rail, |b| b.icon(IconName::PanelLeftOpen))
                                .tooltip("切换侧栏    Ctrl+B")
                                .accessibility_label("切换侧栏")
                                .when(!rail, |b| {
                                    b.child(
                                        h_flex()
                                            .w_full()
                                            .gap_3()
                                            .items_center()
                                            .child(Icon::new(IconName::PanelLeftClose).small())
                                            .child(div().text_sm().child("收起侧栏")),
                                    )
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.rail_requested = !this.rail_requested;
                                    cx.notify();
                                })),
                        )
                    }),
            )
    }

    // The status strip remains reachable while the content scrolls.
    pub(super) fn render_statusbar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self
            .snapshot
            .tasks
            .iter()
            .filter(|t| !t.phase.is_terminal())
            .count()
            + self.sync.active_count();
        let failed = self
            .snapshot
            .tasks
            .iter()
            .filter(|t| matches!(t.phase, TaskPhase::Failed | TaskPhase::Cancelled))
            .count()
            + self.sync.issue_count();
        let sources = self.snapshot.sources.iter().filter(|s| s.config.enabled);
        let online = sources
            .clone()
            .filter(|s| matches!(s.health, SourceHealth::Connected))
            .count();
        let total = sources.count();
        let dark = self.snapshot.config.ui.theme == ThemePreference::Dark;
        let status = if self.refreshing {
            "正在同步".to_owned()
        } else if total == 0 {
            "连接仓库".into()
        } else {
            format!("仓库在线  {online}/{total}")
        };
        let tone = if self.refreshing {
            cx.theme().primary
        } else if total == 0 {
            cx.theme().muted_foreground
        } else if online == total {
            cx.theme().success
        } else {
            cx.theme().warning
        };
        let task_label = match (active, failed) {
            (0, 0) => "暂无任务".into(),
            (a, 0) => format!("{a} 项进行中"),
            (0, f) => format!("{f} 项待处理"),
            (a, f) => format!("进行中 {a}  ·  待处理 {f}"),
        };
        h_flex()
            .w_full()
            .flex_shrink_0()
            .h(px(39.0))
            .px_3()
            .gap_1()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().sidebar)
            .text_color(cx.theme().muted_foreground)
            .items_center()
            .child(div().size(px(7.0)).rounded_full().bg(tone))
            .child(
                Button::new("sources-status")
                    .ghost()
                    .small()
                    .label(status)
                    .tooltip("管理仓库连接")
                    .on_click(cx.listener(|this, _, _, cx| this.open_sources(cx))),
            )
            .child(
                Button::new("sidebar-refresh")
                    .ghost()
                    .small()
                    .icon(IconName::RefreshCw)
                    .loading(self.refreshing)
                    .disabled(self.refreshing)
                    .tooltip("同步仓库    F5")
                    .on_click(cx.listener(|this, _, _, cx| this.trigger_refresh(cx))),
            )
            .child(div().h(px(15.0)).w(px(1.0)).mx_2().bg(cx.theme().border))
            .child(
                Button::new("sidebar-activity")
                    .ghost()
                    .small()
                    .icon(if failed > 0 {
                        IconName::CircleAlert
                    } else {
                        IconName::Inbox
                    })
                    .when(failed > 0, |b| b.text_color(cx.theme().warning))
                    .label(task_label)
                    .tooltip("查看任务中心    Ctrl+5")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.navigate(NavTab::Tasks, cx);
                        this.task_filter = if active == 0 && failed > 0 {
                            super::TaskFilter::Issues
                        } else {
                            super::TaskFilter::All
                        };
                    })),
            )
            .child(div().flex_1())
            .child(
                Button::new("sync-status")
                    .ghost()
                    .small()
                    .icon(IconName::Network)
                    .label(self.sync.summary())
                    .when(!self.sync.snapshot.pending.is_empty(), |b| {
                        b.text_color(cx.theme().warning)
                    })
                    .tooltip("跨设备协同    Ctrl+9")
                    .on_click(cx.listener(|this, _, _, cx| this.navigate(NavTab::Devices, cx))),
            )
            .child(
                Button::new("open-diagnostics")
                    .ghost()
                    .small()
                    .icon(IconName::FolderOpen)
                    .tooltip("打开日志目录")
                    .when(!self.narrow_window, |b| b.label("日志"))
                    .on_click(cx.listener(|this, _, _, _| {
                        crate::format::open_folder_in_file_manager(
                            &this.engine.layout().data_dir().join("logs"),
                        )
                    })),
            )
            .child(
                Button::new("sidebar-theme")
                    .ghost()
                    .small()
                    .icon(if dark { IconName::Sun } else { IconName::Moon })
                    .tooltip(if dark {
                        "切换浅色外观"
                    } else {
                        "切换深色外观"
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_theme(window, cx))),
            )
            .child(
                Button::new("edition-info")
                    .disabled(self.sync.preview())
                    .ghost()
                    .small()
                    .label(format!("v{}  ·  07", env!("CARGO_PKG_VERSION")))
                    .tooltip("复制当前版本、程序路径和数据目录")
                    .on_click(cx.listener(|this, _, _, cx| {
                        let executable = std::env::current_exe()
                            .map(|path| path.display().to_string())
                            .unwrap_or_default();
                        cx.write_to_clipboard(ClipboardItem::new_string(format!(
                            "Drydock {} / {}\nExecutable: {}\nData: {}\nLogs: {}",
                            env!("CARGO_PKG_VERSION"),
                            design::EDITION,
                            executable,
                            this.engine.layout().data_dir().display(),
                            this.engine.layout().data_dir().join("logs").display()
                        )));
                        this.status_toast = Some("已复制版本、运行路径与数据目录。".into());
                        cx.notify();
                    })),
            )
    }

    pub(super) fn open_sources(&mut self, cx: &mut Context<Self>) {
        self.settings_section = super::SettingsSection::Repositories;
        self.navigate(NavTab::Settings, cx);
    }

    pub(super) fn render_banners(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut banners = v_flex().w_full().min_w_0().flex_shrink_0().gap_2();
        if self.active_tab == NavTab::Github
            && let Some(error) = &self.snapshot.github.load_error
        {
            banners = banners.child(
                div()
                    .w_full()
                    .min_w_0()
                    .text_sm()
                    .text_color(cx.theme().warning)
                    .child(error.clone()),
            );
        }
        if let Some(update) = &self.snapshot.update_available {
            banners = banners.child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .px_4()
                    .py_2()
                    .rounded_lg()
                    .bg(cx.theme().accent)
                    .child(div().flex_1().text_sm().child(format!(
                        "Drydock {} 可用{}",
                        update.target_version,
                        if update.mandatory { " · 必须更新" } else { "" }
                    )))
                    .child(
                        Button::new("apply-self-update")
                            .primary()
                            .small()
                            .label("重启并更新")
                            .on_click(cx.listener(|this, _, _, cx| this.trigger_self_update(cx))),
                    ),
            );
        }
        if let Some(source) = self.snapshot.sources.iter().find(|source| {
            source.config.enabled
                && matches!(
                    source.health,
                    SourceHealth::AuthRequired { .. } | SourceHealth::CredentialConflict { .. }
                )
        }) {
            let id = source.config.id.clone();
            let conflict = matches!(source.health, SourceHealth::CredentialConflict { .. });
            banners = banners.child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .px_4()
                    .py_2()
                    .rounded_lg()
                    .bg(cx.theme().secondary)
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .small()
                            .text_color(cx.theme().warning),
                    )
                    .child(div().flex_1().text_sm().child(format!(
                        "{} · {}",
                        source.config.name,
                        if conflict {
                            "共享登录冲突"
                        } else {
                            "需要登录共享仓库"
                        }
                    )))
                    .child(
                        Button::new("source-action")
                            .outline()
                            .small()
                            .label(if conflict { "重新连接" } else { "登录仓库" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.trigger_smb_login(id.clone(), conflict, cx)
                            })),
                    ),
            );
        }
        if let Some(notice) = self.status_toast.as_ref().or(self.snapshot.last_notice.as_ref()) {
            let copy = notice.clone();
            banners = banners.child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .px_4()
                    .py_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(Icon::new(IconName::Info).small().text_color(cx.theme().primary))
                    .child(
                        div()
                            .id("notice-scroll")
                            .flex_1()
                            .min_w_0()
                            .max_h(px(64.0))
                            .text_sm()
                            .overflow_y_scrollbar()
                            .child(div().w_full().child(notice.clone())),
                    )
                    .child(
                        Button::new("copy-notice")
                            .ghost()
                            .xsmall()
                            .label("复制")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                            }),
                    )
                    .child(
                        Button::new("dismiss-notice")
                            .ghost()
                            .xsmall()
                            .icon(IconName::Close)
                            .tooltip("关闭通知")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.status_toast = None;
                                let engine = Arc::clone(&this.engine);
                                this.tokio.spawn(async move {
                                    engine.set_notice(None).await;
                                });
                                cx.notify();
                            })),
                    ),
            );
        }
        let visible = self.status_toast.is_some()
            || self.snapshot.last_notice.is_some()
            || self.snapshot.update_available.is_some()
            || (self.active_tab == NavTab::Github && self.snapshot.github.load_error.is_some())
            || self.snapshot.sources.iter().any(|s| {
                s.config.enabled
                    && matches!(
                        s.health,
                        SourceHealth::AuthRequired { .. } | SourceHealth::CredentialConflict { .. }
                    )
            });
        banners.when(visible, |p| p.pb_3())
    }
}
