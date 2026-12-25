//! Native collaboration pages, also shared by the dashboard and task inbox.
use super::{
    ActiveTheme, AppContext, Button, ButtonVariants, Context, Disableable, DrydockApp, FluentBuilder, Icon,
    IconName, Input, InteractiveElement, IntoElement, NavTab, ParentElement, Progress, Render, SharedString,
    Sizable, Styled, StyledExt, TaskFilter, Window, div, format_bytes, h_flex, open_folder_in_file_manager,
    px, v_flex,
};
use crate::{
    design,
    sync_bridge::{self, Action, Side, manual_device, position},
};
use freesync_ipc::{ClipboardOfferKind, DiscoveredDevice, TransferDirection, TransferInfo, TransferState};
use freesync_ipc::{DisplayPlan, MonitorInfo, SessionInfo};
use gpui_kit::{Div, StatefulInteractiveElement, gpui::ExternalPaths};

pub(super) fn transfer_group(t: &TransferInfo) -> TaskFilter {
    match t.state {
        TransferState::Failed | TransferState::Cancelled => TaskFilter::Issues,
        TransferState::Completed | TransferState::Ready => TaskFilter::Done,
        _ => TaskFilter::Active,
    }
}
fn caption(text: impl Into<String>, cx: &gpui_kit::App) -> Div {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}
fn monitor(tint: gpui_kit::Hsla) -> Div {
    v_flex()
        .items_center()
        .child(
            div()
                .w(px(22.))
                .h(px(15.))
                .border_2()
                .rounded(px(3.))
                .border_color(tint),
        )
        .child(div().w(px(2.)).h(px(3.)).bg(tint))
        .child(div().w(px(10.)).h(px(2.)).rounded_full().bg(tint))
}
fn peer_icon(online: bool, cx: &gpui_kit::App) -> Div {
    let tint = if online {
        cx.theme().success
    } else {
        cx.theme().primary
    };
    h_flex()
        .size(px(42.))
        .items_center()
        .justify_center()
        .rounded_lg()
        .flex_shrink_0()
        .bg(design::wash(tint, 0.10))
        .child(monitor(tint))
}
fn text_line(title: impl Into<String>, sub: impl Into<String>, cx: &gpui_kit::App) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap_1()
        .child(div().truncate().font_semibold().child(title.into()))
        .child(caption(sub, cx).truncate())
}
fn row() -> Div {
    h_flex().items_center().w_full().min_w_0().gap_3()
}
fn button(id: impl Into<String>, label: impl Into<String>) -> Button {
    Button::new(SharedString::from(id.into()))
        .small()
        .outline()
        .label(label.into())
}
fn action(
    id: impl Into<String>,
    label: impl Into<String>,
    cmd: Action,
    cx: &mut Context<DrydockApp>,
) -> Button {
    button(id, label).on_click(cx.listener(move |app, _, _, cx| app.sync_action(cmd.clone(), cx)))
}
fn brief_names(files: &[freesync_ipc::ClipboardFilePreview]) -> String {
    let names = files
        .iter()
        .take(3)
        .map(|f| f.name.as_str())
        .collect::<Vec<_>>()
        .join("、");
    let size = files.iter().fold(0u64, |total, f| total.saturating_add(f.size));
    format!("{names}  ·  {} 个文件  ·  {}", files.len(), format_bytes(size))
}

fn display_label(m: &MonitorInfo) -> String {
    let number = m.id.strip_prefix("DISPLAY").unwrap_or(&m.id);
    format!("屏幕 {number}{}", if m.primary { " · 主屏" } else { "" })
}

fn monitor_preview(name: &str, plan: &DisplayPlan, screens: &[MonitorInfo], cx: &gpui_kit::App) -> Div {
    let group = |side: Side| {
        let vertical = matches!(side, Side::Left | Side::Right);
        let mut slot = if vertical {
            v_flex().w(px(146.))
        } else {
            h_flex().flex_wrap().justify_center()
        };
        for route in plan
            .routes
            .iter()
            .filter(|r| sync_bridge::monitor_side(plan, &r.monitor) == side)
        {
            if let Some(screen) = screens.iter().find(|m| m.id == route.monitor) {
                slot = slot.child(
                    v_flex()
                        .items_center()
                        .justify_center()
                        .w(px(146.))
                        .py_2()
                        .gap_1()
                        .rounded_md()
                        .border_1()
                        .border_color(cx.theme().primary)
                        .bg(cx.theme().accent)
                        .text_color(cx.theme().accent_foreground)
                        .text_sm()
                        .child(display_label(screen))
                        .child(
                            div()
                                .text_xs()
                                .child(format!("{} × {}", screen.width, screen.height)),
                        ),
                );
            }
        }
        slot.gap_1()
    };
    v_flex()
        .items_center()
        .justify_center()
        .rounded_lg()
        .bg(cx.theme().background)
        .gap_2()
        .py_3()
        .child(group(Side::Above))
        .child(
            h_flex()
                .gap_2()
                .items_center()
                .child(group(Side::Left))
                .child(
                    v_flex()
                        .w(px(154.))
                        .min_h(px(84.))
                        .px_2()
                        .gap_1()
                        .items_center()
                        .justify_center()
                        .rounded_lg()
                        .bg(cx.theme().primary)
                        .text_color(cx.theme().primary_foreground)
                        .child(monitor(cx.theme().primary_foreground))
                        .child(div().text_sm().font_semibold().truncate().child(name.to_owned()))
                        .child(div().text_xs().child("主控电脑")),
                )
                .child(group(Side::Right)),
        )
        .child(group(Side::Below))
}

