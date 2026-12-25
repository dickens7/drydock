//! Publishing workspace and a review-before-publish application wizard.
use super::{BrowseSpec, PackTab, PackagerView};
use crate::design;
use drydock_manifest::{sanitize_user_path, validate_app_id, validate_rel_path};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{Context, Entity, IntoElement, ParentElement, Styled, div, px};
use std::path::PathBuf;

fn source_ready(input: &str, entrypoint: &str, directory: bool) -> bool {
    !input.trim().is_empty()
        && ((!directory && input.to_ascii_lowercase().ends_with(".exe"))
            || (!entrypoint.trim().is_empty() && validate_rel_path(entrypoint).is_ok() && entrypoint != "."))
}
fn information_ready(id: &str, name: &str, version: &str) -> bool {
    validate_app_id(id).is_ok()
        && !name.trim().is_empty()
        && !version.trim().is_empty()
        && !version
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
}

impl PackagerView {
    fn form_field(
        &self,
        label: &'static str,
        input: &Entity<InputState>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        v_flex()
            .flex_1()
            .min_w(px(180.0))
            .gap_2()
            .child(Self::field_label(label, cx))
            .child(Input::new(input).disabled(self.busy))
    }

    pub(super) fn render_portable_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let input = sanitize_user_path(&self.p_input.read(cx).value());
        let entrypoint = sanitize_user_path(&self.p_entrypoint.read(cx).value());
        let id = self.p_id.read(cx).value().trim().to_ascii_lowercase();
        let name = self.p_name.read(cx).value().trim().to_owned();
        let version = self.p_version.read(cx).value().trim().to_owned();
        let root = sanitize_user_path(&self.p_repo_dir.read(cx).value());
        let source_ok = source_ready(&input, &entrypoint, self.p_directory);
        let info_ok = information_ready(&id, &name, &version);
        let all_ready = source_ok && info_ok && !root.is_empty();
        let preview = PathBuf::from(&root).join("apps").join(&id).display().to_string();
        let mut steps = h_flex().w_full().gap_2().flex_wrap();
        for (index, id, label) in [
            (0, "step-source", "1   选择来源"),
            (1, "step-info", "2   应用信息"),
            (2, "step-review", "3   确认发布"),
        ] {
            let enabled = index == 0 || (source_ok && (index == 1 || info_ok));
            steps = steps.child(
                Button::new(id)
                    .ghost()
                    .label(label)
                    .flex_1()
                    .h(px(36.0))
                    .when(index < self.portable_step && enabled, |b| {
                        b.icon(IconName::Check).text_color(cx.theme().success)
                    })
                    .disabled(self.busy || !enabled)
                    .when(self.portable_step == index, |button| {
                        button
                            .bg(cx.theme().accent)
                            .text_color(cx.theme().accent_foreground)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.portable_step = index;
                        cx.notify();
                    })),
            );
        }
        let mut body = design::surface(cx).gap_5();
        match self.portable_step {
            0 => {
                body = body
                    .child(design::heading(
                        "选择要发布的应用",
                        "导入现有应用目录，或选择一个分发包。原始文件不会被移动。",
                        cx,
                    ))
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                Button::new("pk-source-file")
                                    .outline()
                                    .icon(IconName::File)
                                    .label("文件 / 压缩包")
                                    .disabled(self.busy)
                                    .when(!self.p_directory, |button| {
                                        button
                                            .bg(cx.theme().accent)
                                            .text_color(cx.theme().accent_foreground)
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if this.p_directory {
                                            this.p_directory = false;
                                            this.p_input
                                                .update(cx, |input, cx| input.set_value("", window, cx));
                                            this.p_entrypoint
                                                .update(cx, |input, cx| input.set_value("", window, cx));
                                            cx.notify();
                                        }
                                    })),
                            )
                            .child(
                                Button::new("pk-source-directory")
                                    .outline()
                                    .icon(IconName::FolderOpen)
                                    .label("现有应用目录")
                                    .disabled(self.busy)
                                    .when(self.p_directory, |button| {
                                        button
                                            .bg(cx.theme().accent)
                                            .text_color(cx.theme().accent_foreground)
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        if !this.p_directory {
                                            this.p_directory = true;
                                            this.p_input
                                                .update(cx, |input, cx| input.set_value("", window, cx));
                                            this.p_entrypoint
                                                .update(cx, |input, cx| input.set_value("", window, cx));
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
                    .child(self.path_row(
                        if self.p_directory {
                            "完整应用目录"
                        } else {
                            "分发包 · EXE / ZIP / TAR.ZST"
                        },
                        "pk-browse-input",
                        &self.p_input,
                        if self.p_directory {
                            BrowseSpec::folder("选择应用目录")
                        } else {
                            BrowseSpec::file("选择应用分发包", "应用包", &["exe", "zip", "zst"])
                        },
                        cx,
                    ))
                    .when(!self.p_directory && !input.is_empty(), |body| {
                        body.child(h_flex().child(self.send_package_button(
                            "share-portable",
                            "发送分发包到设备…",
                            PathBuf::from(&input),
                            cx,
                        )))
                    })
                    .when(self.p_directory, |body| {
                        body.child(self.path_row(
                            "启动程序 · 必须位于应用目录内",
                            "pk-browse-entrypoint",
                            &self.p_entrypoint,
                            BrowseSpec::file("选择启动程序", "应用程序", &["exe"]),
                            cx,
                        ))
                    })
                    .when(
                        !self.p_directory
                            && !input.is_empty()
                            && !input.to_ascii_lowercase().ends_with(".exe"),
                        |body| {
                            body.child(self.form_field(
                                "包内启动路径 · 例如 bin/App.exe",
                                &self.p_entrypoint,
                                cx,
                            ))
                        },
                    )
                    .child(design::section_label(
                        "Unity 离线包请使用上方「Unity 编辑器」入口，保留平台模块选择能力。",
                        cx,
                    ));
            }
            1 => {
                body = body
                    .child(design::heading(
                        "让团队认出这个应用",
                        "应用 ID 是稳定标识；后续发布新版本时保持一致。",
                        cx,
                    ))
                    .child(
                        h_flex()
                            .gap_4()
                            .flex_wrap()
                            .child(self.form_field("显示名称", &self.p_name, cx))
                            .child(self.form_field("应用 ID · 小写英文 / 数字 / 连字符", &self.p_id, cx)),
                    )
                    .child(
                        h_flex()
                            .gap_4()
                            .flex_wrap()
                            .child(self.form_field("版本号", &self.p_version, cx))
                            .child(self.form_field("分类", &self.p_category, cx)),
                    )
                    .child(self.form_field("简介 · 告诉使用者这个工具能做什么", &self.p_summary, cx))
                    .child(self.form_field("搜索标签 · 用逗号分隔，可选", &self.p_tags, cx))
                    .when(!id.is_empty() && validate_app_id(&id).is_err(), |body| {
                        body.child(
                            div().text_sm().text_color(cx.theme().danger).child(
                                "应用 ID 格式无效，请使用 2–64 位小写字母、数字、点、下划线或连字符。",
                            ),
                        )
                    });
            }
            _ => {
                body = body
                    .child(design::heading(
                        "确认后发布",
                        "核对来源、版本与写入位置。只有你点击发布才会写入仓库。",
                        cx,
                    ))
                    .child(
                        h_flex()
                            .gap_4()
                            .items_center()
                            .child(
                                h_flex()
                                    .size(px(52.0))
                                    .rounded_lg()
                                    .bg(cx.theme().accent)
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        Icon::new(IconName::SquareTerminal)
                                            .large()
                                            .text_color(cx.theme().primary),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(div().text_lg().font_semibold().child(name.clone()))
                                    .child(design::section_label(format!("{id} · v{version}"), cx)),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_3()
                            .p_4()
                            .rounded_lg()
                            .bg(cx.theme().background)
                            .child(design::section_label("来源", cx))
                            .child(div().text_sm().child(input.clone()))
                            .child(design::section_label("目标仓库路径", cx))
                            .child(div().text_sm().child(preview)),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .child(
                                Switch::new("pk-auto-cat")
                                    .checked(self.p_auto_catalog)
                                    .disabled(self.busy)
                                    .accessibility_label("发布后更新应用库")
                                    .on_change(cx.listener(|this, value, _, cx| {
                                        this.p_auto_catalog = *value;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(div().text_sm().child("同时更新应用库索引"))
                                    .child(design::section_label(
                                        "关闭后只写入包与清单，需要之后在索引维护中发布索引。",
                                        cx,
                                    )),
                            ),
                    )
                    .when(root.is_empty(), |body| {
                        body.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().danger)
                                .child("尚未选择目标仓库，请先在上方设置仓库目录。"),
                        )
                    });
            }
        }
        v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap_4()
            .child(steps)
            .child(body)
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .items_center()
                    .justify_between()
                    .child(
                        Button::new("publish-back")
                            .ghost()
                            .label("上一步")
                            .disabled(self.busy || self.portable_step == 0)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.portable_step = this.portable_step.saturating_sub(1);
                                cx.notify();
                            })),
                    )
                    .when(self.portable_step < 2, |row| {
                        row.child(
                            Button::new("publish-next")
                                .primary()
                                .icon(IconName::ChevronRight)
                                .label(if self.portable_step == 0 {
                                    "填写应用信息"
                                } else {
                                    "核对发布内容"
                                })
                                .disabled(
                                    self.busy
                                        || if self.portable_step == 0 {
                                            !source_ok
                                        } else {
                                            !source_ok || !info_ok
                                        },
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.portable_step = (this.portable_step + 1).min(2);
                                    cx.notify();
                                })),
                        )
                    })
                    .when(self.portable_step == 2, |row| {
                        row.child(
                            Button::new("pk-run-portable")
                                .primary()
                                .icon(IconName::ArrowUp)
                                .label("确认并发布")
                                .loading(self.busy)
                                .disabled(self.busy || !all_ready)
                                .on_click(cx.listener(|this, _, _, cx| this.submit_portable(cx))),
                        )
                    }),
            )
    }

    pub(super) fn render_workbench(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let root = sanitize_user_path(&self.p_repo_dir.read(cx).value());
        let repo_name = self.p_repo_name.read(cx).value().to_string();
        let mut tabs = design::segment(cx).flex_wrap();
        for (id, label, tab) in [
            ("pk-tab-repository", "已发布内容", PackTab::Repository),
            ("pk-tab-portable", "发布应用", PackTab::Portable),
            ("pk-tab-unity", "Unity 编辑器", PackTab::Unity),
            ("pk-tab-team", "团队推荐", PackTab::Team),
            ("pk-tab-catalog", "索引维护", PackTab::Catalog),
            ("pk-tab-launcher", "客户端更新", PackTab::Launcher),
        ] {
            tabs = tabs.child(
                design::segment_button(id, label, self.tab == tab, cx)
                    .disabled(self.busy || self.u_scanning)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tab = tab;
                        cx.notify();
                    })),
            );
        }
        let content = match self.tab {
            PackTab::Repository => self.render_repository(cx).into_any_element(),
            PackTab::Team => self.render_team(cx).into_any_element(),
            PackTab::Portable => self.render_portable_form(cx).into_any_element(),
            PackTab::Unity => self.render_unity_form(cx).into_any_element(),
            PackTab::Catalog => design::surface(cx)
                .child(self.render_catalog_form(cx))
                .into_any_element(),
            PackTab::Launcher => design::surface(cx)
                .child(self.render_launcher_form(cx))
                .into_any_element(),
        };
        let signed = self.inventory.as_ref().is_some_and(|inventory| inventory.signed);
        let intro = match self.tab {
            PackTab::Repository => "查看当前仓库中的应用，管理版本和发布状态。",
            PackTab::Team => "维护团队可见的 GitHub 推荐、分类与分组。",
            PackTab::Portable => "选择来源并填写应用信息，确认后再写入仓库。",
            PackTab::Unity => "导入编辑器与平台模块，发布前先核对识别结果。",
            PackTab::Catalog => "维护仓库索引与签名。",
            PackTab::Launcher => "制作 Drydock 客户端更新包。",
        };
        v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap_4()
            .child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .justify_between()
                    .child(design::heading("发布中心", intro, cx))
                    .when(self.busy || self.u_scanning, |b| {
                        b.child(design::badge("处理中", cx.theme().primary, cx))
                    }),
            )
            .child(h_flex().child(tabs))
            .when(self.tab != PackTab::Launcher, |body| {
                body.child(
                    v_flex()
                        .w_full()
                        .px_4()
                        .py_3()
                        .gap_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().secondary)
                        .child(
                            h_flex()
                                .gap_3()
                                .items_center()
                                .child(Icon::new(IconName::HardDrive).text_color(cx.theme().primary))
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w_0()
                                        .gap_1()
                                        .child(div().text_sm().font_semibold().child(if root.is_empty() {
                                            "选择目标仓库".into()
                                        } else {
                                            repo_name.clone()
                                        }))
                                        .child(
                                            div()
                                                .text_xs()
                                                .truncate()
                                                .text_color(cx.theme().muted_foreground)
                                                .child(if root.is_empty() {
                                                    "先设置本地目录或 SMB 共享".into()
                                                } else {
                                                    root.clone()
                                                }),
                                        ),
                                )
                                .when(signed, |row| {
                                    row.child(design::badge("已签名", cx.theme().success, cx))
                                })
                                .child(
                                    Button::new("repo-settings")
                                        .ghost()
                                        .small()
                                        .icon(IconName::Settings2)
                                        .label(if root.is_empty() {
                                            "填写仓库信息"
                                        } else if self.repo_settings_open {
                                            "收起设置"
                                        } else {
                                            "仓库设置"
                                        })
                                        .disabled(self.busy || root.is_empty())
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.repo_settings_open = !this.repo_settings_open;
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("repo-refresh")
                                        .outline()
                                        .small()
                                        .icon(IconName::RefreshCw)
                                        .label("读取仓库")
                                        .loading(self.inventory_loading)
                                        .disabled(self.busy || self.inventory_loading || root.is_empty())
                                        .on_click(cx.listener(|this, _, _, cx| this.refresh_repository(cx))),
                                ),
                        )
                        .when(self.repo_settings_open || root.is_empty(), |panel| {
                            panel.child(
                                v_flex()
                                    .gap_3()
                                    .pt_3()
                                    .border_t_1()
                                    .border_color(cx.theme().border)
                                    .child(self.path_row(
                                        "仓库根目录 · 包含 catalog.json 的目录",
                                        "pk-browse-repo",
                                        &self.p_repo_dir,
                                        BrowseSpec::folder("选择目标仓库"),
                                        cx,
                                    ))
                                    .child(self.form_field("仓库显示名称", &self.p_repo_name, cx))
                                    .child(design::section_label(
                                        "此处选择发布仓库，不是 Unity 原始包或已安装的应用目录。",
                                        cx,
                                    )),
                            )
                        })
                        .when(
                            signed && matches!(self.tab, PackTab::Portable | PackTab::Unity),
                            |panel| {
                                panel.child(self.path_row(
                                    "原签名私钥 · 仅在本机使用",
                                    "pk-portable-key",
                                    &self.c_sign_key,
                                    BrowseSpec::file("选择仓库私钥", "Key", &["key"]),
                                    cx,
                                ))
                            },
                        ),
                )
            })
            .when_some(self.output_log.clone(), |body, (ok, message)| {
                let copy = message.clone();
                body.child(
                    v_flex()
                        .w_full()
                        .gap_2()
                        .p_4()
                        .rounded_lg()
                        .border_1()
                        .border_color(if self.busy {
                            cx.theme().primary
                        } else if ok {
                            cx.theme().success
                        } else {
                            cx.theme().danger
                        })
                        .bg(cx.theme().secondary)
                        .child(
                            h_flex()
                                .gap_3()
                                .items_center()
                                .child(
                                    Icon::new(if ok { IconName::Info } else { IconName::CircleAlert })
                                        .small(),
                                )
                                .child(div().flex_1().text_sm().font_semibold().child(if self.busy {
                                    "正在处理，请勿关闭应用"
                                } else if ok {
                                    "操作完成"
                                } else {
                                    "操作未完成"
                                }))
                                .child(
                                    Button::new("pk-copy-output")
                                        .ghost()
                                        .xsmall()
                                        .label("复制详情")
                                        .on_click(move |_, _, cx| {
                                            cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(
                                                copy.clone(),
                                            ))
                                        }),
                                )
                                .child(
                                    Button::new("pk-dismiss-output")
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Close)
                                        .disabled(self.busy)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.output_log = None;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(message),
                        ),
                )
            })
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::{information_ready, source_ready};
    #[test]
    fn wizard_requires_entrypoint_for_archives_and_directories() {
        assert!(source_ready("app.exe", "", false));
        assert!(!source_ready("app.zip", "", false));
        assert!(!source_ready("folder", "", true));
        assert!(source_ready("app.zip", "bin/App.exe", false));
        assert!(!source_ready("app.zip", "../App.exe", false));
    }
    #[test]
    fn review_requires_valid_identity_and_version() {
        assert!(information_ready("demo-app", "Demo", "1.0.0"));
        assert!(!information_ready("../app", "Demo", "1.0.0"));
        assert!(!information_ready("demo-app", "", "1.0.0"));
        assert!(!information_ready("demo-app", "Demo", "../2.0"));
    }
}
