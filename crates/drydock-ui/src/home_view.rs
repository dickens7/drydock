//! The home view uses live launch history, configured workspaces and authenticated sessions.
use super::{
    ActiveTheme, Button, ButtonVariants, Context, DesktopEvent, DrydockApp, FluentBuilder, Icon, IconName,
    NavTab, ParentElement, SharedString, Sizable, Styled, StyledExt, TaskPhase, div, h_flex, px, v_flex,
};
use crate::design;
use gpui_kit::{Div, Hsla, rgb};

fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}
fn display(w: f32, tint: Hsla) -> Div {
    let line = |len: f32, tone| div().h(px(4.)).w(px(len)).rounded_full().bg(tone);
    let dots = h_flex()
        .gap_1()
        .mb_1()
        .children([0x92e7dc, 0x98baff, 0xc7dfff].map(|c| div().size(px(4.)).rounded_full().bg(rgb(c))));
    v_flex()
        .items_center()
        .child(
            v_flex()
                .w(px(w))
                .h(px(w * 0.64))
                .rounded_lg()
                .border_2()
                .border_color(tint)
                .bg(rgb(0x132a4b))
                .gap_1()
                .p_2()
                .child(dots)
                .child(line(w * 0.33, tint))
                .child(line(w * 0.54, color(0x466998)))
                .child(line(w * 0.42, color(0x466998))),
        )
        .child(div().w(px(6.)).h(px(8.)).bg(tint))
        .child(div().w(px(38.)).h(px(3.)).rounded_full().bg(tint))
}
pub(super) fn screens_art() -> Div {
    h_flex()
        .items_center()
        .gap_2()
        .flex_shrink_0()
        .child(display(126., color(0x8cbcff)))
        .child(
            h_flex()
                .gap_1()
                .children((0..4).map(|_| div().size(px(4.)).bg(rgb(0x6edacc)).rounded_full())),
        )
        .child(display(106., color(0x6edacc)))
}

