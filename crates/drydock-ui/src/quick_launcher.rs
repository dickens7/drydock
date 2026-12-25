use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use drydock_core::{Engine, QuickLaunchItem, QuickLaunchKind, build_quick_launch_items, search_quick_launch};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::kbd::Kbd;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AppContext, Context, Entity, Focusable, Image, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, img, px,
};
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::mpsc::UnboundedSender;

use crate::app::apply_theme_preference;
use crate::format::{UiIconCache, load_brand_icon, open_folder_in_file_manager};

const MAX_QUICK_RESULTS: usize = 30;
#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    All,
    Ready,
    Projects,
    Catalog,
    Devices,
}

fn results(items: &[QuickLaunchItem], query: &str, scope: Scope) -> Vec<QuickLaunchItem> {
    let subset;
    let source = if scope == Scope::All {
        items
    } else {
        subset = items
            .iter()
            .filter(|item| match scope {
                Scope::All => true,
                Scope::Ready => matches!(
                    item.kind,
                    QuickLaunchKind::DrydockInstalled
                        | QuickLaunchKind::CustomLocal
                        | QuickLaunchKind::StartMenu
                ),
                Scope::Projects => matches!(item.kind, QuickLaunchKind::UnityProject),
                Scope::Devices => matches!(item.kind, QuickLaunchKind::Device),
                Scope::Catalog => matches!(item.kind, QuickLaunchKind::DrydockCatalog),
            })
            .cloned()
            .collect::<Vec<_>>();
        subset.as_slice()
    };
    search_quick_launch(source, query, MAX_QUICK_RESULTS)
        .into_iter()
        .map(|(item, _)| item)
        .collect()
}

/// Action sent back to the main window coordinator when Quick Launcher requests installing
/// an uninstalled catalog app.
#[derive(Debug, Clone)]
pub enum QuickLauncherCallback {
    OpenInstallInMain(String),
    SendToDevice(String),
}

pub struct QuickLauncherView {
    engine: Arc<Engine>,
    tokio: TokioHandle,
    callback_tx: UnboundedSender<QuickLauncherCallback>,
    icon_cache: Arc<UiIconCache>,
    file_icons: Arc<BTreeMap<PathBuf, Arc<Vec<u8>>>>,
    brand_icon: Arc<Image>,
    input: Entity<InputState>,
    scroll_handle: ScrollHandle,
    all_items: Vec<QuickLaunchItem>,
    filtered: Vec<QuickLaunchItem>,
    scope: Scope,
    selected_index: usize,
    was_active: bool,
    activated: bool,
    _subscriptions: Vec<Subscription>,
}

