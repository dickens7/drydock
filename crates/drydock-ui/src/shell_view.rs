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
        let (area, title) = match self.active_tab {
            NavTab::Installed => ("工作台", "我的应用"),
            NavTab::Store => ("工作台", "发现应用"),
            NavTab::Github => ("管理与分发", "发布管理 / GitHub Release"),
            NavTab::UnityProjects => ("工作台", "Unity 项目"),
            NavTab::LocalApps => ("工作台", "本机应用"),
            NavTab::Tasks => ("管理", "下载与任务"),
            NavTab::Settings => ("管理", "偏好设置"),
            NavTab::Packager => ("管理与分发", "发布管理"),
        };
        TitleBar::new().child(
            h_flex()
                .w_full()
                .gap_3()
                .px_4()
                .items_center()
                .child(
                    div()
                        .w(px(design::SIDEBAR_WIDTH - 32.0))
                        .text_xs()
                        .font_semibold()
                        .text_color(cx.theme().muted_foreground)
                        .child("DRYDOCK / DESKTOP"),
                )
                .child(design::section_label(area, cx))
                .child(
                    Icon::new(IconName::ChevronRight)
                        .xsmall()
                        .text_color(cx.theme().muted_foreground),
                )
                .child(div().text_xs().child(title))
                .child(div().flex_1())
                .child(design::section_label(
                    format!("v{}  /  {}", env!("CARGO_PKG_VERSION"), design::EDITION),
                    cx,
                )),
        )
    }

    // Keep interactive controls outside the Windows native caption drag region.
    fn render_build_controls(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let dark = self.snapshot.config.ui.theme == ThemePreference::Dark;
        h_flex()
            .gap_1()
            .items_center()
            .child(
                Button::new("edition-info")
                    .ghost()
                    .xsmall()
                    .flex_1()
                    .icon(IconName::Info)
                    .label("版本与路径")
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
    }

    fn workspace_nav(
        &self,
        id: &'static str,
        icon: IconName,
        title: &'static str,
        tab: NavTab,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        Button::new(id)
            .ghost()
            .w_full()
            .h(px(if self.compact_navigation { 30.0 } else { 42.0 }))
            .justify_start()
            .icon(icon)
            .label(title)
            .when(self.active_tab == tab, |button| {
                button
                    .bg(cx.theme().accent)
                    .text_color(cx.theme().accent_foreground)
            })
            .on_click(cx.listener(move |this, _, _, cx| this.navigate(tab, cx)))
    }

    pub(super) fn render_sidebar(&self, compact: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let quick = self.desktop_tx.clone();
        let active = self
            .snapshot
            .tasks
            .iter()
            .filter(|task| !task.phase.is_terminal())
            .count();
        let failed = self
            .snapshot
            .tasks
            .iter()
            .filter(|task| task.phase == TaskPhase::Failed)
            .count();
        let connected = self
            .snapshot
            .sources
            .iter()
            .filter(|source| source.config.enabled && matches!(source.health, SourceHealth::Connected))
            .count();
        let enabled = self
            .snapshot
            .sources
            .iter()
            .filter(|source| source.config.enabled)
            .count();
        v_flex()
            .w(px(if compact { 180.0 } else { design::SIDEBAR_WIDTH }))
            .h_full()
            .flex_shrink_0()
            .px_3()
            .pt(px(if compact { 12.0 } else { 24.0 }))
            .pb_3()
            .gap(px(if compact { 6.0 } else { 20.0 }))
            .bg(cx.theme().sidebar)
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .px_2()
                    .gap_3()
                    .items_center()
                    .child(
                        h_flex()
                            .size(px(36.0))
                            .rounded_lg()
                            .bg(cx.theme().primary)
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .text_xl()
                                    .font_bold()
                                    .text_color(cx.theme().primary_foreground)
                                    .child("D"),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_shrink_0()
                            .gap_1()
                            .child(div().text_lg().font_bold().child("Drydock"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("应用与开发工作区"),
                            ),
                    ),
            )
            .child(
                Button::new("sidebar-quick-launch")
                    .outline()
                    .w_full()
                    .icon(IconName::Search)
                    .label("快速启动")
                    .tooltip(format!(
                        "搜索与启动应用 · {}",
                        self.snapshot.config.ui.quick_launch_hotkey
                    ))
                    .on_click(move |_, _, _| {
                        let _ = quick.send(DesktopEvent::ToggleQuickLauncher);
                    }),
            )
            .child(
                v_flex()
                    .id("workspace-navigation")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .gap(px(if compact { 6.0 } else { 20.0 }))
                    .child(
                        v_flex()
                            .flex_shrink_0()
                            .gap_1()
                            .child(design::section_label("工作台", cx).px_3().pb_2())
                            .child(self.workspace_nav(
                                "nav-installed",
                                IconName::LayoutDashboard,
                                "我的应用",
                                NavTab::Installed,
                                cx,
                            ))
                            .child(self.workspace_nav(
                                "nav-store",
                                IconName::Inbox,
                                "发现应用",
                                NavTab::Store,
                                cx,
                            ))
                            .child(self.workspace_nav(
                                "nav-unity-proj",
                                IconName::Cpu,
                                "Unity 项目",
                                NavTab::UnityProjects,
                                cx,
                            ))
                            .child(self.workspace_nav(
                                "nav-local",
                                IconName::SquareTerminal,
                                "本机应用",
                                NavTab::LocalApps,
                                cx,
                            )),
                    )
                    .child(
                        v_flex()
                            .flex_shrink_0()
                            .gap_1()
                            .child(design::section_label("管理与分发", cx).px_3().pb_2())
                            .child(self.workspace_nav(
                                "nav-tasks",
                                IconName::ArrowDown,
                                "下载与任务",
                                NavTab::Tasks,
                                cx,
                            ))
                            .child(
                                Button::new("nav-pack")
                                    .ghost()
                                    .w_full()
                                    .h(px(if self.compact_navigation { 30.0 } else { 42.0 }))
                                    .justify_start()
                                    .icon(IconName::Frame)
                                    .label("发布中心")
                                    .when(
                                        matches!(self.active_tab, NavTab::Packager | NavTab::Github),
                                        |button| {
                                            button
                                                .bg(cx.theme().accent)
                                                .text_color(cx.theme().accent_foreground)
                                        },
                                    )
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.open_packager(window, cx)),
                                    ),
                            )
                            .child(div().pl_4().child(self.workspace_nav(
                                "nav-github",
                                IconName::Github,
                                "GitHub Release",
                                NavTab::Github,
                                cx,
                            )))
                            .child(self.workspace_nav(
                                "nav-settings",
                                IconName::Settings,
                                "偏好设置",
                                NavTab::Settings,
                                cx,
                            )),
                    ),
            )
            .when(!compact, |sidebar| {
                sidebar.child(
                    v_flex()
                        .gap_3()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(cx.theme().border)
                        .child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(div().size(px(6.0)).rounded_full().bg(if connected > 0 {
                                    cx.theme().success
                                } else {
                                    cx.theme().muted_foreground
                                }))
                                .child(div().text_xs().child(if self.refreshing {
                                    "正在同步仓库".into()
                                } else if enabled == 0 {
                                    "尚未连接仓库".into()
                                } else {
                                    format!("{connected} / {enabled} 个仓库在线")
                                })),
                        )
                        .when(active + failed > 0, |panel| {
                            panel.child(
                                Button::new("sidebar-activity")
                                    .ghost()
                                    .xsmall()
                                    .w_full()
                                    .label(format!("{active} 项进行中 · {failed} 项需处理"))
                                    .on_click(cx.listener(|this, _, _, cx| this.navigate(NavTab::Tasks, cx))),
                            )
                        })
                        .child(
                            Button::new("sidebar-refresh")
                                .ghost()
                                .small()
                                .w_full()
                                .icon(IconName::RefreshCw)
                                .label("同步仓库")
                                .loading(self.refreshing)
                                .disabled(self.refreshing)
                                .tooltip("同步应用和版本 · F5")
                                .on_click(cx.listener(|this, _, _, cx| this.trigger_refresh(cx))),
                        ),
                )
            })
            .when(compact, |sidebar| {
                sidebar.child(
                    Button::new("compact-sync")
                        .ghost()
                        .small()
                        .w_full()
                        .icon(IconName::RefreshCw)
                        .label(format!("{connected}/{enabled} 仓库 · 同步"))
                        .loading(self.refreshing)
                        .disabled(self.refreshing)
                        .on_click(cx.listener(|this, _, _, cx| this.trigger_refresh(cx))),
                )
            })
            .child(
                Button::new("open-diagnostics")
                    .ghost()
                    .small()
                    .w_full()
                    .icon(IconName::FolderOpen)
                    .label("打开日志")
                    .on_click(cx.listener(|this, _, _, _| {
                        crate::format::open_folder_in_file_manager(
                            &this.engine.layout().data_dir().join("logs"),
                        )
                    })),
            )
            .child(self.render_build_controls(cx))
    }

    pub(super) fn render_banners(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut banners = v_flex().w_full().min_w_0().flex_shrink_0().gap_2();
        if let Some(error) = &self.snapshot.github.load_error {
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
                    .child(div().flex_1().min_w_0().text_sm().child(notice.clone()))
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
        banners
    }
}
