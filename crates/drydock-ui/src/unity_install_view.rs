//! Component-first install dialog, with search that never changes selection.
use super::{DrydockApp, PendingInstallDialog};
use crate::design;
use crate::format::format_bytes;
use drydock_core::{matches_pinyin_query, set_unity_module_selected};
use drydock_manifest::{UnityEditorManifest, UnityModule};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, div, px,
};
use std::collections::BTreeSet;

#[derive(Clone, Copy)]
enum ModulePreset {
    EditorOnly,
    Android,
    All,
}
fn preset_selection(modules: &[UnityModule], preset: ModulePreset) -> BTreeSet<String> {
    let mut selected = BTreeSet::new();
    for module in modules {
        let include = match preset {
            ModulePreset::EditorOnly => false,
            ModulePreset::Android => {
                module.id == "android"
                    || module.id.starts_with("android-")
                    || module.parent.as_deref() == Some("android")
            }
            ModulePreset::All => true,
        };
        if include {
            set_unity_module_selected(modules, &mut selected, &module.id, true);
        }
    }
    selected
}
fn visible_module(
    module: &UnityModule,
    query: &str,
    only_selected: bool,
    selected: &BTreeSet<String>,
) -> bool {
    if only_selected && !selected.contains(&module.id) {
        return false;
    }
    let query = query.trim();
    if query.is_ascii() {
        // Platform names need contiguous matching: "ios" must not match "Windows".
        let text = format!("{} {} {}", module.name, module.id, module.description).to_lowercase();
        query
            .to_ascii_lowercase()
            .split_whitespace()
            .all(|part| text.contains(part))
    } else {
        matches_pinyin_query(query, &module.name, &[&module.id, &module.description])
    }
}

