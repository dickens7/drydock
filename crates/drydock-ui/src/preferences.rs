//! Settings share a single navigation strip and separate editable sections.
use super::{
    ActiveTheme, Arc, Button, ButtonVariants, Context, Disableable, DrydockApp, FluentBuilder, IconName,
    Input, IntoElement, Kbd, ParentElement, RunMode, SettingsSection, SharedString, Sizable, SourceHealth,
    SourceKind, Styled, StyledExt, Switch, Tag, ThemePreference, div, h_flex, px, source_health_label,
    source_kind_label, v_flex,
};
use crate::design;
impl DrydockApp {
    pub(super) fn render_settings_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = self.engine.layout();
        let mode_desc = match &layout.mode {
            RunMode::Portable { root } => format!("便携模式 — 根目录：{}", root.display()),
            RunMode::Standard => format!("标准模式 — 数据目录：{}", layout.data_dir().display()),
        };
        let resolved_install_root = layout
            .default_install_root(&self.snapshot.config)
            .display()
            .to_string();

        let current_conc = self.snapshot.config.downloads.max_concurrent;
        let mut concurrency_row = h_flex().gap_2();
        for n in 1..=4 {
            let mut b = Button::new(SharedString::from(format!("conc-{n}")))
                .xsmall()
                .label(format!("{n} 线程"))
                .on_click(cx.listener(move |this, _, _, cx| this.set_download_concurrency(n, cx)));
            b = if n == current_conc {
                b.primary()
            } else {
                b.outline()
            };
            concurrency_row = concurrency_row.child(b);
        }