impl QuickLauncherView {
    pub fn new(
        engine: Arc<Engine>,
        tokio: TokioHandle,
        callback_tx: UnboundedSender<QuickLauncherCallback>,
        icon_cache: Arc<UiIconCache>,
        devices: Vec<QuickLaunchItem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let snap = engine.snapshot();
        apply_theme_preference(snap.config.ui.theme, window, cx);

        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索应用、项目、在线设备或拼音首字母"));

        let fh = input.read(cx).focus_handle(cx);
        window.focus(&fh, cx);

        let file_icons = Arc::clone(&snap.file_icons);
        let mut all_items = build_quick_launch_items(&snap, engine.layout());
        all_items.extend_from_slice(&devices);
        let filtered = results(&all_items, "", Scope::All);

        let input_sub = cx.subscribe_in(&input, window, |this, state, ev, window, cx| match ev {
            InputEvent::Change => {
                let q = state.read(cx).value().to_string();
                this.filtered = results(&this.all_items, &q, this.scope);
                this.selected_index = 0;
                this.scroll_handle.scroll_to_item(0);
                cx.notify();
            }
            InputEvent::PressEnter { secondary, .. } => {
                this.activate_selected(*secondary, window);
            }
            _ => {}
        });

        // Subscribe to background engine snapshots so newly warmed icons or scanned Start Menu
        // entries appear live even if `Alt+Space` was opened right after cold start.
        let mut snap_rx = engine.subscribe();
        let eng_sub = Arc::clone(&engine);
        cx.spawn(async move |this, cx| {
            while snap_rx.changed().await.is_ok() {
                let next_snap = snap_rx.borrow().clone();
                let mut next_items = build_quick_launch_items(&next_snap, eng_sub.layout());
                next_items.extend_from_slice(&devices);
                if this
                    .update(cx, |view, cx| {
                        let q = view.input.read(cx).value().to_string();
                        let selected_key = view
                            .filtered
                            .get(view.selected_index)
                            .map(|item| item.key.clone());
                        view.file_icons = Arc::clone(&next_snap.file_icons);
                        view.all_items = next_items;
                        view.filtered = results(&view.all_items, &q, view.scope);
                        view.selected_index = selected_key
                            .as_ref()
                            .and_then(|key| view.filtered.iter().position(|item| &item.key == key))
                            .unwrap_or_else(|| {
                                view.selected_index.min(view.filtered.len().saturating_sub(1))
                            });
                        view.scroll_handle.scroll_to_item(view.selected_index);
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        // Only auto-dismiss on blur AFTER the popup has actually been active at least once,
        // preventing premature close races during initial Win32 foreground activation.
        let initially_active = window.is_window_active();
        let blur_sub = cx.observe_window_activation(window, |this, window, _| {
            if window.is_window_active() {
                this.was_active = true;
            } else if this.was_active {
                window.remove_window();
            }
        });

        Self {
            engine,
            tokio,
            callback_tx,
            icon_cache,
            file_icons,
            brand_icon: load_brand_icon(),
            input,
            scroll_handle: ScrollHandle::default(),
            all_items,
            filtered,
            scope: Scope::All,
            selected_index: 0,
            was_active: initially_active,
            activated: false,
            _subscriptions: vec![input_sub, blur_sub],
        }
    }

    fn switch_scope(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<Self>) {
        self.scope = scope;
        let q = self.input.read(cx).value();
        self.filtered = results(&self.all_items, &q, scope);
        self.selected_index = 0;
        self.scroll_handle.scroll_to_item(0);
        window.focus(&self.input.read(cx).focus_handle(cx), cx);
        cx.notify();
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.filtered.is_empty() {
            return;
        }
        let len = self.filtered.len() as isize;
        let next = (self.selected_index as isize + delta).rem_euclid(len) as usize;
        self.selected_index = next;
        self.scroll_handle.scroll_to_item(next);
        cx.notify();
    }

    fn activate_index(&mut self, idx: usize, open_folder_only: bool, window: &mut Window) {
        if self.activated {
            return;
        }
        let Some(item) = self.filtered.get(idx).cloned() else {
            return;
        };
        if open_folder_only && item.open_dir_path.is_none() {
            return;
        }
        self.activated = true;

        if open_folder_only {
            if let Some(dir) = &item.open_dir_path {
                open_folder_in_file_manager(dir);
            }
            window.remove_window();
            return;
        }

        match item.kind {
            QuickLaunchKind::Device => {
                let _ = self
                    .callback_tx
                    .send(QuickLauncherCallback::SendToDevice(item.app_id));
            }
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

    fn activate_selected(&mut self, open_folder_only: bool, window: &mut Window) {
        self.activate_index(self.selected_index, open_folder_only, window);
    }

    fn handle_capture_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev.keystroke.key.as_str() {
            key @ ("1" | "2" | "3" | "4" | "5") if ev.keystroke.modifiers.control => {
                let scope = match key {
                    "2" => Scope::Ready,
                    "3" => Scope::Projects,
                    "4" => Scope::Catalog,
                    "5" => Scope::Devices,
                    _ => Scope::All,
                };
                self.switch_scope(scope, window, cx);
                cx.stop_propagation();
            }
            "escape" => {
                cx.stop_propagation();
                window.remove_window();
            }
            "up" => {
                cx.stop_propagation();
                self.move_selection(-1, cx);
            }
            "down" => {
                cx.stop_propagation();
                self.move_selection(1, cx);
            }
            "enter" if ev.keystroke.modifiers.control => {
                cx.stop_propagation();
                self.activate_selected(true, window);
            }
            _ => {}
        }
    }
}

impl Render for QuickLauncherView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut results_container = v_flex()
            .id("ql-results")
            .min_h_0()
            .flex_1()
            .w_full()
            .gap_1()
            .pr_1()
            .track_scroll(&self.scroll_handle);

        if self.filtered.is_empty() {
            results_container = results_container.child(
                v_flex()
                    .w_full()
                    .py_10()
                    .gap_2()
                    .items_center()
                    .child(
                        Icon::new(IconName::Search)
                            .large()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child("没有匹配的结果，试试其他关键词或切换到全部。"),
                    ),
            );
        } else {
            for (idx, item) in self.filtered.iter().enumerate() {
                let selected = idx == self.selected_index;
                let (icon_name, kind_tag) = match item.kind {
                    QuickLaunchKind::Device => (IconName::Network, Tag::success().xsmall().child("已连接")),
                    QuickLaunchKind::UnityProject => (
                        IconName::Cpu,
                        Tag::info().xsmall().outline().child(item.source_label.clone()),
                    ),
                    QuickLaunchKind::DrydockInstalled => (
                        IconName::LayoutDashboard,
                        Tag::success().xsmall().child("Drydock"),
                    ),
                    QuickLaunchKind::CustomLocal => (
                        IconName::SquareTerminal,
                        Tag::primary().xsmall().outline().child("自定义"),
                    ),
                    QuickLaunchKind::StartMenu => {
                        (IconName::Folder, Tag::secondary().xsmall().child("开始菜单"))
                    }
                    QuickLaunchKind::DrydockCatalog => {
                        (IconName::Plus, Tag::warning().xsmall().outline().child("未安装"))
                    }
                };
                let action_hint = match item.kind {
                    QuickLaunchKind::DrydockCatalog => "查看安装选项",
                    QuickLaunchKind::UnityProject => "打开项目",
                    QuickLaunchKind::Device => "发送文件…",
                    _ => "启动",
                };

                let native_icon = item
                    .icon_path
                    .as_deref()
                    .and_then(|p| self.icon_cache.get(p, &self.file_icons));

                results_container = results_container.child(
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
                            el.bg(cx.theme().accent)
                                .border_1()
                                .border_color(cx.theme().primary)
                        })
                        .when(!selected, |el| {
                            el.border_1()
                                .border_color(cx.theme().background)
                                .hover(|s| s.bg(cx.theme().secondary))
                        })
                        .on_click(cx.listener(move |this, _, window, _| {
                            this.activate_index(idx, false, window);
                        }))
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
                                        .map(|tile| match native_icon {
                                            Some(icon_img) => {
                                                tile.child(img(icon_img).size(px(22.0)).rounded_sm())
                                            }
                                            None => tile.child(Icon::new(icon_name).small()),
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
                                                    div()
                                                        .text_sm()
                                                        .font_semibold()
                                                        .truncate()
                                                        .child(item.name.clone()),
                                                )
                                                .child(kind_tag)
                                                .when(item.pinned, |el| {
                                                    el.child(Tag::warning().xsmall().outline().child("置顶"))
                                                })
                                                .when(item.launch_count > 0, |el| {
                                                    el.child(
                                                        div()
                                                            .text_xs()
                                                            .text_color(cx.theme().muted_foreground)
                                                            .child(format!("{} 次", item.launch_count)),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .truncate()
                                                .child(item.subtitle.clone()),
                                        ),
                                ),
                        )
                        .when(selected, |el| {
                            el.child(
                                h_flex()
                                    .flex_shrink_0()
                                    .gap_1()
                                    .items_center()
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child(action_hint),
                                    )
                                    .child(Kbd::label("Enter")),
                            )
                        }),
                );
            }
        }

        let mut scopes = crate::design::segment(cx);
        for (id, title, scope, tip) in [
            ("ql-all", "全部", Scope::All, "Ctrl+1"),
            ("ql-local", "可启动", Scope::Ready, "Ctrl+2"),
            ("ql-project", "Unity 项目", Scope::Projects, "Ctrl+3"),
            ("ql-store", "待安装", Scope::Catalog, "Ctrl+4"),
            ("ql-devices", "设备", Scope::Devices, "Ctrl+5"),
        ] {
            scopes = scopes.child(
                crate::design::segment_button(id, title, self.scope == scope, cx)
                    .tooltip(tip)
                    .on_click(cx.listener(move |this, _, w, cx| this.switch_scope(scope, w, cx))),
            );
        }
        let selected = self.filtered.get(self.selected_index);
        let can_open_dir = selected.is_some_and(|item| item.open_dir_path.is_some());
        v_flex()
            .size_full()
            .p_3()
            .gap_2()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.move_selection(1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.move_selection(-1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|_, _: &Escape, window, cx| {
                cx.stop_propagation();
                window.remove_window();
            }))
            .capture_action(cx.listener(|this, action: &Enter, window, cx| {
                cx.stop_propagation();
                this.activate_selected(action.secondary, window);
            }))
            .capture_key_down(cx.listener(|this, ev, window, cx| {
                this.handle_capture_key(ev, window, cx);
            }))
            .child(
                h_flex()
                    .w_full()
                    .pb_2()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .gap_2()
                    .items_center()
                    .child(img(Arc::clone(&self.brand_icon)).size(px(28.0)).rounded_md())
                    .child(
                        div().flex_1().child(
                            Input::new(&self.input)
                                .large()
                                .prefix(Icon::new(IconName::Search).small())
                                .cleanable(true),
                        ),
                    )
                    .child(Kbd::label("Esc")),
            )
            .child(
                h_flex()
                    .flex_shrink_0()
                    .justify_between()
                    .items_center()
                    .child(scopes)
                    .child(crate::design::section_label(
                        format!("已索引 {} 项", self.all_items.len()),
                        cx,
                    )),
            )
            .child(results_container.overflow_y_scrollbar())
            .child(
                h_flex()
                    .w_full()
                    .flex_shrink_0()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .gap_2()
                    .items_center()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(Kbd::label("↑↓"))
                    .child("选择")
                    .child(Kbd::label("Ctrl 1–4"))
                    .child("切换范围")
                    .when(can_open_dir, |b| {
                        b.child(Kbd::label("Ctrl Enter")).child("打开目录")
                    })
                    .child(div().flex_1())
                    .child(if self.filtered.is_empty() {
                        String::new()
                    } else {
                        format!("{} / {}", self.selected_index + 1, self.filtered.len())
                    }),
            )
    }
}