impl DrydockApp {
    pub(super) fn sync_feedback(&self, cx: &mut Context<Self>) -> Div {
        let mut area = v_flex().gap_2();
        if let Some(fault) = &self.sync.fault {
            area = area.child(
                div()
                    .rounded_lg()
                    .p_3()
                    .text_sm()
                    .bg(design::wash(cx.theme().danger, 0.09))
                    .text_color(cx.theme().danger)
                    .child(fault.clone()),
            );
        }
        if let Some((success, text)) = &self.sync.feedback {
            let tint = if *success {
                cx.theme().success
            } else {
                cx.theme().danger
            };
            area = area.child(
                row()
                    .p_2()
                    .px_3()
                    .rounded_lg()
                    .bg(design::wash(tint, 0.08))
                    .text_color(tint)
                    .child(
                        Icon::new(if *success {
                            IconName::CircleCheck
                        } else {
                            IconName::CircleAlert
                        })
                        .small(),
                    )
                    .child(div().flex_1().min_w_0().text_sm().child(text.clone()))
                    .child(
                        Button::new("dismiss-sync")
                            .ghost()
                            .small()
                            .icon(IconName::Close)
                            .accessibility_label("关闭提示")
                            .on_click(cx.listener(|app, _, _, cx| {
                                app.sync.feedback = None;
                                cx.notify()
                            })),
                    ),
            );
        }
        area
    }