        let mut source_rows = v_flex().w_full().gap_2();
        if self.snapshot.sources.is_empty() {
            source_rows = source_rows.child(
                div()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("尚未配置任何分发源，请在下方添加 SMB 内网共享、HTTP 服务或本地目录。"),
            );
        } else {
            for src in &self.snapshot.sources {
                let sid = src.config.id.clone();
                let sid_rm = sid.clone();
                let repo_name = src.config.name.clone();
                let sid_toggle = sid.clone();
                let is_builtin = sid == drydock_manifest::BUILTIN_REPOSITORY_ID;
                let needs_login =
                    src.config.enabled && matches!(src.health, SourceHealth::AuthRequired { .. });
                let has_conflict =
                    src.config.enabled && matches!(src.health, SourceHealth::CredentialConflict { .. });
                let health_tag = if !src.config.enabled {
                    Tag::secondary().xsmall().child("已停用")
                } else {
                    match &src.health {
                        SourceHealth::Connected => Tag::success().xsmall().child("已连接"),
                        SourceHealth::AuthRequired { .. } => Tag::warning().xsmall().child("待登录"),
                        SourceHealth::CredentialConflict { .. } => Tag::danger().xsmall().child("凭据冲突"),
                        SourceHealth::Unreachable { .. } => Tag::danger()
                            .xsmall()
                            .outline()
                            .child(source_health_label(&src.health)),
                        _ => Tag::secondary().xsmall().child(source_health_label(&src.health)),
                    }
                };

                source_rows = source_rows.child(
                    h_flex()
                        .w_full()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().background)
                        .justify_between()
                        .items_center()
                        .gap_3()
                        .flex_wrap()
                        .child(
                            v_flex()
                                .flex_1()
                                .overflow_hidden()
                                .gap(px(2.0))
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .flex_wrap()
                                        .child(div().text_sm().font_semibold().child(src.config.name.clone()))
                                        .child(
                                            Tag::secondary()
                                                .xsmall()
                                                .outline()
                                                .child(source_kind_label(src.config.kind)),
                                        )
                                        .child(health_tag),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .truncate()
                                        .child(src.config.url.clone()),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_shrink_0()
                                .gap_2()
                                .items_center()
                                .flex_wrap()
                                .when(is_builtin, |row| {
                                    row.child(Tag::info().xsmall().outline().child("内置"))
                                })
                                .child(
                                    Switch::new(SharedString::from(format!("enable-src-{sid_toggle}")))
                                        .accessibility_label(format!("启用分发源 {}", src.config.name))
                                        .checked(src.config.enabled)
                                        .on_change(cx.listener(move |this, enabled, _, cx| {
                                            let engine = Arc::clone(&this.engine);
                                            let source_id = sid_toggle.clone();
                                            let enabled = *enabled;
                                            this.tokio.spawn(async move {
                                                if let Err(error) =
                                                    engine.set_source_enabled(&source_id, enabled).await
                                                {
                                                    engine
                                                        .set_notice(Some(format!(
                                                            "更新分发源状态失败：{error}"
                                                        )))
                                                        .await;
                                                }
                                            });
                                            cx.notify();
                                        })),
                                )
                                .when(needs_login, |el| {
                                    let sid_l = sid.clone();
                                    el.child(
                                        Button::new(SharedString::from(format!("set-login-{sid_l}")))
                                            .primary()
                                            .xsmall()
                                            .label("登录")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.trigger_smb_login(sid_l.clone(), false, cx);
                                            })),
                                    )
                                })
                                .when(has_conflict, |el| {
                                    let sid_c = sid.clone();
                                    el.child(
                                        Button::new(SharedString::from(format!("set-fix-{sid_c}")))
                                            .danger()
                                            .xsmall()
                                            .label("清冲突重连")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.trigger_smb_login(sid_c.clone(), true, cx);
                                            })),
                                    )
                                })
                                .when(!is_builtin, |row| {
                                    row.child(
                                        Button::new(SharedString::from(format!("rm-src-{sid_rm}")))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::Delete)
                                            .tooltip("移除仓库连接")
                                            .on_click(cx.listener(move |this, _, w, cx| {
                                                this.confirm_disconnect(
                                                    sid_rm.clone(),
                                                    repo_name.clone(),
                                                    true,
                                                    w,
                                                    cx,
                                                )
                                            })),
                                    )
                                }),
                        ),
                );
            }
        }

        let kind_btn = |id: &'static str, icon: IconName, label: &'static str, kind: SourceKind| {
            let mut b = Button::new(id)
                .small()
                .icon(icon)
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.new_source_kind = kind;
                    cx.notify();
                }));
            b = if self.new_source_kind == kind {
                b.primary()
            } else {
                b.outline()
            };
            b
        };

        let root_browse = self.install_root_input.clone();
        let src_url_browse = self.new_source_url.clone();
        let ui_cfg = &self.snapshot.config.ui;
        let is_dark = ui_cfg.theme == ThemePreference::Dark;

        let current_section = self.settings_section;
        let section_button = |id: &'static str, label: &'static str, section: SettingsSection| {
            design::segment_button(id, label, current_section == section, cx).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.settings_section = section;
                    cx.notify();
                },
            ))
        };
        let sources_card = design::surface(cx)
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_base().font_semibold().child("仓库连接"))
                    .child(
                        Button::new("refresh-sources")
                            .outline()
                            .small()
                            .icon(IconName::RefreshCw)
                            .loading(self.refreshing)
                            .disabled(self.refreshing)
                            .label("同步仓库")
                            .on_click(cx.listener(|this, _, _, cx| this.trigger_refresh(cx))),
                    ),
            )
            .child(source_rows)
            .child(
                v_flex()
                    .pt_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .gap_2()
                    .child(div().text_sm().font_semibold().child("添加仓库"))
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .child(kind_btn(
                                "kind-smb",
                                IconName::Network,
                                "SMB 共享",
                                SourceKind::Smb,
                            ))
                            .child(kind_btn(
                                "kind-http",
                                IconName::Globe,
                                "HTTP / HTTPS",
                                SourceKind::Http,
                            ))
                            .child(kind_btn(
                                "kind-local",
                                IconName::Folder,
                                "本地目录",
                                SourceKind::Local,
                            )),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                div()
                                    .w(px(190.0))
                                    .min_w(px(160.0))
                                    .child(Input::new(&self.new_source_name).disabled(self.adding_source)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(220.0))
                                    .child(Input::new(&self.new_source_url).disabled(self.adding_source)),
                            )
                            .when(self.new_source_kind == SourceKind::Local, |el| {
                                el.child(
                                    Button::new("browse-local-src")
                                        .outline()
                                        .small()
                                        .icon(IconName::FolderOpen)
                                        .label("选择目录")
                                        .on_click(cx.listener(move |_, _, window, cx| {
                                            Self::browse_folder_into(
                                                src_url_browse.clone(),
                                                "选择本地分发源目录",
                                                None,
                                                true,
                                                window,
                                                cx,
                                            );
                                        })),
                                )
                            })
                            .child(
                                Button::new("add-source")
                                    .primary()
                                    .small()
                                    .icon(IconName::Plus)
                                    .label("添加并同步")
                                    .loading(self.adding_source)
                                    .disabled(self.adding_source || self.refreshing)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.add_new_source(window, cx);
                                    })),
                            ),
                    ),
            );

        let install_card = v_flex()
            .w_full()
            .p_4()
            .gap_3()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(div().text_base().font_semibold().child("默认安装目录"))
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{mode_desc}\n应用将安装到 {resolved_install_root}")),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(240.0))
                            .child(Input::new(&self.install_root_input)),
                    )
                    .child(
                        Button::new("browse-install-root")
                            .outline()
                            .small()
                            .icon(IconName::FolderOpen)
                            .label("选择目录")
                            .on_click(cx.listener(move |_, _, window, cx| {
                                Self::browse_folder_into(
                                    root_browse.clone(),
                                    "选择默认安装根目录",
                                    None,
                                    false,
                                    window,
                                    cx,
                                );
                            })),
                    )
                    .child(
                        Button::new("save-install-root")
                            .primary()
                            .small()
                            .label("保存")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.save_paths_settings(cx);
                            })),
                    ),
            )
            .child(
                h_flex()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .justify_between()
                    .items_center()
                    .flex_wrap()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(div().text_sm().font_semibold().child("下载并发"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("设置同时下载的任务数量"),
                            ),
                    )
                    .child(concurrency_row),
            );

        let app_settings_card = v_flex()
            .w_full()
            .p_4()
            .gap_3()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(div().text_base().font_semibold().child("快速启动与应用行为"))
            .child(
                h_flex()
                    .p_3()
                    .rounded_lg()
                    .bg(cx.theme().background)
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(div().text_sm().font_semibold().child("关闭时最小化到系统托盘"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("通过托盘图标或全局快捷键重新打开"),
                            ),
                    )
                    .child(
                        Switch::new("cfg-close-tray")
                            .accessibility_label("关闭时最小化到系统托盘")
                            .checked(ui_cfg.close_to_tray)
                            .on_change(cx.listener(|this, checked, _, cx| {
                                let mut ui = this.snapshot.config.ui.clone();
                                ui.close_to_tray = *checked;
                                let eng = Arc::clone(&this.engine);
                                this.tokio.spawn(async move {
                                    let _ = eng.update_ui_config(ui).await;
                                });
                                cx.notify();
                            })),
                    ),
            )
            .child(
                h_flex()
                    .p_3()
                    .rounded_lg()
                    .bg(cx.theme().background)
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(div().text_sm().font_semibold().child("索引开始菜单应用"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("扫描后可在 Drydock 快速启动器中搜索"),
                            ),
                    )
                    .child(
                        Switch::new("cfg-index-sm")
                            .accessibility_label("自动索引开始菜单应用")
                            .checked(ui_cfg.index_start_menu)
                            .on_change(cx.listener(|this, checked, _, cx| {
                                let mut ui = this.snapshot.config.ui.clone();
                                ui.index_start_menu = *checked;
                                let eng = Arc::clone(&this.engine);
                                this.tokio.spawn(async move {
                                    let _ = eng.update_ui_config(ui).await;
                                });
                                cx.notify();
                            })),
                    ),
            )
            .child(
                v_flex()
                    .p_3()
                    .gap_2()
                    .rounded_lg()
                    .bg(cx.theme().background)
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(div().text_sm().font_semibold().child("快速启动快捷键"))
                            .when(!ui_cfg.quick_launch_hotkey.is_empty(), |el| {
                                el.child(Kbd::label(ui_cfg.quick_launch_hotkey.clone()))
                            }),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .flex_wrap()
                            .items_center()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(220.0))
                                    .child(Input::new(&self.hotkey_input)),
                            )
                            .child(
                                Button::new("save-hotkey")
                                    .primary()
                                    .small()
                                    .label("保存快捷键")
                                    .on_click(cx.listener(|this, _, _, cx| this.save_hotkey(cx))),
                            )
                            .child(
                                Button::new("hk-alt-space")
                                    .outline()
                                    .xsmall()
                                    .label("Alt+Space")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.set_hotkey_preset("Alt+Space", window, cx);
                                    })),
                            )
                            .child(
                                Button::new("hk-alt-q")
                                    .outline()
                                    .xsmall()
                                    .label("Alt+Q")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.set_hotkey_preset("Alt+Q", window, cx);
                                    })),
                            )
                            .child(
                                Button::new("hk-ctrl-shift-space")
                                    .outline()
                                    .xsmall()
                                    .label("Ctrl+Shift+Space")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.set_hotkey_preset("Ctrl+Shift+Space", window, cx);
                                    })),
                            ),
                    ),
            );

        let mut previews = h_flex().w_full().gap_3();
        for (id, title, dark, icon) in [
            ("light", "浅色", false, IconName::Sun),
            ("dark", "深色", true, IconName::Moon),
        ] {
            let selected = dark == is_dark;
            let color = |a, b| gpui_kit::rgb(if dark { a } else { b });
            previews = previews.child(
                v_flex()
                    .flex_1()
                    .gap_3()
                    .rounded_xl()
                    .p_3()
                    .border_1()
                    .border_color(if selected {
                        cx.theme().primary
                    } else {
                        cx.theme().border
                    })
                    .child(
                        h_flex()
                            .h(px(110.0))
                            .p_3()
                            .gap_2()
                            .rounded_lg()
                            .bg(color(0x10131b, 0xf2f5fb))
                            .child(
                                v_flex()
                                    .h_full()
                                    .w(px(68.0))
                                    .rounded_md()
                                    .p_2()
                                    .gap_2()
                                    .bg(color(0x1b202c, 0xffffff))
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(11.0))
                                            .rounded_sm()
                                            .bg(color(0x8db4ff, 0x285bdc)),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(7.0))
                                            .rounded_sm()
                                            .bg(color(0x394456, 0xdce2ef)),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(7.0))
                                            .rounded_sm()
                                            .bg(color(0x394456, 0xdce2ef)),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .h_full()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(64.0))
                                            .h(px(7.0))
                                            .rounded_sm()
                                            .bg(color(0xadb8ce, 0x7789a2)),
                                    )
                                    .child(div().w_full().flex_1().rounded_md().bg(color(0x1b202c, 0xffffff)))
                                    .child(
                                        div().w_full().flex_1().rounded_md().bg(color(0x1b202c, 0xffffff)),
                                    ),
                            ),
                    )
                    .child(
                        Button::new(id)
                            .ghost()
                            .w_full()
                            .icon(if selected { IconName::Check } else { icon })
                            .label(if selected {
                                format!("{title} · 当前外观")
                            } else {
                                title.into()
                            })
                            .when(selected, |b| {
                                b.bg(cx.theme().accent).text_color(cx.theme().primary)
                            })
                            .on_click(cx.listener(move |this, _, w, cx| {
                                if (this.snapshot.config.ui.theme == ThemePreference::Dark) != dark {
                                    this.toggle_theme(w, cx);
                                }
                            })),
                    ),
            );
        }
        let appearance_card = design::surface(cx)
            .child(div().font_semibold().child("窗口外观"))
            .child(previews);
        let section_content = match current_section {
            SettingsSection::Repositories => sources_card.into_any_element(),
            SettingsSection::Install => install_card.into_any_element(),
            SettingsSection::QuickLaunch => app_settings_card.into_any_element(),
            SettingsSection::Appearance => appearance_card.into_any_element(),
        };

        v_flex()
            .w_full()
            .gap_4()
            .child(design::heading(
                "偏好设置",
                match current_section {
                    SettingsSection::Repositories => "管理应用来源、连接状态和共享登录。",
                    SettingsSection::Install => "更改新应用的安装位置和同时下载的任务数。",
                    SettingsSection::QuickLaunch => "设置全局快捷键、开始菜单搜索和关闭窗口时的行为。",
                    SettingsSection::Appearance => "选择外观后立即应用，下次启动时保留。",
                },
                cx,
            ))
            .child(
                h_flex().child(
                    design::segment(cx)
                        .flex_wrap()
                        .child(section_button(
                            "settings-repositories",
                            "应用仓库",
                            SettingsSection::Repositories,
                        ))
                        .child(section_button(
                            "settings-install",
                            "安装与下载",
                            SettingsSection::Install,
                        ))
                        .child(section_button(
                            "settings-quick",
                            "快捷启动",
                            SettingsSection::QuickLaunch,
                        ))
                        .child(section_button(
                            "settings-appearance",
                            "外观",
                            SettingsSection::Appearance,
                        )),
                ),
            )
            .child(section_content)
    }
}
