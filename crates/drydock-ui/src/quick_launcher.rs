use std::sync::Arc;

use drydock_core::{Engine, QuickLaunchItem, QuickLaunchKind, build_quick_launch_items, search_quick_launch};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AppContext, Context, Entity, Focusable, Image, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, img,
    px, rgb,
};
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::mpsc::UnboundedSender;

use crate::format::{load_brand_icon, open_folder_in_file_manager};

/// Action sent back to the main window coordinator when Quick Launcher requests installing
/// an uninstalled catalog app.
#[derive(Debug, Clone)]
pub enum QuickLauncherCallback {
    OpenInstallInMain(String),
}

pub struct QuickLauncherView {
    engine: Arc<Engine>,
    tokio: TokioHandle,
    callback_tx: UnboundedSender<QuickLauncherCallback>,
    brand_icon: Arc<Image>,
    input: Entity<InputState>,
    all_items: Vec<QuickLaunchItem>,
    filtered: Vec<QuickLaunchItem>,
    selected_index: usize,
    _subscriptions: Vec<Subscription>,
}

impl QuickLauncherView {
    pub fn new(
        engine: Arc<Engine>,
        tokio: TokioHandle,
        callback_tx: UnboundedSender<QuickLauncherCallback>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("输入应用名、拼音全拼或首字母（Enter 启动 · Ctrl+Enter 目录 · Esc 关闭）")
        });

        let fh = input.read(cx).focus_handle(cx);
        window.focus(&fh, cx);

        let snap = engine.snapshot();
        let all_items = build_quick_launch_items(&snap, engine.layout());
        let filtered = search_quick_launch(&all_items, "", 9)
            .into_iter()
            .map(|(item, _)| item)
            .collect();

        let input_sub = cx.subscribe_in(&input, window, |this, state, ev, window, cx| match ev {
            InputEvent::Change => {
                let q = state.read(cx).value().to_string();
                this.filtered = search_quick_launch(&this.all_items, &q, 9)
                    .into_iter()
                    .map(|(item, _)| item)
                    .collect();
                this.selected_index = 0;
                cx.notify();
            }
            InputEvent::PressEnter { secondary, .. } => {
                this.activate_selected(*secondary, window);
            }
            _ => {}
        });

        // Auto-dismiss when clicking outside the Quick Launcher popup (Spotlight / PowerToys Run UX).
        let blur_sub = cx.observe_window_activation(window, |_, window, _| {
            if !window.is_window_active() {
                window.remove_window();
            }
        });

        Self {
            engine,
            tokio,
            callback_tx,
            brand_icon: load_brand_icon(),
            input,
            all_items,
            filtered,
            selected_index: 0,
            _subscriptions: vec![input_sub, blur_sub],
        }
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.filtered.is_empty() {
            return;
        }
        let len = self.filtered.len() as isize;
        let next = (self.selected_index as isize + delta).rem_euclid(len) as usize;
        self.selected_index = next;
        cx.notify();
    }

    fn activate_index(&self, idx: usize, open_folder_only: bool, window: &mut Window) {
        let Some(item) = self.filtered.get(idx).cloned() else {
            return;
        };

        if open_folder_only {
            if let Some(dir) = &item.open_dir_path {
                open_folder_in_file_manager(dir);
            }
            window.remove_window();
            return;
        }

        match item.kind {
            QuickLaunchKind::DrydockCatalog => {
                let _ = self
                    .callback_tx
                    .send(QuickLauncherCallback::OpenInstallInMain(item.app_id));
            }
            QuickLaunchKind::UnityProject
            | QuickLaunchKind::DrydockInstalled
            | QuickLaunchKind::CustomLocal
            | QuickLaunchKind::StartMenu => {
                let eng = Arc::clone(&self.engine);
                let key = item.key;
                self.tokio.spawn(async move {
                    if let Err(e) = eng.launch_quick_key(&key).await {
                        eng.set_notice(Some(format!("快速启动失败: {e}"))).await;
                    }
                });
            }
        }
        window.remove_window();
    }

    fn activate_selected(&self, open_folder_only: bool, window: &mut Window) {
        self.activate_index(self.selected_index, open_folder_only, window);
    }

    fn handle_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev.keystroke.key.as_str() {
            "escape" => {
                window.remove_window();
            }
            "up" => {
                self.move_selection(-1, cx);
            }
            "down" => {
                self.move_selection(1, cx);
            }
            "enter" => {
                self.activate_selected(ev.keystroke.modifiers.control, window);
            }
            _ => {}
        }
    }
}