impl DrydockApp {
    pub(super) fn render_dashboard(&self, cx: &mut Context<Self>) -> Div {
        let quick = self.desktop_tx.clone();
        let heading = row()
            .justify_between()
            .child(div().text_2xl().font_bold().child("工作台"))
            .child(
                Button::new("home-search")
                    .outline()
                    .icon(IconName::Search)
                    .label("搜索应用、项目和设备")
                    .child(
                        div()
                            .ml_4()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("Ctrl K"),
                    )
                    .on_click(move |_, _, _| {
                        let _ = quick.send(DesktopEvent::ToggleQuickLauncher);
                    }),
            );
        let cards = h_flex()
            .items_start()
            .gap_4()
            .w_full()
            .when(self.narrow_window, |r| r.flex_col())
            .child(self.home_launch(cx).when(!self.narrow_window, |v| v.flex_1()))
            .child(self.home_status(cx).when(!self.narrow_window, |v| v.w(px(330.))));
        v_flex()
            .w_full()
            .min_w_0()
            .gap_4()
            .child(heading)
            .child(self.home_link(cx))
            .child(cards)
    }
    fn home_link(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.sync.snapshot;
        let pending = !s.pending.is_empty();
        let connected = s.ready() && !s.sessions.is_empty();
        let (title, line, cta) = if pending {
            (
                "确认配对请求".to_owned(),
                "请在两台电脑上核对比较码。".into(),
                "查看请求",
            )
        } else if s.paused() {
            (
                "跨设备共享已暂停".into(),
                "信任关系和屏幕布局已保留。".into(),
                "查看设备",
            )
        } else if connected {
            (
                format!("已连接 {} 台电脑", s.sessions.len()),
                s.sessions
                    .iter()
                    .map(|p| p.device_name.as_str())
                    .collect::<Vec<_>>()
                    .join("   /   "),
                "发送文件",
            )
        } else if s.ready() {
            (
                "等待其他设备连接".into(),
                "在另一台电脑启动 FreeSync，确认配对后即可协作。".into(),
                "查找设备",
            )
        } else if self.sync.fault.is_some() {
            (
                "暂时无法连接协同服务".into(),
                "检查后台状态后，可重新连接。".into(),
                "查看详情",
            )
        } else {
            (
                "连接另一台电脑".into(),
                "在 Windows 和 Mac 之间共享键鼠、剪贴板和文件。".into(),
                "设置跨设备协同",
            )
        };
        let primary = Button::new("home-connect")
            .small()
            .h(px(35.))
            .label(cta)
            .icon(IconName::ArrowRight)
            .bg(rgb(0x91ecdb))
            .text_color(rgb(0x0b3240))
            .on_click(cx.listener(move |app, _, _, cx| {
                if connected && !pending {
                    app.start_send(None, cx)
                } else {
                    app.show_devices(cx)
                }
            }));
        row()
            .rounded_xl()
            .px_6()
            .py_5()
            .bg(rgb(0x142d50))
            .text_color(rgb(0xf6fbff))
            .overflow_hidden()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_2()
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .font_semibold()
                            .text_color(rgb(0x91ecdb))
                            .child(Icon::new(IconName::Network).small())
                            .child("FREESYNC"),
                    )
                    .child(div().text_xl().font_bold().child(title))
                    .child(div().text_sm().truncate().text_color(rgb(0xc7d8f2)).child(line))
                    .child(
                        h_flex()
                            .pt_1()
                            .gap_2()
                            .child(primary)
                            .when(connected && !pending, |r| {
                                r.child(
                                    Button::new("home-pause")
                                        .small()
                                        .ghost()
                                        .text_color(rgb(0xe8f0ff))
                                        .label("暂停共享")
                                        .on_click(cx.listener(|app, _, _, cx| app.tray_share(true, cx))),
                                )
                            }),
                    ),
            )
            .when(!self.narrow_window, |r| {
                r.child(div().px_5().child(screens_art()))
            })
    }
    fn launch_label(&self, key: &str) -> Option<(String, &'static str, IconName)> {
        let snap = &self.snapshot;
        if let Some(id) = key.strip_prefix("drydock:") {
            snap.state.installed.get(id)?;
            let name = snap.manifests.get(id).map(|m| m.name()).unwrap_or(id);
            Some((name.to_owned(), "我的应用", IconName::LayoutDashboard))
        } else if let Some(id) = key.strip_prefix("unityproj:") {
            snap.config
                .unity_projects
                .iter()
                .find(|p| p.id == id)
                .map(|p| (p.name.clone(), "Unity 项目", IconName::Cpu))
        } else if let Some(id) = key.strip_prefix("custom:") {
            snap.config
                .custom_apps
                .iter()
                .find(|a| a.id == id)
                .map(|a| (a.name.clone(), "本机应用", IconName::SquareTerminal))
        } else {
            snap.start_menu_apps
                .iter()
                .find(|a| a.id == key && !snap.config.hidden_start_menu_ids.contains(&a.id))
                .map(|a| (a.name.clone(), "开始菜单", IconName::Folder))
        }
    }
    fn home_launch(&self, cx: &mut Context<Self>) -> Div {
        let pinned = &self.snapshot.config.pinned_quick_keys;
        let mut history = self
            .snapshot
            .state
            .launch_history
            .iter()
            .filter(|(key, _)| !pinned.contains(key))
            .collect::<Vec<_>>();
        history.sort_by_key(|(_, h)| std::cmp::Reverse(h.last_launched_at));
        let mut items = pinned
            .iter()
            .chain(history.into_iter().map(|(k, _)| k))
            .filter_map(|k| self.launch_label(k).map(|info| (k, info)))
            .take(5)
            .peekable();
        let mut panel = design::surface(cx).gap_2().child(
            row()
                .justify_between()
                .child(div().font_semibold().child(if items.peek().is_some() {
                    "置顶与最近使用"
                } else {
                    "快速开始"
                }))
                .child(
                    Button::new("all-apps")
                        .small()
                        .ghost()
                        .label("我的应用")
                        .icon(IconName::ChevronRight)
                        .on_click(cx.listener(|app, _, _, cx| app.navigate(NavTab::Installed, cx))),
                ),
        );

        let mut any = false;
        for (i, (key, (name, label, icon))) in items.enumerate() {
            any = true;
            let key = key.clone();
            let star = pinned.contains(&key);
            panel = panel.child(
                row()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .pt_2()
                    .child(Icon::new(icon).large().text_color(cx.theme().primary))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().text_sm().font_semibold().truncate().child(name))
                            .child(design::section_label(label, cx)),
                    )
                    .when(star, |r| {
                        r.child(
                            Icon::new(IconName::StarFill)
                                .small()
                                .text_color(cx.theme().warning),
                        )
                    })
                    .child(
                        Button::new(SharedString::from(format!("continue-{i}")))
                            .small()
                            .ghost()
                            .label("打开")
                            .icon(IconName::Play)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(id) = key.strip_prefix("drydock:") {
                                    app.trigger_launch(id.to_owned(), cx);
                                    return;
                                }
                                let _ = app.desktop_tx.send(DesktopEvent::LaunchApp(key.clone()));
                            })),
                    ),
            )
        }
        if !any {
            for (i, (title, desc, icon, tab)) in [
                (
                    "本机应用",
                    "启动已安装的工具，或添加常用程序",
                    IconName::HardDrive,
                    NavTab::LocalApps,
                ),
                (
                    "Unity 项目",
                    "导入项目，匹配本机编辑器",
                    IconName::Cpu,
                    NavTab::UnityProjects,
                ),
                (
                    "发现应用",
                    "从分发仓库安装和更新应用",
                    IconName::Globe,
                    NavTab::Store,
                ),
            ]
            .into_iter()
            .enumerate()
            {
                panel = panel.child(
                    row()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .py_3()
                        .child(
                            h_flex()
                                .size(px(40.))
                                .items_center()
                                .justify_center()
                                .rounded_lg()
                                .bg(cx.theme().accent)
                                .child(Icon::new(icon).large().text_color(cx.theme().primary)),
                        )
                        .child(
                            v_flex()
                                .min_w_0()
                                .flex_1()
                                .gap_1()
                                .child(div().font_semibold().child(title))
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(desc),
                                ),
                        )
                        .child(
                            Button::new(SharedString::from(format!("intro-{i}")))
                                .small()
                                .outline()
                                .label("打开")
                                .icon(IconName::ArrowRight)
                                .on_click(cx.listener(move |app, _, _, cx| app.navigate(tab, cx))),
                        ),
                )
            }
        }
        panel
    }
    fn home_status(&self, cx: &mut Context<Self>) -> Div {
        let active = self
            .snapshot
            .tasks
            .iter()
            .filter(|t| !t.phase.is_terminal())
            .count()
            + self.sync.active_count();
        let issues = self
            .snapshot
            .tasks
            .iter()
            .filter(|t| matches!(t.phase, TaskPhase::Failed | TaskPhase::Cancelled))
            .count()
            + self.sync.issue_count();
        let updates = self
            .snapshot
            .state
            .installed
            .keys()
            .filter(|id| self.snapshot.app_has_update(id))
            .count();
        let mut activity = design::surface(cx)
            .gap_3()
            .child(div().font_semibold().child("工作动态"));
        for (id, icon, title, value, tab) in [
            (
                "current-work",
                IconName::CircleCheck,
                "任务中心",
                if issues > 0 {
                    format!("{issues} 项待处理")
                } else {
                    format!("{active} 项进行中")
                },
                NavTab::Tasks,
            ),
            (
                "current-updates",
                IconName::RefreshCw,
                "应用更新",
                format!("{updates} 个可更新"),
                NavTab::Installed,
            ),
            (
                "current-clipboard",
                IconName::Copy,
                "共享剪贴板",
                format!("{} 条预览", self.sync.snapshot.clipboard.len()),
                NavTab::Clipboard,
            ),
            (
                "current-files",
                IconName::ArrowUp,
                "文件传输",
                format!("{} 项进行中", self.sync.active_count()),
                NavTab::Transfers,
            ),
        ] {
            activity = activity.child(
                Button::new(id)
                    .ghost()
                    .w_full()
                    .h(px(44.))
                    .justify_start()
                    .child(
                        row()
                            .child(Icon::new(icon).text_color(cx.theme().muted_foreground))
                            .child(div().text_sm().child(title))
                            .child(div().flex_1())
                            .child(design::section_label(value, cx))
                            .child(Icon::new(IconName::ChevronRight).small()),
                    )
                    .on_click(cx.listener(move |app, _, window, cx| {
                        if tab == NavTab::Installed {
                            app.reset_installed_filters(window, cx);
                            if updates > 0 {
                                app.installed_filter = super::InstalledFilter::Updates;
                            }
                        }
                        app.navigate(tab, cx);
                    })),
            )
        }
        activity
    }
}
fn row() -> Div {
    h_flex().w_full().min_w_0().gap_3().items_center()
}
