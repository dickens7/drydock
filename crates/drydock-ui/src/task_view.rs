//! An operations inbox: active work first, actionable failures, history stays secondary.
use super::{
    ActiveTheme, Arc, Button, ButtonVariants, ClipboardItem, Context, Disableable, DrydockApp, FluentBuilder,
    Icon, IconName, IntoElement, NavTab, ParentElement, Progress, SharedString, Sizable, Styled, StyledExt,
    TaskInfo, TaskPhase, div, format_bytes, h_flex, px, task_phase_label, task_progress, v_flex,
};
use crate::design;

impl DrydockApp {
    pub(super) fn render_tasks_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let active: Vec<_> = self
            .snapshot
            .tasks
            .iter()
            .rev()
            .filter(|task| !task.phase.is_terminal())
            .collect();
        let completed = self
            .snapshot
            .tasks
            .iter()
            .filter(|task| task.phase == TaskPhase::Completed)
            .count();
        let failed = self
            .snapshot
            .tasks
            .iter()
            .filter(|task| matches!(task.phase, TaskPhase::Failed | TaskPhase::Cancelled))
            .count();
        let history: Vec<_> = self
            .snapshot
            .tasks
            .iter()
            .rev()
            .filter(|task| {
                task.phase.is_terminal()
                    && (!self.task_history_issues_only
                        || matches!(task.phase, TaskPhase::Failed | TaskPhase::Cancelled))
            })
            .collect();
        let mut working = v_flex().w_full().gap_3();
        for task in &active {
            working = working.child(self.render_task_row(task, cx));
        }
        let mut records = v_flex().w_full().gap_3();
        for task in &history {
            records = records.child(self.render_task_row(task, cx));
        }
        v_flex()
            .w_full()
            .gap_6()
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .gap_3()
                    .items_center()
                    .flex_wrap()
                    .child(design::heading(
                        "下载与任务",
                        "查看进度，处理失败，继续你的工作。",
                        cx,
                    ))
                    .child(
                        Button::new("clear-successes")
                            .outline()
                            .small()
                            .icon(IconName::Check)
                            .label("清除已完成")
                            .disabled(completed == 0)
                            .tooltip("仅清除成功记录；失败任务和重试信息会保留")
                            .on_click(cx.listener(|this, _, _, _| {
                                let engine = Arc::clone(&this.engine);
                                this.tokio.spawn(async move {
                                    engine.clear_completed_tasks().await;
                                });
                            })),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
                    .flex_wrap()
                    .child(design::badge(
                        format!("{} 项进行中", active.len()),
                        cx.theme().primary,
                        cx,
                    ))
                    .child(design::badge(
                        format!("{completed} 项已完成"),
                        cx.theme().success,
                        cx,
                    ))
                    .child(design::badge(
                        format!("{failed} 项待处理"),
                        if failed > 0 {
                            cx.theme().warning
                        } else {
                            cx.theme().muted_foreground
                        },
                        cx,
                    )),
            )
            .when(!active.is_empty(), |body| {
                body.child(
                    v_flex()
                        .gap_3()
                        .child(design::section_label("正在进行", cx))
                        .child(working),
                )
            })
            .when(self.snapshot.tasks.is_empty(), |body| {
                body.child(
                    design::surface(cx)
                        .child(design::empty(
                            IconName::Check,
                            "一切就绪，没有等待中的任务",
                            "开始安装或更新后，这里会显示下载、校验与安装进度。",
                            cx,
                        ))
                        .child(
                            h_flex().justify_center().child(
                                Button::new("tasks-discover")
                                    .outline()
                                    .label("浏览应用库")
                                    .on_click(cx.listener(|this, _, _, cx| this.navigate(NavTab::Store, cx))),
                            ),
                        ),
                )
            })
            .when(!self.snapshot.tasks.is_empty(), |body| {
                body.child(
                    v_flex()
                        .gap_4()
                        .child(
                            h_flex()
                                .gap_1()
                                .items_center()
                                .child(
                                    Button::new("history-all")
                                        .ghost()
                                        .small()
                                        .label("全部记录")
                                        .when(!self.task_history_issues_only, |button| {
                                            button
                                                .bg(cx.theme().accent)
                                                .text_color(cx.theme().accent_foreground)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.task_history_issues_only = false;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("history-issues")
                                        .ghost()
                                        .small()
                                        .label(format!("需要处理 {failed}"))
                                        .when(self.task_history_issues_only, |button| {
                                            button
                                                .bg(cx.theme().accent)
                                                .text_color(cx.theme().accent_foreground)
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.task_history_issues_only = true;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .when(history.is_empty(), |body| {
                            body.child(
                                div()
                                    .py_6()
                                    .text_sm()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("当前视图没有历史任务。"),
                            )
                        })
                        .child(records),
                )
            })
            .child(design::section_label(
                "任务记录保留于本次运行。失败任务可先检查安装配置，再重试。",
                cx,
            ))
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
                            .bg(cx.theme().background)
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
                                .label("复制错误详情")
                                .on_click(move |_, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                                }),
                        ),
                )
            })
    }
}