impl Render for QuickLauncherView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = v_flex().w_full().gap_1();
        if self.filtered.is_empty() {
            rows = rows.child(
                div()
                    .w_full()
                    .py_8()
                    .text_center()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child("未找到匹配应用或 Unity 项目（支持中文、全拼、首字母）"),
            );
        } else {
            for (idx, item) in self.filtered.iter().enumerate() {
                let selected = idx == self.selected_index;
                let (badge_text, badge_color) = match item.kind {
                    QuickLaunchKind::UnityProject => (item.source_label.clone(), rgb(0x2563eb)),
                    QuickLaunchKind::DrydockInstalled => ("Drydock".to_owned(), rgb(0x10b981)),
                    QuickLaunchKind::CustomLocal => ("自定义".to_owned(), rgb(0x8b5cf6)),
                    QuickLaunchKind::StartMenu => ("开始菜单".to_owned(), rgb(0x38bdf8)),
                    QuickLaunchKind::DrydockCatalog => ("未安装".to_owned(), rgb(0xf59e0b)),
                };
                let action_hint = match item.kind {
                    QuickLaunchKind::DrydockCatalog => "Enter 前往安装",
                    QuickLaunchKind::UnityProject => "Enter 打开项目",
                    _ => "Enter 启动",
                };

                rows = rows.child(
                    h_flex()
                        .id(SharedString::from(format!("ql-row-{idx}")))
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .justify_between()
                        .items_center()
                        .gap_3()
                        .cursor_pointer()
                        .when(selected, |el| {
                            el.bg(cx.theme().accent).border_1().border_color(rgb(0x38bdf8))
                        })
                        .when(!selected, |el| el.border_1().border_color(cx.theme().secondary))
                        .on_click(cx.listener(move |this, _, window, _| {
                            this.activate_index(idx, false, window);
                        }))
                        .child(
                            v_flex()
                                .flex_1()
                                .gap(px(2.0))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .child(div().text_sm().font_semibold().child(item.name.clone()))
                                        .child(
                                            div()
                                                .px(px(6.0))
                                                .py(px(1.0))
                                                .rounded_full()
                                                .bg(badge_color)
                                                .text_xs()
                                                .text_color(rgb(0xffffff))
                                                .child(badge_text),
                                        )
                                        .when(item.pinned, |el| {
                                            el.child(
                                                div().text_xs().text_color(rgb(0xf59e0b)).child("★ 置顶"),
                                            )
                                        })
                                        .when(item.launch_count > 0, |el| {
                                            el.child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(format!("常用 ×{}", item.launch_count)),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(item.subtitle.clone()),
                                ),
                        )
                        .when(selected, |el| {
                            el.child(
                                div()
                                    .px_2()
                                    .py(px(2.0))
                                    .rounded_md()
                                    .bg(cx.theme().background)
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(action_hint),
                            )
                        }),
                );
            }
        }

        v_flex()
            .size_full()
            .p_3()
            .gap_3()
            .rounded_xl()
            .border_2()
            .border_color(rgb(0x38bdf8))
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .on_key_down(cx.listener(|this, ev, window, cx| {
                this.handle_key_down(ev, window, cx);
            }))
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .child(img(Arc::clone(&self.brand_icon)).size(px(28.0)).rounded_md())
                    .child(div().flex_1().child(Input::new(&self.input))),
            )
            .child(
                v_flex()
                    .id("ql-results")
                    .flex_1()
                    .w_full()
                    .overflow_y_scroll()
                    .child(rows),
            )
            .child(
                h_flex()
                    .w_full()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("↑↓ 选择 · Enter 启动 · Ctrl+Enter 打开目录 · Esc 关闭"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(format!("已索引 {} 个应用", self.all_items.len())),
                    ),
            )
    }
}
