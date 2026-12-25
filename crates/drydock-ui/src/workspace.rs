//! Everyday workspace, navigation and explicit destructive-action confirmation.
//! Kept separate from repository/settings forms so the main view stays maintainable.

use std::sync::Arc;

use drydock_core::{CoreError, TaskPhase, set_unity_module_selected};
use drydock_manifest::{AppKind, AppManifest};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{Context, Focusable, IntoElement, KeyDownEvent, ParentElement, Styled, Window, div, px};

use super::{DrydockApp, InstalledFilter, NavTab, PendingUninstallDialog, StoreFilter};
use crate::format::open_folder_in_file_manager;

impl DrydockApp {
    pub(super) fn render_view_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut bar = crate::design::segment(cx);
        for (id, grid, icon, name) in [
            ("view-grid", true, IconName::LayoutDashboard, "卡片视图"),
            ("view-list", false, IconName::Menu, "列表视图"),
        ] {
            let selected = self.grid_view == grid;
            bar = bar.child(
                Button::new(id)
                    .ghost()
                    .small()
                    .icon(icon)
                    .h(px(30.0))
                    .w(px(34.0))
                    .accessibility_label(name)
                    .tooltip(name)
                    .aria_selected(selected)
                    .when(selected, |b| {
                        b.bg(cx.theme().secondary).text_color(cx.theme().primary)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.set_grid_view(grid, cx))),
            );
        }
        bar
    }

    fn set_grid_view(&mut self, grid: bool, cx: &mut Context<Self>) {
        self.grid_view = grid;
        self.expanded_app_menu = None;
        let mut ui = self.snapshot.config.ui.clone();
        ui.app_grid = grid;
        let engine = Arc::clone(&self.engine);
        self.tokio.spawn(async move {
            if let Err(error) = engine.update_ui_config(ui).await {
                engine
                    .set_notice(Some(format!("保存布局偏好失败：{error}")))
                    .await;
            }
        });
        cx.notify();
    }

    pub(super) fn navigate(&mut self, tab: NavTab, cx: &mut Context<Self>) {
        self.operation_generation = self.operation_generation.wrapping_add(1);
        self.install_dialog = None;
        self.relocate_dialog = None;
        self.uninstall_dialog = None;
        self.expanded_app_menu = None;
        if self.active_tab != tab {
            self.library_filters_open = false;
            self.sync.confirm_revoke = None;
            self.sync.feedback = None;
        }
        if tab == NavTab::Tasks {
            self.task_filter = super::TaskFilter::All;
        }
        self.active_tab = tab;
        cx.notify();
    }

    pub(super) fn app_is_busy(&self, app_id: &str) -> bool {
        self.pending_apps.contains(app_id)
            || self
                .snapshot
                .tasks
                .iter()
                .any(|task| task.app_id == app_id && !task.phase.is_terminal())
    }

    pub(super) fn watch_app_operation(
        &mut self,
        app_id: String,
        job: tokio::task::JoinHandle<Result<(), CoreError>>,
        success: String,
        cx: &mut Context<Self>,
    ) {
        self.pending_apps.insert(app_id.clone());
        cx.spawn(async move |this, cx| {
            let message = match job.await {
                Ok(Ok(())) => success,
                Ok(Err(error)) => {
                    tracing::error!(app_id, %error, "application operation failed");
                    format!("操作未完成：{error}")
                }
                Err(error) => {
                    tracing::error!(app_id, %error, "application background task failed");
                    format!("后台任务异常：{error}；诊断已写入日志")
                }
            };
            let _ = this.update(cx, |app, cx| {
                app.pending_apps.remove(&app_id);
                app.status_toast = Some(message);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn reset_store_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.store_kind = None;
        self.store_filter = StoreFilter::All;
        self.source_filter = None;
        self.category_filter = None;
        self.store_search_query.clear();
        self.store_search_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    pub(super) fn reset_installed_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.library_kind = None;
        self.installed_filter = InstalledFilter::All;
        self.search_query.clear();
        self.search_input
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    pub(super) fn handle_workspace_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.install_dialog.is_some()
            || self.relocate_dialog.is_some()
            || self.uninstall_dialog.is_some()
            || self.expanded_app_menu.is_some()
        {
            return;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = event.keystroke.modifiers;
        let control = modifiers.control && !modifiers.alt && !modifiers.shift;
        let handled = match key {
            "k" if control => {
                let _ = self.desktop_tx.send(super::DesktopEvent::ToggleQuickLauncher);
                true
            }
            "b" if control && !self.narrow_window => {
                self.rail_requested = !self.rail_requested;
                cx.notify();
                true
            }
            "0" | "9" if control => {
                self.navigate(if key == "0" { NavTab::Home } else { NavTab::Devices }, cx);
                true
            }
            "7" if control => {
                self.navigate(NavTab::Github, cx);
                true
            }
            "8" if control => {
                self.open_packager(window, cx);
                true
            }
            "f5" if matches!(
                self.active_tab,
                NavTab::Devices | NavTab::Clipboard | NavTab::Transfers | NavTab::Screens
            ) =>
            {
                self.sync_action(crate::sync_bridge::Action::Refresh, cx);
                true
            }
            "f5" => {
                self.trigger_refresh(cx);
                true
            }
            "f" if control => {
                let input = match self.active_tab {
                    NavTab::Installed => Some(self.search_input.clone()),
                    NavTab::Store => Some(self.store_search_input.clone()),
                    NavTab::LocalApps => Some(self.sm_search_input.clone()),
                    _ => None,
                };
                if let Some(input) = input {
                    window.focus(&input.read(cx).focus_handle(cx), cx);
                    true
                } else if self.active_tab == NavTab::Github {
                    self.github_view
                        .update(cx, |view, cx| view.focus_search(window, cx));
                    true
                } else if self.active_tab == NavTab::UnityProjects {
                    self.unity_projects_view
                        .update(cx, |view, cx| view.focus_search(window, cx));
                    true
                } else {
                    false
                }
            }
            "1" | "2" | "3" | "4" | "5" | "6" if control => {
                let tab = match key {
                    "1" => NavTab::Installed,
                    "2" => NavTab::Store,
                    "3" => NavTab::UnityProjects,
                    "4" => NavTab::LocalApps,
                    "5" => NavTab::Tasks,
                    _ => NavTab::Settings,
                };
                self.navigate(tab, cx);
                window.focus(&self.focus_handle, cx);
                true
            }
            "escape"
                if matches!(self.active_tab, NavTab::Installed | NavTab::Store)
                    && self.library_filters_open =>
            {
                self.library_filters_open = false;
                cx.notify();
                true
            }
            "escape" if self.active_tab == NavTab::LocalApps && self.import_open => {
                self.import_open = false;
                cx.notify();
                true
            }
            "escape" if self.active_tab == NavTab::Installed && !self.search_query.is_empty() => {
                self.search_input
                    .update(cx, |input, cx| input.set_value("", window, cx));
                true
            }
            "escape" if self.active_tab == NavTab::Store && !self.store_search_query.is_empty() => {
                self.store_search_input
                    .update(cx, |input, cx| input.set_value("", window, cx));
                true
            }
            _ => false,
        };
        if handled {
            cx.stop_propagation();
        }
    }

    pub(super) fn request_uninstall(&mut self, app_id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.app_is_busy(&app_id) {
            return;
        }
        let Some(entry) = self.snapshot.state.installed.get(&app_id) else {
            return;
        };
        let target_dir = self.engine.layout().resolve_stored_path(&entry.install_dir);
        let name = self
            .snapshot
            .catalog_apps
            .iter()
            .find(|item| item.summary.id == app_id)
            .map(|item| item.summary.name.clone())
            .unwrap_or_else(|| app_id.clone());
        self.install_dialog = None;
        self.relocate_dialog = None;
        self.expanded_app_menu = None;
        self.uninstall_dialog = Some(PendingUninstallDialog {
            app_id,
            app_name: name,
            protected: self.engine.layout().is_protected_dir(&target_dir).is_some(),
            target_dir,
            kind: entry.kind,
            acknowledged: false,
        });
        self.show_operation_dialog(window, cx);
        cx.notify();
    }

    fn confirm_uninstall(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.uninstall_dialog.as_ref() else {
            return;
        };
        if !dialog.acknowledged || self.app_is_busy(&dialog.app_id) {
            return;
        }
        let unchanged = self
            .snapshot
            .state
            .installed
            .get(&dialog.app_id)
            .is_some_and(|entry| {
                self.engine.layout().resolve_stored_path(&entry.install_dir) == dialog.target_dir
                    && entry.kind == dialog.kind
            });
        if !unchanged {
            self.uninstall_dialog = None;
            self.status_toast = Some("应用位置或状态已变化，请重新打开确认页。".into());
            cx.notify();
            return;
        }
        let Some(dialog) = self.uninstall_dialog.take() else {
            return;
        };
        let id = dialog.app_id.clone();
        let engine = Arc::clone(&self.engine);
        let job = self.tokio.spawn(async move { engine.uninstall_app(&id).await });
        self.status_toast = Some(format!("正在处理：{}", dialog.app_name));
        let success = if dialog.kind == AppKind::Installer {
            format!("已移除「{}」的管理记录；系统中的程序未卸载。", dialog.app_name)
        } else {
            format!("已卸载「{}」。", dialog.app_name)
        };
        self.watch_app_operation(dialog.app_id, job, success, cx);
    }

    pub(super) fn render_uninstall_panel(
        &self,
        dialog: &PendingUninstallDialog,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let record_only = dialog.kind == AppKind::Installer;
        let title = if record_only {
            "移除管理记录"
        } else {
            "确认卸载应用"
        };
        let warning = if record_only {
            "此操作只从 Drydock 移除管理记录，不会卸载 Windows 中的程序。完整卸载请使用 Windows 设置中的「已安装的应用」。"
        } else if dialog.protected {
            "此应用位于受保护目录。只移除该应用的入口文件与管理记录，保留目录及其他文件。请先退出应用。"
        } else {
            "将永久删除下方安装目录及其中的全部文件，包括配置、缓存和存放在该目录中的个人数据，不会移入回收站。请先退出应用并备份重要文件。"
        };
        let folder = dialog.target_dir.clone();
        v_flex()
            .w_full()
            .max_w(px(820.0))
            .gap_5()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .large()
                            .text_color(cx.theme().danger),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(div().text_2xl().font_bold().child(title))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(dialog.app_name.clone()),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .p_5()
                    .gap_4()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().danger)
                    .bg(cx.theme().secondary)
                    .child(div().text_sm().child(warning))
                    .when(!record_only, |panel| {
                        panel.child(
                            v_flex()
                                .p_3()
                                .gap_2()
                                .rounded_lg()
                                .bg(cx.theme().background)
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child("操作目标"),
                                )
                                .child(div().text_sm().child(dialog.target_dir.display().to_string()))
                                .child(
                                    Button::new("inspect-before-uninstall")
                                        .outline()
                                        .small()
                                        .icon(IconName::FolderOpen)
                                        .label("先打开目录检查")
                                        .on_click(move |_, _, _| open_folder_in_file_manager(&folder)),
                                ),
                        )
                    })
                    .child(
                        Checkbox::new("uninstall-acknowledgement")
                            .checked(dialog.acknowledged)
                            .label(if record_only {
                                "我确认只移除 Drydock 管理记录"
                            } else {
                                "我已检查操作目标并备份需要保留的数据"
                            })
                            .on_change(cx.listener(|this, checked, _, cx| {
                                if let Some(dialog) = &mut this.uninstall_dialog {
                                    dialog.acknowledged = *checked;
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("cancel-uninstall")
                            .outline()
                            .label("取消，保留应用")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.uninstall_dialog = None;
                                window.close_dialog(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("confirm-uninstall")
                            .danger()
                            .icon(IconName::Delete)
                            .label(title)
                            .disabled(!dialog.acknowledged || self.app_is_busy(&dialog.app_id))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_uninstall(cx);
                                if this.uninstall_dialog.is_none() {
                                    window.close_dialog(cx);
                                }
                            })),
                    ),
            )
    }

    pub(super) fn open_task_retry(&mut self, task_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let request = self
            .snapshot
            .tasks
            .iter()
            .find(|task| task.id == task_id)
            .filter(|task| matches!(task.phase, TaskPhase::Failed | TaskPhase::Cancelled))
            .and_then(|task| task.install_request.clone());
        let Some(request) = request else {
            return;
        };
        if self.app_is_busy(&request.app_id) {
            return;
        }
        let entry = self
            .snapshot
            .catalog_apps
            .iter()
            .find(|entry| entry.summary.id == request.app_id)
            .cloned();
        let Some(entry) = entry.filter(|entry| self.snapshot.manifests.contains_key(&entry.summary.id))
        else {
            self.status_toast = Some("此应用的仓库清单已不可用，请刷新仓库后重试。原失败记录已保留。".into());
            cx.notify();
            return;
        };
        self.open_install_dialog(&entry, window, cx);
        if let Some(dialog) = &mut self.install_dialog {
            if let Some(target) = request.custom_target_dir {
                dialog.target_dir_input.update(cx, |input, cx| {
                    input.set_value(target.display().to_string(), window, cx)
                });
            }
            if let Some(AppManifest::UnityEditor(manifest)) = self.snapshot.manifests.get(&request.app_id) {
                dialog.selected_modules.clear();
                for id in request.unity_modules {
                    set_unity_module_selected(&manifest.modules, &mut dialog.selected_modules, &id, true);
                }
            }
        }
        self.status_toast = Some("已恢复上次的安装路径与模块选择。请核对当前仓库版本，再开始重试。".into());
        cx.notify();
    }
}
