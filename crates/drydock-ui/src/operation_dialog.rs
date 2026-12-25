//! Real modal host: background stays visible, focus is trapped by GPUI's dialog
//! layer, Enter never submits a destructive operation, and outside clicks do not
//! discard an installation form.
use super::DrydockApp;
use gpui_kit::component::{WindowExt, v_flex};
use gpui_kit::{
    AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render, StatefulInteractiveElement,
    Styled, Subscription, WeakEntity, Window, div, px,
};

struct OperationDialog {
    owner: WeakEntity<DrydockApp>,
    _subscription: Subscription,
}

impl Render for OperationDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = super::super::design::dialog_body_height(f32::from(window.viewport_size().height));
        let content = self
            .owner
            .update(cx, |app, cx| {
                if let Some(dialog) = &app.install_dialog {
                    if let Some(drydock_manifest::AppManifest::UnityEditor(manifest)) =
                        Some(&dialog.reviewed_manifest)
                    {
                        app.render_unity_install_panel(
                            dialog,
                            manifest,
                            (height - 302.0).clamp(96.0, 390.0),
                            cx,
                        )
                        .into_any_element()
                    } else {
                        app.render_install_panel(dialog, cx).into_any_element()
                    }
                } else if let Some(dialog) = &app.relocate_dialog {
                    app.render_relocate_panel(dialog, cx).into_any_element()
                } else if let Some(dialog) = &app.uninstall_dialog {
                    app.render_uninstall_panel(dialog, cx).into_any_element()
                } else if let Some(entry) = app.expanded_app_menu.as_ref().and_then(|id| {
                    app.collect_catalog_entries()
                        .into_iter()
                        .find(|entry| &entry.summary.id == id)
                }) {
                    app.render_app_details(&entry, cx).into_any_element()
                } else {
                    div().into_any_element()
                }
            })
            .unwrap_or_else(|_| div().into_any_element());
        v_flex()
            .id("operation-dialog-scroll")
            .w_full()
            .max_h(px(height))
            .min_h_0()
            .min_w_0()
            .overflow_y_scroll()
            .child(v_flex().w_full().min_w_0().flex_shrink_0().child(content))
    }
}

impl DrydockApp {
    pub(super) fn show_operation_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.operation_generation = self.operation_generation.wrapping_add(1);
        let generation = self.operation_generation;
        let owner = cx.entity();
        let weak = owner.downgrade();
        let view = cx.new(|cx| OperationDialog {
            owner: weak.clone(),
            _subscription: cx.observe(&owner, |_, _, cx| cx.notify()),
        });
        let title = if self.install_dialog.is_some() {
            "安装与更新"
        } else if self.relocate_dialog.is_some() {
            "迁移安装位置"
        } else if self.expanded_app_menu.is_some() {
            "应用详情"
        } else {
            "确认操作"
        };
        window.open_dialog(cx, move |dialog, window, _| {
            let owner = weak.clone();
            let width = (f32::from(window.viewport_size().width) - 64.0).clamp(360.0, 720.0);
            dialog
                .margin_top(px(
                    ((f32::from(window.viewport_size().height) - 740.0) * 0.22).clamp(12.0, 80.0)
                ))
                .title(title)
                .width(px(width))
                .overlay_closable(false)
                .on_ok(|_, _, _| false)
                .on_close(move |_, window, cx| {
                    let owner = owner.clone();
                    // Dialog callbacks can run while the parent entity is leased.
                    // Defer the mutation and ignore closes from an older dialog.
                    window.defer(cx, move |window, cx| {
                        let _ = owner.update(cx, |app, cx| {
                            if app.operation_generation != generation {
                                return;
                            }
                            app.install_dialog = None;
                            app.relocate_dialog = None;
                            app.uninstall_dialog = None;
                            app.expanded_app_menu = None;
                            window.focus(&app.focus_handle, cx);
                            cx.notify();
                        });
                    });
                })
                .child(view.clone())
        });
    }
}