impl DrydockApp {
    pub(super) fn render_unity_install_panel(
        &self,
        dialog: &PendingInstallDialog,
        manifest: &UnityEditorManifest,
        list_height: f32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ids: Vec<_> = dialog.selected_modules.iter().cloned().collect();
        let resolved = manifest.resolve_module_order(&ids);
        let invalid = resolved.is_err();
        let count = resolved.as_ref().map_or(0, |modules| modules.len());
        let total = resolved.as_ref().map_or(manifest.base.artifact.size, |modules| {
            modules.iter().fold(manifest.base.artifact.size, |bytes, module| {
                bytes.saturating_add(module.artifact.size)
            })
        });
        let query = dialog.module_query.read(cx).value();
        let visible: Vec<_> = manifest
            .modules
            .iter()
            .filter(|module| {
                visible_module(
                    module,
                    &query,
                    dialog.module_only_selected,
                    &dialog.selected_modules,
                )
            })
            .collect();
        let mut choices = v_flex()
            .id("unity-module-list")
            .w_full()
            .max_h(px(list_height))
            .overflow_y_scroll()
            .gap_1();
        for module in &visible {
            let mid = module.id.clone();
            let modules = manifest.modules.clone();
            let checked = dialog.selected_modules.contains(&module.id);
            let deps = module
                .depends_on
                .iter()
                .map(|id| {
                    manifest
                        .modules
                        .iter()
                        .find(|m| &m.id == id)
                        .map_or(id.as_str(), |m| m.name.as_str())
                })
                .collect::<Vec<_>>()
                .join("、");
            choices = choices.child(
                v_flex()
                    .w_full()
                    .gap_1()
                    .p_3()
                    .rounded_lg()
                    .bg(if checked {
                        cx.theme().accent
                    } else {
                        cx.theme().secondary
                    })
                    .child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .child(
                                div().flex_1().min_w_0().child(
                                    Checkbox::new(SharedString::from(format!("unity-module-{mid}")))
                                        .label(module.name.clone())
                                        .checked(checked)
                                        .on_change(cx.listener(move |this, value, _, cx| {
                                            if let Some(dialog) = &mut this.install_dialog {
                                                set_unity_module_selected(
                                                    &modules,
                                                    &mut dialog.selected_modules,
                                                    &mid,
                                                    *value,
                                                );
                                                cx.notify();
                                            }
                                        })),
                                ),
                            )
                            .child(design::section_label(format_bytes(module.artifact.size), cx)),
                    )
                    .when(!deps.is_empty(), |row| {
                        row.child(
                            div()
                                .pl_6()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(format!("自动包含：{deps}")),
                        )
                    }),
            );
        }
        if visible.is_empty() {
            choices = choices.child(
                div()
                    .p_4()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(if manifest.modules.is_empty() {
                        "仓库清单没有可选模块。若原始包包含平台组件，请在发布中心重新识别模块。"
                    } else {
                        "没有匹配的模块。更改筛选不会清除已选内容。"
                    }),
            );
        }
        let mut presets = h_flex().gap_1().flex_wrap();
        for (id, label, preset) in [
            ("unity-editor-only", "仅编辑器", ModulePreset::EditorOnly),
            ("unity-android-preset", "Android 组件", ModulePreset::Android),
            ("unity-all-modules", "全部模块", ModulePreset::All),
        ] {
            let modules = manifest.modules.clone();
            let expected = preset_selection(&modules, preset);
            presets = presets.child(
                Button::new(id)
                    .ghost()
                    .small()
                    .label(label)
                    .when(expected == dialog.selected_modules, |button| {
                        button
                            .bg(cx.theme().accent)
                            .text_color(cx.theme().accent_foreground)
                    })
                    .disabled(matches!(preset, ModulePreset::Android) && expected.is_empty())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(dialog) = &mut this.install_dialog {
                            dialog.selected_modules = preset_selection(&modules, preset);
                            cx.notify();
                        }
                    })),
            );
        }
        let input = dialog.target_dir_input.clone();
        let id = dialog.app_id.clone();
        v_flex()
            .w_full()
            .gap_4()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .justify_between()
                    .child(
                        v_flex()
                            .gap_1()
                            .child(div().text_lg().font_semibold().child(dialog.app_name.clone()))
                            .child(design::section_label(
                                format!("版本 {} · 按需选择平台组件", manifest.version),
                                cx,
                            )),
                    )
                    .child(design::badge("安装配置", cx.theme().primary, cx)),
            )
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_3()
                    .rounded_lg()
                    .bg(cx.theme().secondary)
                    .items_center()
                    .child(Icon::new(IconName::Check).small().text_color(cx.theme().primary))
                    .child(div().flex_1().text_sm().child("Unity Editor · 必装"))
                    .child(design::section_label(
                        format_bytes(manifest.base.artifact.size),
                        cx,
                    )),
            )
            .child(
                v_flex()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .child(design::section_label(
                                format!(
                                    "可选模块 · {count} / {} 已选 · 列表可滚动",
                                    manifest.modules.len()
                                ),
                                cx,
                            ))
                            .child(presets),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(&dialog.module_query)
                                        .prefix(Icon::new(IconName::Search).small())
                                        .cleanable(true),
                                ),
                            )
                            .child(
                                Button::new("unity-selected-only")
                                    .ghost()
                                    .small()
                                    .label("只看已选")
                                    .when(dialog.module_only_selected, |button| button.bg(cx.theme().accent))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(dialog) = &mut this.install_dialog {
                                            dialog.module_only_selected = !dialog.module_only_selected;
                                            cx.notify();
                                        }
                                    })),
                            ),
                    )
                    .child(choices),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(design::section_label("安装目录", cx))
                    .when(manifest.allow_custom_dir, |body| {
                        body.child(
                            h_flex()
                                .gap_2()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .child(Input::new(&dialog.target_dir_input)),
                                )
                                .child(
                                    Button::new("unity-install-location")
                                        .outline()
                                        .small()
                                        .icon(IconName::FolderOpen)
                                        .label("更改")
                                        .on_click(cx.listener(move |_, _, window, cx| {
                                            Self::browse_folder_into(
                                                input.clone(),
                                                "选择 Unity 安装目录",
                                                Some(id.clone()),
                                                false,
                                                window,
                                                cx,
                                            )
                                        })),
                                ),
                        )
                    })
                    .when(!manifest.allow_custom_dir, |body| {
                        body.child(div().text_sm().child(dialog.default_dir.clone()))
                    }),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(if dialog.is_upgrade {
                        "本次只处理所选组件。取消勾选不会卸载已安装的模块。"
                    } else {
                        "未选择的模块不会下载或安装；依赖组件会自动补选。"
                    }),
            )
            .when_some(resolved.err(), |body, error| {
                body.child(
                    div()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(error.to_string()),
                )
            })
            .child(
                h_flex()
                    .pt_3()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .gap_2()
                    .items_center()
                    .flex_wrap()
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .child(
                                div()
                                    .text_sm()
                                    .font_semibold()
                                    .child(format!("安装包合计 {}", format_bytes(total))),
                            )
                            .child(design::section_label(format!("Editor + {count} 个模块"), cx)),
                    )
                    .child(
                        Button::new("unity-cancel-install")
                            .ghost()
                            .label("取消")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.install_dialog = None;
                                window.close_dialog(cx);
                                cx.notify();
                            })),
                    )
                    .child(
                        Button::new("unity-confirm-install")
                            .primary()
                            .icon(IconName::ArrowDown)
                            .label("开始安装")
                            .disabled(invalid || self.app_is_busy(&dialog.app_id))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.confirm_install(cx);
                                if this.install_dialog.is_none() {
                                    window.close_dialog(cx);
                                }
                            })),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use drydock_manifest::{Artifact, ArtifactFormat, UnityInstallSpec};

    fn modules() -> Vec<UnityModule> {
        [
            "android",
            "ios",
            "android-ndk",
            "android-open-jdk",
            "android-command-line-tools",
        ]
        .into_iter()
        .map(|id| UnityModule {
            id: id.into(),
            name: id.into(),
            description: String::new(),
            parent: id.starts_with("android-").then(|| "android".into()),
            default_selected: true,
            depends_on: if id.starts_with("android-") {
                vec!["android".into()]
            } else {
                vec![]
            },
            prerequisites: vec![],
            unity_hub_id: None,
            artifact: Artifact {
                url: format!("{id}.zip"),
                format: ArtifactFormat::Zip,
                size: 10,
                uncompressed_size: None,
                sha256: "1".repeat(64),
            },
            install: UnityInstallSpec::Archive {
                extract_to: id.into(),
                strip_components: 0,
            },
        })
        .collect()
    }

    #[test]
    fn editor_only_overrides_manifest_defaults() {
        assert!(preset_selection(&modules(), ModulePreset::EditorOnly).is_empty());
    }

    #[test]
    fn android_preset_replaces_all_selection_without_ios() {
        let modules = modules();
        assert!(preset_selection(&modules, ModulePreset::All).contains("ios"));
        let android = preset_selection(&modules, ModulePreset::Android);
        assert_eq!(android.len(), 4);
        assert!(!android.contains("ios"));
        assert!(android.contains("android"));
    }

    #[test]
    fn ios_is_independent_and_unchecking_it_preserves_android() {
        let modules = modules();
        let mut selected = preset_selection(&modules, ModulePreset::All);
        set_unity_module_selected(&modules, &mut selected, "ios", false);
        assert_eq!(selected, preset_selection(&modules, ModulePreset::Android));
        set_unity_module_selected(&modules, &mut selected, "android", false);
        assert!(selected.is_empty());
    }
    #[test]
    fn filtering_does_not_mutate_install_selection() {
        let modules = modules();
        let selected = preset_selection(&modules, ModulePreset::Android);
        let visible = modules
            .iter()
            .filter(|module| visible_module(module, "ios", false, &selected))
            .count();
        assert_eq!(visible, 1);
        assert_eq!(selected.len(), 4);
        assert!(!selected.contains("ios"));
        assert_eq!(
            modules
                .iter()
                .filter(|module| visible_module(module, "ios", true, &selected))
                .count(),
            0
        );
    }
    #[test]
    fn ios_search_does_not_match_windows_or_command_line_tools() {
        let mut module = modules()[1].clone();
        module.id = "windows-il2cpp".into();
        module.name = "Windows Build Support (IL2CPP)".into();
        assert!(!visible_module(&module, "ios", false, &BTreeSet::new()));
        assert!(visible_module(&module, "WINDOWS IL2CPP", false, &BTreeSet::new()));
        assert!(visible_module(&modules()[1], "  IOS  ", false, &BTreeSet::new()));
    }
}