    pub(super) fn render_collaboration(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.sync.snapshot;
        let (title, help) = match self.active_tab {
            NavTab::Screens => ("屏幕布局", "先选用哪台电脑控制，再按桌面上的实际位置安排显示器。"),
            NavTab::Clipboard => ("共享剪贴板", "在另一台电脑复制，在目标应用粘贴。内容会按需获取。"),
            NavTab::Transfers => ("文件传输", "选择一台已连接的电脑，核对文件和接收方后发送。"),
            _ => (
                "我的设备",
                "通过局域网连接 Windows 与 Mac，共用键鼠、剪贴板和文件。",
            ),
        };
        let mut page = v_flex().w_full().min_w_0().gap_4().child(
            row()
                .justify_between()
                .flex_wrap()
                .child(design::heading(title, help, cx))
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .when(s.runtime.is_some(), |bar| {
                            bar.child(design::badge(
                                self.sync.summary(),
                                if s.paused() {
                                    cx.theme().warning
                                } else {
                                    cx.theme().success
                                },
                                cx,
                            ))
                            .child(
                                action(
                                    "toggle-sync",
                                    if self.sync.pausing() {
                                        "正在暂停…"
                                    } else if s.paused() {
                                        "恢复共享"
                                    } else {
                                        "暂停共享"
                                    },
                                    Action::Pause(!s.paused()),
                                    cx,
                                )
                                .disabled(self.sync.pausing() || (s.paused() && self.sync.busy()))
                                .when(s.paused(), |b| b.primary()),
                            )
                        })
                        .child(
                            Button::new("sync-refresh")
                                .small()
                                .ghost()
                                .icon(IconName::RefreshCw)
                                .tooltip("刷新协同状态    F5")
                                .loading(self.sync.busy())
                                .disabled(self.sync.busy() || self.sync.preview())
                                .on_click(cx.listener(|app, _, _, cx| app.sync_action(Action::Refresh, cx))),
                        ),
                ),
        );
        if self.sync.feedback.is_some() || self.sync.fault.is_some() {
            page = page.child(self.sync_feedback(cx))
        }
        if s.runtime.is_none() {
            if self.active_tab == NavTab::Devices {
                return page.child(self.start_panel(cx));
            }
            page = page.child(
                row()
                    .rounded_lg()
                    .px_4()
                    .py_3()
                    .bg(cx.theme().accent)
                    .child(Icon::new(IconName::Network).text_color(cx.theme().primary))
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .child("共享服务未启动。请先在「我的设备」中连接另一台电脑。"),
                    )
                    .child(
                        button("open-assistant", "设置协同")
                            .primary()
                            .on_click(cx.listener(|app, _, _, cx| app.show_devices(cx))),
                    ),
            );
        }
        if s.paused() {
            page =
                page.child(
                    row()
                        .p_3()
                        .bg(design::wash(cx.theme().warning, 0.09))
                        .rounded_lg()
                        .child(Icon::new(IconName::Info).text_color(cx.theme().warning))
                        .child(div().flex_1().text_sm().child(
                            "连接已断开，设备信任和屏幕布局已保留。恢复共享后将重新连接受信任的设备。",
                        )),
                );
        }
        match self.active_tab {
            NavTab::Transfers => page.child(self.files_page(cx)),
            NavTab::Clipboard => page.child(self.clipboard_page(cx)),
            NavTab::Screens => page.child(self.screens_page(cx)),
            NavTab::Devices if s.runtime.is_some() => page.child(self.devices_page(cx)),
            _ => page,
        }
    }

    fn start_panel(&self, cx: &mut Context<Self>) -> Div {
        let mut steps = v_flex().gap_4().flex_1().min_w_0();
        for (i, (title, detail)) in [
            (
                "在两台电脑上打开共享",
                "Windows 使用 Drydock，Mac 打开 FreeSync。",
            ),
            ("确认是你的设备", "在两端核对比较码，一致时再同意配对。"),
            ("摆放屏幕", "设置每块屏幕的方向，越过相应边缘就能切换。"),
        ]
        .into_iter()
        .enumerate()
        {
            steps = steps.child(
                h_flex()
                    .gap_3()
                    .items_start()
                    .child(
                        h_flex()
                            .size(px(28.))
                            .flex_shrink_0()
                            .rounded_full()
                            .justify_center()
                            .items_center()
                            .bg(cx.theme().accent)
                            .text_color(cx.theme().accent_foreground)
                            .text_sm()
                            .font_semibold()
                            .child((i + 1).to_string()),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .child(div().font_semibold().child(title))
                            .child(caption(detail, cx)),
                    ),
            );
        }
        design::surface(cx).p_6().gap_5()
            .child(h_flex().w_full().items_center().gap_6().when(self.narrow_window,|r|r.flex_col().items_start())
                .child(v_flex().gap_3().min_w_0().when(!self.narrow_window,|v|v.flex_1())
                    .child(design::section_label("FREESYNC    /    设备连接",cx))
                    .child(div().text_xl().font_bold().child("一套键鼠，多台电脑"))
                    .child(caption("启动后会在局域网发现设备。已配对的电脑会按现有偏好重连。关闭窗口后，后台仍可继续共享。",cx))
                    .child(h_flex().pt_1().child(action("sync-start",if self.sync.preview(){"预览中已隔离后台"}else if self.sync.busy(){"正在连接…"}else{"启动协同服务"},Action::Start,cx)
                        .primary().icon(IconName::Network).h(px(38.)).disabled(self.sync.busy()||self.sync.preview()))))
                .child(steps))
            .child(div().pt_3().border_t_1().border_color(cx.theme().border)
                .child(caption("需要停止共享时，请从托盘选择「暂停共享」。按 Ctrl + Alt + Esc 可立即收回键鼠。",cx)))
    }

    fn devices_page(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.sync.snapshot;
        let mut panel = v_flex().gap_4().w_full();
        for (i, p) in s.pending.iter().enumerate() {
            panel = panel.child(
                design::surface(cx)
                    .border_color(cx.theme().primary)
                    .child(
                        row()
                            .child(peer_icon(false, cx))
                            .child(text_line(
                                format!("与 {} 配对", p.device_name),
                                "只在两台设备显示相同比较码时确认",
                                cx,
                            ))
                            .child(
                                div()
                                    .text_2xl()
                                    .font_bold()
                                    .text_color(cx.theme().primary)
                                    .child(p.comparison_code.clone()),
                            ),
                    )
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                action(
                                    format!("decline-{i}"),
                                    "拒绝",
                                    Action::Decide(p.session_id.clone(), false),
                                    cx,
                                )
                                .disabled(self.sync.busy()),
                            )
                            .child(
                                action(
                                    format!("accept-{i}"),
                                    "比较码一致，同意配对",
                                    Action::Decide(p.session_id.clone(), true),
                                    cx,
                                )
                                .primary()
                                .disabled(self.sync.busy() || !s.ready()),
                            ),
                    ),
            )
        }
        if let Some(r) = &s.runtime {
            let mut local = design::surface(cx).child(
                row()
                    .child(peer_icon(true, cx))
                    .child(text_line(
                        &s.local_name,
                        format!("本机  ·  {}  ·  FreeSync {}", r.platform, r.version),
                        cx,
                    ))
                    .child(
                        button(
                            "show-runtime",
                            if self.sync.diagnostics {
                                "收起详情"
                            } else {
                                "连接详情"
                            },
                        )
                        .on_click(cx.listener(|app, _, _, cx| {
                            app.sync.diagnostics = !app.sync.diagnostics;
                            cx.notify()
                        })),
                    ),
            );
            if self.sync.diagnostics {
                local = local.child(caption(
                    format!(
                        "本机标识  {}   ·   配对端口  {}   ·   连接端口  {}",
                        s.local_id, r.pairing_port, r.session_port
                    ),
                    cx,
                ));
                for (name, info) in [("键鼠监听", &r.input_capture), ("粘贴监听", &r.paste_capture)] {
                    local = local.child(
                        row()
                            .child(design::badge(
                                name,
                                if info.ready {
                                    cx.theme().success
                                } else {
                                    cx.theme().warning
                                },
                                cx,
                            ))
                            .child(caption(&info.message, cx).flex_1().min_w_0()),
                    );
                }
                let logs = std::path::PathBuf::from(&r.log_directory);
                local = local.child(
                    h_flex().child(
                        button("open-sync-log", "打开协同日志")
                            .icon(IconName::FolderOpen)
                            .on_click(move |_, _, _| open_folder_in_file_manager(&logs)),
                    ),
                );
            }
            panel = panel.child(local)
        }
        let mut list = design::surface(cx).gap_2().child(
            row()
                .justify_between()
                .child(
                    div()
                        .font_semibold()
                        .child(format!("已知和附近的设备   {}", s.devices.len())),
                )
                .child(
                    button(
                        "manual-sync",
                        if self.sync.manual {
                            "收起"
                        } else {
                            "手动添加"
                        },
                    )
                    .icon(IconName::Plus)
                    .disabled(!s.ready())
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.sync.manual = !app.sync.manual;
                        cx.notify()
                    })),
                ),
        );
        if self.sync.manual && s.ready() {
            list = list.child(self.manual_form(cx))
        }
        if s.devices.is_empty() {
            list = list.child(design::empty(
                IconName::Network,
                "暂未发现其他电脑",
                "请让两台电脑接入同一局域网并启动协同服务，或使用对方的 IP 地址手动添加。",
                cx,
            ))
        }
        for (i, d) in s.devices.iter().enumerate() {
            list = list.child(self.device_row(i, d, cx))
        }
        panel.child(list).child(caption(
            "关闭 Drydock 后后台仍可共享。使用托盘暂停共享，或按 Ctrl + Alt + Esc 收回本机键鼠。",
            cx,
        ))
    }
    fn manual_form(&self, cx: &mut Context<Self>) -> Div {
        let field = |label: &str, state: &super::Entity<super::InputState>| {
            v_flex()
                .gap_1()
                .child(design::section_label(label, cx))
                .child(Input::new(state))
        };
        let form = h_flex()
            .gap_2()
            .items_end()
            .flex_wrap()
            .child(field("对方 IP 地址", &self.sync.ip).flex_1().min_w(px(180.)))
            .child(field("配对端口", &self.sync.pairing_port).w(px(100.)))
            .child(field("连接端口", &self.sync.session_port).w(px(100.)));
        form.child(
            button("manual-add", "添加设备")
                .primary()
                .disabled(self.sync.busy())
                .on_click(cx.listener(|app, _, _, cx| {
                    match manual_device(
                        &app.sync.ip.read(cx).value(),
                        &app.sync.pairing_port.read(cx).value(),
                        &app.sync.session_port.read(cx).value(),
                    ) {
                        Ok(cmd) => app.sync_action(cmd, cx),
                        Err(message) => {
                            app.sync.feedback = Some((false, message));
                            cx.notify()
                        }
                    }
                })),
        )
    }
    fn device_row(&self, i: usize, d: &DiscoveredDevice, cx: &mut Context<Self>) -> Div {
        let s = &self.sync.snapshot;
        let session = s.sessions.iter().find(|p| p.device_id == d.device_id);
        let (label, tint) = if session.is_some() {
            ("已连接", cx.theme().success)
        } else if d.trusted {
            ("已信任", cx.theme().primary)
        } else {
            ("待配对", cx.theme().muted_foreground)
        };
        let mut controls = h_flex().gap_2().items_center().flex_wrap();
        let id = d.device_id.clone();
        if self.sync.confirm_revoke.as_ref() == Some(&id) {
            controls = controls
                .child(caption("此设备将断开，重新连接需配对。", cx))
                .child(
                    button(format!("keep-{i}"), "取消").on_click(cx.listener(|app, _, _, cx| {
                        app.sync.confirm_revoke = None;
                        cx.notify()
                    })),
                )
                .child(
                    action(format!("revoke-{i}"), "确认撤销", Action::Revoke(id), cx)
                        .danger()
                        .disabled(self.sync.busy()),
                )
        } else {
            if d.trusted {
                let key = id.clone();
                controls = controls.child(
                    button(format!("forget-{i}"), "撤销信任")
                        .ghost()
                        .disabled(self.sync.busy())
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.sync.confirm_revoke = Some(key.clone());
                            cx.notify()
                        })),
                )
            }
            if let Some(peer) = session {
                let key = peer.session_id.clone();
                controls = controls.child(
                    button(format!("share-{i}"), "发送文件")
                        .icon(IconName::ArrowUp)
                        .disabled(!s.ready())
                        .on_click(cx.listener(move |app, _, _, cx| app.start_send(Some(key.clone()), cx))),
                )
            } else if !d.addresses.is_empty() {
                let (verb, cmd) = if d.trusted {
                    ("连接", Action::Connect(id))
                } else {
                    ("请求配对", Action::Pair(id))
                };
                controls = controls.child(
                    action(format!("device-{i}"), verb, cmd, cx)
                        .primary()
                        .disabled(!s.ready() || self.sync.busy()),
                )
            }
        }
        row()
            .py_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .flex_wrap()
            .child(peer_icon(session.is_some(), cx))
            .child(
                text_line(
                    &d.device_name,
                    if d.addresses.is_empty() {
                        if session.is_some() {
                            "对方主动连接".to_owned()
                        } else {
                            "暂无地址，可手动添加 IP 或等待对方连接".to_owned()
                        }
                    } else {
                        d.addresses.join("   ")
                    },
                    cx,
                )
                .min_w(px(120.)),
            )
            .child(design::badge(label, tint, cx))
            .child(controls)
    }

    fn clipboard_page(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.sync.snapshot;
        let mut body = design::surface(cx).child(
            row()
                .justify_between()
                .child(div().font_semibold().child("来自其他设备"))
                .child(design::badge(
                    format!("{} 条预览", s.clipboard.len()),
                    cx.theme().primary,
                    cx,
                )),
        );
        if s.clipboard.is_empty() {
            body = body.child(design::empty(
                IconName::Copy,
                "暂无可获取的内容",
                "在已连接的设备上复制文本、图片或文件后，这里会显示预览。",
                cx,
            ))
        }
        for (i, offer) in s.clipboard.iter().enumerate() {
            let (kind, preview) = match &offer.kind {
                ClipboardOfferKind::Text { preview, length } => (
                    format!("文本  ·  {length} 字符"),
                    preview
                        .chars()
                        .take(200)
                        .collect::<String>()
                        .replace(['\n', '\r'], " "),
                ),
                ClipboardOfferKind::Image { mime_type, size } => (
                    "图片".into(),
                    format!("{mime_type}   ·   {}", format_bytes(*size)),
                ),
                ClipboardOfferKind::Files { files } => ("文件".into(), brief_names(files)),
            };
            body = body.child(
                row()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .pt_3()
                    .child(Icon::new(IconName::Copy).text_color(cx.theme().primary))
                    .child(text_line(
                        format!("{}   ·   {kind}", offer.device_name),
                        preview,
                        cx,
                    ))
                    .child(
                        action(
                            format!("paste-{i}"),
                            "获取到本机",
                            Action::Clipboard(offer.session_id.clone(), offer.offer_id.clone()),
                            cx,
                        )
                        .disabled(self.sync.busy() || !s.ready()),
                    ),
            )
        }
        v_flex().gap_3().child(body).child(caption(
            "就绪后按 Ctrl + V 粘贴。每批最多 128 个文件，混合选择会跳过文件夹。要共享文件夹请先压缩。",
            cx,
        ))
    }

    fn files_page(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.sync.snapshot;
        let disabled = self.sync.busy() || self.sync.choosing;
        let mut chooser = h_flex().gap_2().flex_wrap().items_center();
        if s.sessions.is_empty() && s.runtime.is_none() {
            chooser = chooser.child(caption("连接设备后，在这里指定接收方。", cx));
        } else if s.sessions.is_empty() {
            chooser = chooser.child(caption("没有可用的连接", cx)).child(
                button("select-device", "前往我的设备")
                    .ghost()
                    .icon(IconName::ArrowRight)
                    .on_click(cx.listener(|app, _, _, cx| app.show_devices(cx))),
            )
        }
        for (i, p) in s.sessions.iter().enumerate() {
            let id = p.session_id.clone();
            let selected = self.sync.recipient.as_deref() == Some(&id);
            chooser = chooser.child(
                button(format!("recipient-{i}"), p.device_name.clone())
                    .aria_selected(selected)
                    .icon(if selected {
                        IconName::Check
                    } else {
                        IconName::HardDrive
                    })
                    .when(selected, |b| b.primary())
                    .disabled(disabled || !s.ready())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.sync.recipient = Some(id.clone());
                        app.sync.feedback = None;
                        cx.notify()
                    })),
            )
        }
        let peer = self.sync.recipient.as_deref().and_then(|id| s.session(id));
        let file = self.sync.file.as_ref();
        let review = match (peer, file) {
            (Some(receiver), Some(path)) => format!(
                "将 {} 发送给 {}",
                path.file_name().unwrap_or_default().to_string_lossy(),
                receiver.device_name
            ),
            _ => "发送前请确认接收设备和文件".into(),
        };
        let mut page = v_flex().gap_4().child(
            design::surface(cx)
                .child(design::section_label("接收设备", cx))
                .child(chooser)
                .child(
                    row()
                        .id("file-drop")
                        .drag_over::<ExternalPaths>(|style, _, _, cx| style.bg(cx.theme().accent))
                        .on_drop(cx.listener(|app, paths: &ExternalPaths, _, cx| {
                            if app.sync.busy() || app.sync.choosing {
                                return;
                            }
                            match paths.paths() {
                                [file] => {
                                    app.sync.file = Some(file.clone());
                                    app.sync.feedback = None;
                                }
                                _ => {
                                    app.sync.feedback = Some((
                                        false,
                                        "一次只能发送一个文件。多个文件可以先打包，或使用共享剪贴板。".into(),
                                    ))
                                }
                            }
                            cx.notify();
                        }))
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .pt_4()
                        .child(Icon::new(IconName::Folder).large().text_color(cx.theme().primary))
                        .child(text_line(
                            file.and_then(|p| p.file_name())
                                .map(|f| f.to_string_lossy().into_owned())
                                .unwrap_or_else(|| "拖入或选择一个本机文件".into()),
                            file.map(|p| p.display().to_string())
                                .unwrap_or_else(|| "支持应用安装包、压缩包或其他单个文件".into()),
                            cx,
                        ))
                        .when(file.is_some(), |r| {
                            r.child(
                                Button::new("remove-file")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Close)
                                    .tooltip("取消选择")
                                    .disabled(disabled)
                                    .on_click(cx.listener(|app, _, _, cx| {
                                        app.sync.file = None;
                                        cx.notify()
                                    })),
                            )
                        })
                        .child(
                            button(
                                "file-picker",
                                if file.is_some() {
                                    "更换文件"
                                } else {
                                    "选择文件…"
                                },
                            )
                            .disabled(disabled)
                            .on_click(cx.listener(|app, _, _, cx| app.choose_send_file(None, cx))),
                        ),
                )
                .child(
                    row()
                        .justify_between()
                        .child(caption(review, cx).flex_1().min_w_0().truncate())
                        .child(
                            button("send-confirm", "确认发送")
                                .primary()
                                .icon(IconName::ArrowUp)
                                .h(px(36.))
                                .disabled(disabled || peer.is_none() || file.is_none())
                                .on_click(cx.listener(|app, _, _, cx| app.send_selected(cx))),
                        ),
                ),
        );
        if s.runtime.is_none() {
            return page;
        }
        if let Some(error) = &s.folder_error {
            page = page.child(caption(error, cx).text_color(cx.theme().warning));
        }
        let folder = s.folder.clone();
        page = page.child(
            row()
                .justify_between()
                .child(div().font_semibold().child("接收与传输记录"))
                .child(
                    button("received-folder", "打开接收目录")
                        .icon(IconName::FolderOpen)
                        .disabled(folder.as_os_str().is_empty())
                        .on_click(move |_, _, _| open_folder_in_file_manager(&folder)),
                ),
        );
        let mut receipts = s.receivable_files().peekable();
        let has_receipts = receipts.peek().is_some();
        for (i, offer) in receipts.enumerate() {
            page = page.child(
                design::surface(cx).child(
                    row()
                        .child(text_line(
                            format!("来自 {}", offer.device_name),
                            brief_names(&offer.files),
                            cx,
                        ))
                        .child(
                            action(
                                format!("get-file-{i}"),
                                "接收文件",
                                Action::Receive(offer.session_id.clone(), offer.offer_id.clone()),
                                cx,
                            )
                            .disabled(self.sync.busy() || !s.ready()),
                        ),
                ),
            )
        }
        if s.transfers.is_empty() && !has_receipts {
            page = page.child(
                design::surface(cx).child(caption("传输开始后，可以在这里和任务中心查看进度或取消。", cx)),
            );
        }
        let mut transfers = s.transfers.iter().collect::<Vec<_>>();
        transfers.sort_by_key(|t| !sync_bridge::active(t));
        for (i, t) in transfers.into_iter().enumerate() {
            page = page.child(self.transfer_row(i, t, cx))
        }
        page
    }

    pub(super) fn transfer_row(&self, i: usize, t: &TransferInfo, cx: &mut Context<Self>) -> Div {
        let outgoing = t.direction == TransferDirection::Outgoing;
        let state = match t.state {
            TransferState::Queued => "排队中",
            TransferState::Transferring => "传输中",
            TransferState::Preparing => "准备中",
            TransferState::Ready => "已就绪",
            TransferState::Completed if outgoing => "已发送",
            TransferState::Completed => "已接收",
            TransferState::Cancelled => "已取消",
            TransferState::Failed => "失败",
        };
        let tint = match transfer_group(t) {
            TaskFilter::Done => cx.theme().success,
            TaskFilter::Issues => cx.theme().warning,
            _ => cx.theme().primary,
        };
        let detail = if t.session_id == "local" {
            "本机剪贴板".to_owned()
        } else {
            format!(
                "{} {}   ·   {} / {}",
                if outgoing { "发送到" } else { "来自" },
                t.device_name,
                format_bytes(t.completed_bytes),
                format_bytes(t.total_bytes)
            )
        };
        let mut card = design::surface(cx).gap_2().child(
            row()
                .child(
                    Icon::new(if outgoing {
                        IconName::ArrowUp
                    } else {
                        IconName::ArrowDown
                    })
                    .text_color(tint),
                )
                .child(text_line(&t.name, detail, cx))
                .child(design::badge(state, tint, cx))
                .when(sync_bridge::active(t), |r| {
                    let task = t.clone();
                    r.child(
                        button(format!("cancel-transfer-{i}"), "取消")
                            .disabled(self.sync.busy())
                            .on_click(cx.listener(move |app, _, _, cx| app.cancel_transfer(&task, cx))),
                    )
                }),
        );
        if sync_bridge::active(t) {
            let percent =
                (100. * t.completed_bytes.min(t.total_bytes) as f64 / t.total_bytes.max(1) as f64) as f32;
            card = card.child(
                Progress::new(SharedString::from(format!("transfer-progress-{i}")))
                    .value(percent)
                    .loading(t.total_bytes == 0),
            )
        }
        if let Some(err) = &t.error {
            card = card.child(caption(err, cx).text_color(cx.theme().danger))
        }
        card
    }

    fn incoming_screens(&self, peer: &SessionInfo, index: usize, cx: &mut Context<Self>) -> Div {
        let s = &self.sync.snapshot;
        let id = &peer.device_id;
        let mut panel = design::surface(cx).child(row().flex_wrap().child(text_line(
            format!("从 {} 控制本机", peer.device_name),
            "以主控电脑的主屏为中心，安排这台 Windows 的显示器。",
            cx,
        )));
        let Some(catalog) = s.runtime.as_ref().and_then(|r| r.displays.as_ref()) else {
            return panel.child(caption("请重启新版 Windows 协同服务以设置多屏。", cx));
        };
        if !catalog.compatible.contains(id) {
            return panel.child(caption(
                "对方只支持主屏切换。请在主控端更新并重启 FreeSync 后台，再重新连接。",
                cx,
            ));
        }
        let screens = &catalog.monitors;
        if screens.is_empty() {
            return panel.child(caption("正在读取 Windows 显示器，请确认桌面处于活动状态。", cx));
        }
        let saved = catalog.plans.get(id);
        let plan = saved.cloned().unwrap_or(DisplayPlan {
            speed: 100,
            routes: vec![],
        });
        let disabled = self.sync.busy() || !s.ready();
        let command = |p| Action::Displays(id.clone(), Some(p));
        let prefix = format!("inbound-{index}");
        let mut toolbar = h_flex().gap_2().flex_wrap().items_center();
        if let [a, b] = screens.as_slice() {
            for (i, (label, left, right)) in [
                ("左右各一屏", Side::Left, Side::Right),
                ("左侧上下", Side::Left, Side::Left),
                ("右侧上下", Side::Right, Side::Right),
            ]
            .into_iter()
            .enumerate()
            {
                let next = sync_bridge::dual_plan(screens, plan.speed, left, right);
                let selected = plan == next;
                toolbar = toolbar.child(
                    action(format!("{prefix}-preset-{i}"), label, command(next), cx)
                        .aria_selected(selected)
                        .when(selected, |b| b.primary())
                        .disabled(disabled),
                );
            }
            toolbar = toolbar.child(
                action(
                    format!("{prefix}-swap"),
                    "交换两屏",
                    command(sync_bridge::swap_monitors(plan.clone(), &a.id, &b.id)),
                    cx,
                )
                .disabled(disabled || plan.routes.is_empty()),
            );
        }
        toolbar = toolbar.child(
            action(
                format!("{prefix}-reset"),
                "恢复单屏",
                Action::Displays(id.clone(), None),
                cx,
            )
            .disabled(disabled || saved.is_none()),
        );
        panel = panel.child(toolbar);
        if !plan.routes.is_empty() {
            panel = panel.child(monitor_preview(&peer.device_name, &plan, screens, cx));
        } else {
            panel = panel.child(caption(
                if saved.is_none() {
                    "当前沿用主控端的单屏布局。选一个预设，或为下方显示器指定方向。"
                } else {
                    "所有显示器入口已停用。选择方向即可重新启用。"
                },
                cx,
            ));
        }
        for (i, screen) in screens.iter().enumerate() {
            let side = sync_bridge::monitor_side(&plan, &screen.id);
            let mut options = h_flex().flex_wrap().gap_1();
            for (j, slot) in Side::ALL.into_iter().enumerate() {
                let next = sync_bridge::assign_monitor(plan.clone(), &screen.id, slot);
                let selected = saved.is_some() && side == slot;
                options = options.child(
                    action(
                        format!("{prefix}-monitor-{i}-{j}"),
                        slot.label(),
                        command(next),
                        cx,
                    )
                    .aria_selected(selected)
                    .when(selected, |b| b.primary())
                    .disabled(disabled || (saved.is_none() && slot == Side::Off)),
                );
            }
            panel = panel.child(
                row()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .flex_wrap()
                    .child(monitor(cx.theme().primary))
                    .child(
                        text_line(
                            display_label(screen),
                            format!(
                                "{} × {}  ·  坐标 {}, {}",
                                screen.width, screen.height, screen.x, screen.y
                            ),
                            cx,
                        )
                        .min_w(px(170.)),
                    )
                    .child(options),
            );
        }
        if plan
            .routes
            .iter()
            .any(|r| !screens.iter().any(|m| m.id == r.monitor))
        {
            panel = panel.child(caption(
                "已断开的显示器暂不接收输入。重新连接后会恢复原位置。",
                cx,
            ));
        }
        let mut speeds = h_flex().flex_wrap().gap_1();
        for (label, speed) in [
            ("精细 75%", 75),
            ("标准 100%", 100),
            ("快速 150%", 150),
            ("更快 200%", 200),
        ] {
            let next = DisplayPlan {
                speed,
                ..plan.clone()
            };
            let selected = speed == plan.speed;
            speeds = speeds.child(
                action(format!("{prefix}-speed-{speed}"), label, command(next), cx)
                    .aria_selected(selected)
                    .when(selected, |b| b.primary())
                    .disabled(disabled || plan.routes.is_empty()),
            );
        }
        let speed_hint = if plan.routes.is_empty() {
            "选择显示器方向后可调速。"
        } else {
            "慢移精确定位，快滑自动加速。"
        };
        panel
            .child(
                row().flex_wrap().pt_2().border_t_1().border_color(cx.theme().border)
                    .child(text_line("指针速度", speed_hint, cx).min_w(px(190.)))
                    .child(speeds),
            )
            .child(caption(
                "请先在主控端的 FreeSync 布局中启用本机。同侧两屏各占一半入口，可直接从一屏移到另一屏。Mac 按 Control + Option + Esc 收回键鼠。",
                cx,
            ))
    }

    fn screens_page(&self, cx: &mut Context<Self>) -> Div {
        let s = &self.sync.snapshot;
        let mut keys = s.sessions.iter().map(|p| p.device_id.clone()).collect::<Vec<_>>();
        for d in &s.layout.devices {
            if d.device_id != s.local_id && !keys.contains(&d.device_id) {
                keys.push(d.device_id.clone())
            }
        }
        let center = v_flex()
            .w(px(162.))
            .h(px(80.))
            .px_2()
            .gap_1()
            .justify_center()
            .items_center()
            .rounded_lg()
            .bg(cx.theme().primary)
            .text_color(cx.theme().primary_foreground)
            .child(monitor(cx.theme().primary_foreground))
            .child(
                div()
                    .text_sm()
                    .font_semibold()
                    .truncate()
                    .child(if s.local_name.is_empty() {
                        "这台电脑".into()
                    } else {
                        s.local_name.clone()
                    }),
            )
            .child(div().text_xs().child("本机主屏"));
        let map = v_flex()
            .items_center()
            .gap_2()
            .py_4()
            .rounded_lg()
            .bg(cx.theme().background)
            .child(self.screen_slot(Side::Above, cx))
            .child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(self.screen_slot(Side::Left, cx))
                    .child(center)
                    .child(self.screen_slot(Side::Right, cx)),
            )
            .child(self.screen_slot(Side::Below, cx));
        let mut panel = design::surface(cx)
            .child(
                row()
                    .justify_between()
                    .child(div().font_semibold().child("从本机控制其他电脑"))
                    .child(design::badge(
                        "Ctrl + Alt + Esc   收回键鼠",
                        cx.theme().primary,
                        cx,
                    )),
            )
            .child(map)
            .child(caption(
                if keys.is_empty() {
                    "连接电脑后，可设置本机移出方向，也可以让对方控制这台电脑的多块显示器。"
                } else {
                    "把下方设备拖到蓝色主屏周围，或直接选方向。位置自动保存，已占用的位置需先停用。"
                },
                cx,
            ));
        if keys.is_empty() && s.runtime.is_some() {
            panel = panel.child(
                h_flex().justify_center().child(
                    button("layout-pair", "连接另一台电脑")
                        .icon(IconName::Network)
                        .on_click(cx.listener(|app, _, _, cx| app.show_devices(cx))),
                ),
            )
        }
        for (i, id) in keys.into_iter().enumerate() {
            let online = s.ready() && s.sessions.iter().any(|p| p.device_id == id);
            let side = position(&s.layout, &s.local_id, &id);
            let name = s.name(&id);
            let mut options = h_flex().gap_1().items_center().flex_wrap();
            for (j, slot) in Side::ALL.iter().copied().enumerate() {
                options = options.child(
                    action(
                        format!("position-{i}-{j}"),
                        slot.label(),
                        Action::Place(id.clone(), slot),
                        cx,
                    )
                    .aria_selected(slot == side)
                    .when(slot == side, |b| b.primary())
                    .when(slot == side, |b| {
                        b.icon(IconName::Check)
                            .bg(cx.theme().accent)
                            .text_color(cx.theme().accent_foreground)
                    })
                    .disabled(self.sync.busy() || (!online && slot != Side::Off)),
                )
            }
            let drag = ScreenDrag {
                id,
                name: name.clone(),
            };
            let handle = h_flex()
                .id(SharedString::from(format!("peer-drag-{i}")))
                .flex_1()
                .min_w(px(135.))
                .gap_2()
                .items_center()
                .when(online, |h| {
                    h.cursor_pointer()
                        .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                })
                .child(peer_icon(online, cx))
                .child(text_line(
                    name,
                    if online {
                        "拖动调整位置"
                    } else {
                        "当前离线"
                    },
                    cx,
                ));
            panel = panel.child(
                row()
                    .pt_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .flex_wrap()
                    .child(handle)
                    .child(options),
            )
        }
        let mut page = v_flex().w_full().min_w_0().gap_4();
        for (i, peer) in s.sessions.iter().enumerate() {
            page = page.child(self.incoming_screens(peer, i, cx));
        }
        page.child(panel)
    }
    fn screen_slot(&self, side: Side, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.sync.snapshot;
        let occupant =
            s.layout.devices.iter().find(|d| {
                d.device_id != s.local_id && position(&s.layout, &s.local_id, &d.device_id) == side
            });
        let label = occupant
            .map(|d| s.name(&d.device_id))
            .unwrap_or_else(|| format!("+   {}", side.label()));
        let tone = if occupant.is_some() {
            cx.theme().primary
        } else {
            cx.theme().muted_foreground
        };
        v_flex()
            .id(SharedString::from(format!("drop-{}", side.label())))
            .w(px(154.))
            .h(px(74.))
            .px_2()
            .gap_1()
            .justify_center()
            .items_center()
            .rounded_lg()
            .border_1()
            .border_color(design::wash(tone, 0.45))
            .bg(design::wash(tone, 0.06))
            .text_color(tone)
            .text_sm()
            .when_some(
                occupant.filter(|d| s.ready() && s.sessions.iter().any(|peer| peer.device_id == d.device_id)),
                |slot, peer| {
                    slot.cursor_pointer().on_drag(
                        ScreenDrag {
                            id: peer.device_id.clone(),
                            name: label.clone(),
                        },
                        |drag, _, _, cx| cx.new(|_| drag.clone()),
                    )
                },
            )
            .drag_over::<ScreenDrag>(|style, _, _, cx| {
                style.bg(cx.theme().accent).border_color(cx.theme().primary)
            })
            .on_drop(cx.listener(move |app, drag: &ScreenDrag, _, cx| {
                app.sync_action(Action::Place(drag.id.clone(), side), cx)
            }))
            .when(occupant.is_some(), |d| d.child(monitor(tone)))
            .child(div().truncate().child(label))
    }
}
#[derive(Clone)]
struct ScreenDrag {
    id: String,
    name: String,
}
impl Render for ScreenDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .items_center()
            .gap_2()
            .rounded_lg()
            .p_3()
            .bg(cx.theme().primary)
            .text_color(cx.theme().primary_foreground)
            .child(monitor(cx.theme().primary_foreground))
            .child(self.name.clone())
    }
}
