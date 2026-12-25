//! An operations inbox: active work first, actionable failures, history stays secondary.
use super::TaskFilter;
use super::{
    ActiveTheme, Arc, Button, ButtonVariants, ClipboardItem, Context, Disableable, DrydockApp, FluentBuilder,
    Icon, IconName, IntoElement, NavTab, ParentElement, Progress, SharedString, Sizable, Styled, StyledExt,
    TaskInfo, TaskPhase, div, format_bytes, h_flex, px, task_phase_label, task_progress, v_flex,
};
use crate::design;

impl DrydockApp {
    pub(super) fn render_tasks_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let tasks = &self.snapshot.tasks;
        let mut running = 0;
        let mut issues = 0;
        let mut completed = 0;
        let mut visible = Vec::new();
        for task in tasks.iter().rev() {
            let group = match task.phase {
                TaskPhase::Failed | TaskPhase::Cancelled => {
                    issues += 1;
                    TaskFilter::Issues
                }
                TaskPhase::Completed => {
                    completed += 1;
                    TaskFilter::Done
                }
                _ => {
                    running += 1;
                    TaskFilter::Active
                }
            };
            if self.task_filter == TaskFilter::All || self.task_filter == group {
                visible.push((task, group));
            }
        }
        let downloads_done = completed;
        let transfers = &self.sync.snapshot.transfers;
        for t in transfers {
            match super::sync_view::transfer_group(t) {
                TaskFilter::Active => running += 1,
                TaskFilter::Issues => issues += 1,
                _ => completed += 1,
            }
        }
        // Stable within each group, newest first. Don't put an empty queue before a failure.
        visible.sort_by_key(|(_, group)| match group {
            TaskFilter::Active => 0,
            TaskFilter::Issues => 1,
            _ => 2,
        });
        let mut bar = design::segment(cx).flex_wrap();
        for (id, label, filter) in [
            (
                "tasks-all",
                format!("全部  {}", tasks.len() + transfers.len()),
                TaskFilter::All,
            ),
            ("tasks-running", format!("进行中  {running}"), TaskFilter::Active),
            ("tasks-issues", format!("待处理  {issues}"), TaskFilter::Issues),
            ("tasks-done", format!("已完成  {completed}"), TaskFilter::Done),
        ] {
            bar = bar.child(
                design::segment_button(id, label, self.task_filter == filter, cx).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.task_filter = filter;
                        cx.notify();
                    },
                )),
            );
        }
        let mut view = v_flex()
            .w_full()
            .min_w_0()
            .gap_4()
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .flex_wrap()
                    .child(design::heading(
                        "任务中心",
                        "查看应用安装、更新和跨设备文件传输的进度。",
                        cx,
                    ))
                    .child(
                        Button::new("clear-successes")
                            .outline()
                            .small()
                            .icon(IconName::Delete)
                            .label("清除已完成的安装记录")
                            .disabled(downloads_done == 0)
                            .tooltip("只清理应用任务，保留跨设备传输记录")
                            .on_click(cx.listener(|this, _, _, _| {
                                let engine = Arc::clone(&this.engine);
                                this.tokio.spawn(async move {
                                    engine.clear_completed_tasks().await;
                                });
                            })),
                    ),
            )
            .child(h_flex().child(bar));
        let mut cross: Vec<_> = transfers
            .iter()
            .filter(|t| {
                self.task_filter == TaskFilter::All || self.task_filter == super::sync_view::transfer_group(t)
            })
            .collect();
        cross.sort_by_key(|t| !crate::sync_bridge::active(t));
        if !cross.is_empty() {
            view = view
                .child(design::section_label("跨设备传输", cx))
                .child(self.sync_feedback(cx));
            for (i, t) in cross.iter().enumerate() {
                view = view.child(self.transfer_row(i, t, cx));
            }
        }
        if visible.is_empty() && cross.is_empty() {
            let empty = tasks.is_empty() && transfers.is_empty();
            let (title, help) = if empty {
                ("暂时没有任务", "从应用库安装或更新应用后，可以在这里查看进度。")
            } else {
                match self.task_filter {
                    TaskFilter::Issues => ("没有待处理的任务", "失败和取消的任务会集中显示在这里。"),
                    TaskFilter::Active => ("队列已空", "已经结束的任务可以在全部记录中查看。"),
                    _ => ("暂无已完成的任务", "任务成功完成后会显示在这里。"),
                }
            };
            view = view.child(
                design::surface(cx)
                    .child(design::empty(IconName::Inbox, title, help, cx))
                    .child(
                        h_flex().justify_center().pb_4().child(
                            Button::new("tasks-next")
                                .outline()
                                .label(if empty {
                                    "发现应用"
                                } else {
                                    "查看全部记录"
                                })
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    if empty {
                                        this.reset_store_filters(w, cx);
                                        this.navigate(NavTab::Store, cx);
                                    } else {
                                        this.task_filter = TaskFilter::All;
                                        cx.notify();
                                    }
                                })),
                        ),
                    ),
            );
        }
        if !visible.is_empty() && !cross.is_empty() {
            view = view.child(design::section_label("应用与更新", cx));
        }
        let mut previous = None;
        for (task, group) in visible {
            if self.task_filter == TaskFilter::All && previous != Some(group) {
                view = view.child(design::section_label(
                    match group {
                        TaskFilter::Active => "正在进行",
                        TaskFilter::Issues => "失败与取消",
                        _ => "已完成",
                    },
                    cx,
                ));
                previous = Some(group);
            }
            view = view.child(self.render_task_row(task, cx));
        }
        view
    }
    fn render_task_row(&self, task: &TaskInfo, cx: &mut Context<Self>) -> impl IntoElement {
        let terminal = task.phase.is_terminal();
        let failed = matches!(task.phase, TaskPhase::Failed | TaskPhase::Cancelled);
        let progress = task_progress(task.phase, task.downloaded_bytes, task.total_bytes);
        let color = if task.phase == TaskPhase::Failed {
            cx.theme().danger
        } else if failed {
            cx.theme().warning
        } else if task.phase == TaskPhase::Completed {
            cx.theme().success
        } else {
            cx.theme().primary
        };
        let icon = if task.phase == TaskPhase::Completed {
            IconName::Check
        } else if failed {
            IconName::CircleAlert
        } else {
            IconName::ArrowDown
        };
        let mut actions = h_flex().gap_2().items_center();
        if !terminal {
            let id = task.id.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("cancel-task-{id}")))
                    .ghost()
                    .small()
                    .label(if task.phase == TaskPhase::Cancelling {
                        "正在取消"
                    } else {
                        "取消"
                    })
                    .disabled(task.phase == TaskPhase::Cancelling)
                    .on_click(cx.listener(move |this, _, _, _| {
                        let engine = Arc::clone(&this.engine);
                        let id = id.clone();
                        this.tokio.spawn(async move {
                            engine.cancel_task(&id).await;
                        });
                    })),
            );
        } else {
            if failed && task.install_request.is_some() {
                let id = task.id.clone();
                actions = actions.child(
                    Button::new(SharedString::from(format!("retry-task-{id}")))
                        .outline()
                        .small()
                        .icon(IconName::RefreshCw)
                        .label("检查并重试")
                        .disabled(self.app_is_busy(&task.app_id))
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.open_task_retry(&id, window, cx)),
                        ),
                );
            }
            let id = task.id.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("dismiss-task-{id}")))
                    .ghost()
                    .small()
                    .icon(IconName::Close)
                    .tooltip("移除此记录")
                    .on_click(cx.listener(move |this, _, _, _| {
                        let engine = Arc::clone(&this.engine);
                        let id = id.clone();
                        this.tokio.spawn(async move {
                            engine.remove_task(&id).await;
                        });
                    })),
            );
        }
        design::surface(cx)
            .gap_3()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .flex_wrap()
                    .child(
                        h_flex()
                            .size(px(36.0))
                            .rounded_lg()
                            .items_center()
                            .justify_center()
                            .bg(design::wash(color, 0.12))
                            .child(Icon::new(icon).small().text_color(color)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(160.0))
                            .gap_1()
                            .child(div().text_sm().font_semibold().child(task.title.clone()))
                            .child(design::section_label(task.app_id.clone(), cx)),
                    )
                    .child(design::badge(task_phase_label(&task.phase), color, cx))
                    .child(actions),
            )
            .when(!terminal, |body| {
                body.child(
                    v_flex()
                        .gap_2()
                        .child(
                            Progress::new(SharedString::from(format!("progress-{}", task.id)))
                                .value(progress.unwrap_or(0.0))
                                .loading(progress.is_none()),
                        )
                        .child(
                            h_flex()
                                .justify_between()
                                .child(design::section_label(
                                    match task.total_bytes {
                                        Some(total) if total > 0 => format!(
                                            "{} / {}",
                                            format_bytes(task.downloaded_bytes.min(total)),
                                            format_bytes(total)
                                        ),
                                        _ => format_bytes(task.downloaded_bytes),
                                    },
                                    cx,
                                ))
                                .child(design::section_label(
                                    progress
                                        .map_or_else(|| "正在处理".into(), |value| format!("{value:.0}%")),
                                    cx,
                                )),
                        ),
                )
            })
            .when_some(task.error.clone(), |body, error| {
                let copy = error.clone();
                body.child(
                    v_flex()
                        .gap_2()
                        .pt_3()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(div().text_sm().text_color(cx.theme().danger).child(error))
                        .child(
                            Button::new(SharedString::from(format!("copy-task-error-{}", task.id)))
                                .ghost()
                                .small()
                                .icon(IconName::Copy)
                                .label("复制错误详情")
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                                }),
                        ),
                )
            })
    }
}
