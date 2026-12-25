//! Published application/version inventory and explicit unpublish confirmation.
use std::path::PathBuf;

use super::{BrowseSpec, PackTab, PackagerView};
use drydock_core::matches_pinyin_query;
use drydock_core::packager::{RemovePublishedRequest, RepositoryApp, inspect_repository, remove_published};
use drydock_core::packager::{set_github_directory, set_github_recommendation};
use drydock_manifest::{AppKind, GithubRecommendation, sanitize_user_path};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::Input;
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AppContext, Context, IntoElement, ParentElement, Render, SharedString, Styled, WeakEntity, Window, div,
    px,
};

impl PackagerView {
    fn save_team_recommendation(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(inventory) = self.inventory.as_ref() else {
            self.output_log = Some((false, "请先读取共享仓库。".into()));
            cx.notify();
            return;
        };
        let repository = inventory.root.clone();
        let fingerprint = inventory.catalog_sha256.clone();
        let name = self.gh_team_name.read(cx).value().trim().to_owned();
        let slug = self.gh_team_repo.read(cx).value().trim().to_ascii_lowercase();
        let pattern = self.gh_team_pattern.read(cx).value().trim().to_owned();
        let mode = self.gh_team_mode.read(cx).value().trim().to_owned();
        let entrypoint = self.gh_team_entrypoint.read(cx).value().trim().replace('\\', "/");
        let description = self.gh_team_description.read(cx).value().trim().to_owned();
        let category = self.gh_team_category.read(cx).value().trim().to_owned();
        let policy = self.gh_team_policy.read(cx).value().trim().to_owned();
        let team_ids = self
            .gh_team_ids
            .read(cx)
            .value()
            .split([',', '，'])
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .collect();
        let minimum_version = self.gh_team_minimum.read(cx).value().trim().to_owned();
        let recommended_version = self.gh_team_recommended.read(cx).value().trim().to_owned();
        let key_text = sanitize_user_path(&self.c_sign_key.read(cx).value());
        let key = (!key_text.is_empty()).then(|| PathBuf::from(key_text));
        let id_slug = slug
            .replace('/', "-")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
            .take(55)
            .collect::<String>();
        let recommendation = GithubRecommendation {
            id: format!("team-{id_slug}"),
            name,
            repository: slug,
            channel: "stable".into(),
            asset_pattern: pattern,
            install_mode: mode,
            entrypoint,
            strip_components: 1,
            keep_paths: vec![],
            description,
            category,
            policy,
            team_ids,
            minimum_version: (!minimum_version.is_empty()).then_some(minimum_version),
            recommended_version: (!recommended_version.is_empty()).then_some(recommended_version),
        };
        if let Err(error) = recommendation.validate() {
            self.output_log = Some((false, error.to_string()));
            cx.notify();
            return;
        }
        self.run_bg(
            move || {
                set_github_recommendation(
                    &repository,
                    &fingerprint,
                    Some(recommendation),
                    None,
                    key.as_deref(),
                )
                .map_err(|error| error.to_string())
            },
            cx,
        );
    }

    fn save_team_directory(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(inventory) = self.inventory.as_ref() else {
            return;
        };
        let repository = inventory.root.clone();
        let fingerprint = inventory.catalog_sha256.clone();
        let key_text = sanitize_user_path(&self.c_sign_key.read(cx).value());
        let key = (!key_text.is_empty()).then(|| PathBuf::from(key_text));
        let parse_pairs = |value: String| -> Result<Vec<(String, String)>, String> {
            value
                .split([',', '，', '\n'])
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(|item| {
                    let (id, name) = item
                        .split_once('=')
                        .ok_or_else(|| format!("目录项需要使用 id=显示名称 格式：{item}"))?;
                    let id = id.trim().to_ascii_lowercase();
                    let name = name.trim().to_owned();
                    if id.is_empty() || name.is_empty() {
                        return Err(format!("目录项 ID 或名称为空：{item}"));
                    }
                    Ok((id, name))
                })
                .collect()
        };
        let categories = match parse_pairs(self.gh_directory_categories.read(cx).value().to_string()) {
            Ok(items) => items,
            Err(error) => {
                self.output_log = Some((false, error));
                cx.notify();
                return;
            }
        };
        let teams = match parse_pairs(self.gh_directory_teams.read(cx).value().to_string()) {
            Ok(items) => items,
            Err(error) => {
                self.output_log = Some((false, error));
                cx.notify();
                return;
            }
        };
        let category_ids: Vec<String> = categories.iter().map(|(id, _)| id.clone()).collect();
        let categories = categories
            .into_iter()
            .map(|(id, name)| drydock_manifest::GithubCategory { id, name })
            .collect();
        let teams = teams
            .into_iter()
            .map(|(id, name)| drydock_manifest::GithubTeam {
                id,
                name,
                category_ids: category_ids.clone(),
            })
            .collect();
        self.run_bg(
            move || {
                set_github_directory(&repository, &fingerprint, categories, teams, key.as_deref())
                    .map_err(|error| error.to_string())
            },
            cx,
        );
    }

    fn remove_team_recommendation(&mut self, id: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(inventory) = self.inventory.as_ref() else {
            return;
        };
        let repository = inventory.root.clone();
        let fingerprint = inventory.catalog_sha256.clone();
        let key_text = sanitize_user_path(&self.c_sign_key.read(cx).value());
        let key = (!key_text.is_empty()).then(|| PathBuf::from(key_text));
        self.run_bg(
            move || {
                set_github_recommendation(&repository, &fingerprint, None, Some(&id), key.as_deref())
                    .map_err(|error| error.to_string())
            },
            cx,
        );
    }

    pub(super) fn refresh_repository(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let text = sanitize_user_path(&self.p_repo_dir.read(cx).value());
        self.inventory_generation = self.inventory_generation.wrapping_add(1);
        let generation = self.inventory_generation;
        self.inventory = None;
        self.inventory_error = None;
        if text.is_empty() {
            self.inventory_loading = false;
            cx.notify();
            return;
        }
        self.inventory_loading = true;
        let task = self
            .tokio
            .spawn_blocking(move || inspect_repository(&PathBuf::from(text)));
        cx.spawn(async move |this, cx| {
            let result = task
                .await
                .map_err(|e| e.to_string())
                .and_then(|result| result.map_err(|e| e.to_string()));
            let _ = this.update(cx, |view, cx| {
                if generation != view.inventory_generation {
                    return;
                }
                view.inventory_loading = false;
                match result {
                    Ok(inventory) => view.inventory = Some(inventory),
                    Err(message) => view.inventory_error = Some(message),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_repository(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.repo_search.read(cx).value();
        let mut rows = v_flex().w_full().min_w_0().flex_shrink_0().gap_3();
        let filtered: Vec<_> = self
            .inventory
            .as_ref()
            .map(|inventory| {
                inventory
                    .apps
                    .iter()
                    .filter(|app| matches_pinyin_query(&query, &app.name, &[&app.id]))
                    .collect()
            })
            .unwrap_or_default();
        let total = self
            .inventory
            .as_ref()
            .map_or(0, |inventory| inventory.apps.len());
        let versions = self.inventory.as_ref().map_or(0, |inventory| {
            inventory.apps.iter().map(|app| app.versions.len()).sum::<usize>()
        });
        for app in &filtered {
            rows = rows.child(self.render_repository_app(app, cx));
        }
        let message = if self.inventory_loading {
            "正在读取仓库清单…"
        } else if self.inventory.is_none() {
            "选择上方仓库目录，再点击「读取仓库」。"
        } else if total == 0 {
            "这个仓库还没有应用。点击「发布应用」添加第一个版本。"
        } else {
            "没有匹配的应用，试试名称、ID 或拼音。"
        };
        v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap_4()
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .items_center()
                    .flex_wrap()
                    .child(div().text_lg().font_semibold().child("已发布内容"))
                    .child(
                        Tag::secondary()
                            .small()
                            .child(format!("{total} 个应用 · {versions} 个版本")),
                    )
                    .child(div().flex_1())
                    .child(
                        Button::new("repo-new-app")
                            .primary()
                            .small()
                            .icon(IconName::Plus)
                            .label("发布应用")
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.portable_step = 0;
                                this.tab = PackTab::Portable;
                                cx.notify();
                            })),
                    ),
            )
            .when(total > 0, |p| {
                p.child(
                    Input::new(&self.repo_search)
                        .prefix(Icon::new(IconName::Search).small())
                        .cleanable(true),
                )
            })
            .when_some(self.inventory_error.clone(), |body, message| {
                body.child(
                    div()
                        .p_3()
                        .rounded_lg()
                        .bg(cx.theme().secondary)
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(message),
                )
            })
            .when(
                self.inventory.as_ref().is_some_and(|inventory| inventory.signed),
                |body| {
                    body.child(self.path_row(
                        "已签名仓库：移除或修复模块时需要原签名私钥（仅在本机使用）",
                        "repo-signing-key",
                        &self.c_sign_key,
                        BrowseSpec::file("选择仓库原签名私钥", "Key", &["key"]),
                        cx,
                    ))
                },
            )
            .when(filtered.is_empty(), |body| {
                body.child(
                    v_flex()
                        .w_full()
                        .py_8()
                        .gap_3()
                        .items_center()
                        .child(
                            Icon::new(IconName::Folder)
                                .large()
                                .text_color(cx.theme().muted_foreground),
                        )
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(message),
                        ),
                )
            })
            .child(rows)
            .when(total > 0, |b| {
                b.child(
                    div().text_xs().text_color(cx.theme().muted_foreground).child(
                        "下架只影响仓库分发。已安装的应用和历史包会保留，元数据备份位于 .drydock-trash。",
                    ),
                )
            })
    }

    pub(super) fn render_team(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut team_rows = v_flex().w_full().min_w_0().flex_shrink_0().gap_2();
        if let Some(inventory) = &self.inventory {
            for item in &inventory.github_apps {
                let id = item.id.clone();
                team_rows = team_rows.child(
                    h_flex()
                        .w_full()
                        .gap_3()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().background)
                        .items_center()
                        .flex_wrap()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(180.0))
                                .gap_1()
                                .child(div().text_sm().font_semibold().child(item.name.clone()))
                                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(
                                    format!(
                                        "{} · {} · {}",
                                        item.repository, item.install_mode, item.asset_pattern
                                    ),
                                )),
                        )
                        .child(
                            Button::new(SharedString::from(format!("team-gh-remove-{}", item.id)))
                                .ghost()
                                .small()
                                .icon(IconName::Delete)
                                .label("移除推荐")
                                .disabled(self.busy)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.remove_team_recommendation(id.clone(), cx)
                                })),
                        ),
                );
            }
        }
        let count = self.inventory.as_ref().map_or(0, |i| i.github_apps.len());
        let toolbar = h_flex()
            .w_full()
            .gap_2()
            .items_center()
            .flex_wrap()
            .child(Icon::new(IconName::Github).text_color(cx.theme().primary))
            .child(div().font_semibold().child(format!("团队推荐  {count}")))
            .child(div().flex_1())
            .child(
                Button::new("directory-tools")
                    .outline()
                    .small()
                    .icon(IconName::Settings2)
                    .label(if self.team_form == Some(false) {
                        "收起目录"
                    } else {
                        "分类与团队"
                    })
                    .disabled(self.busy || self.inventory.is_none())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.team_form = (this.team_form != Some(false)).then_some(false);
                        cx.notify();
                    })),
            )
            .child(
                Button::new("recommend-new")
                    .primary()
                    .small()
                    .icon(IconName::Plus)
                    .label(if self.team_form == Some(true) {
                        "收起表单"
                    } else {
                        "添加推荐"
                    })
                    .disabled(self.busy || self.inventory.is_none())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.team_form = (this.team_form != Some(true)).then_some(true);
                        cx.notify();
                    })),
            );
        v_flex()
            .w_full()
            .min_w_0()
            .gap_4()
            .child(toolbar)
            .when_some(self.inventory_error.clone(), |body, message| {
                body.child(
                    div()
                        .p_3()
                        .rounded_lg()
                        .bg(cx.theme().secondary)
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(message),
                )
            })
            .when(self.inventory.is_none(), |body| {
                body.child(crate::design::empty(
                    IconName::HardDrive,
                    "先读取仓库",
                    "选择仓库目录并读取内容后，即可维护分组和推荐项目。",
                    cx,
                ))
            })
            .when(
                self.inventory.is_some() && self.team_form == Some(false),
                |body| {
                    body.child(
                        v_flex()
                            .gap_2()
                            .p_3()
                            .rounded_lg()
                            .bg(cx.theme().secondary)
                            .child(div().text_sm().font_semibold().child("分类与团队目录"))
                            .child(div().text_xs().text_color(cx.theme().muted_foreground).child(
                                "按 ID=名称 填写。每个团队关联全部分类。移除分组会解除对应关联，保留项目。",
                            ))
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(div().text_xs().child("软件分类"))
                                    .child(Input::new(&self.gh_directory_categories)),
                            )
                            .child(
                                v_flex()
                                    .gap_1()
                                    .child(div().text_xs().child("部门 / 团队"))
                                    .child(Input::new(&self.gh_directory_teams)),
                            )
                            .child(
                                h_flex().justify_end().child(
                                    Button::new("repo-team-directory-save")
                                        .outline()
                                        .small()
                                        .label("保存分类与团队目录")
                                        .disabled(self.busy)
                                        .on_click(cx.listener(|this, _, _, cx| this.save_team_directory(cx))),
                                ),
                            ),
                    )
                },
            )
            .when(self.inventory.is_some() && self.team_form == Some(true), |body| {
                body.child(
                    crate::design::surface(cx)
                        .gap_3()
                        .child(div().font_semibold().child("推荐 GitHub 应用"))
                        .child(crate::design::section_label(
                            "保存后将写入共享仓库，成员同步后可自行选择是否订阅。",
                            cx,
                        ))
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w(px(220.0))
                                        .gap_1()
                                        .child(div().text_xs().child("GitHub 项目"))
                                        .child(Input::new(&self.gh_team_repo)),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w(px(160.0))
                                        .gap_1()
                                        .child(div().text_xs().child("团队显示名称"))
                                        .child(Input::new(&self.gh_team_name)),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w(px(220.0))
                                        .gap_1()
                                        .child(div().text_xs().child("Release 资产匹配规则"))
                                        .child(Input::new(&self.gh_team_pattern)),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w(px(220.0))
                                        .gap_1()
                                        .child(div().text_xs().child("安装方式"))
                                        .child(Input::new(&self.gh_team_mode)),
                                ),
                        )
                        .when(
                            self.gh_team_mode.read(cx).value() == "portable-zip"
                                || self.gh_team_mode.read(cx).value() == "standalone-exe",
                            |body| {
                                body.child(
                                    v_flex()
                                        .gap_1()
                                        .child(div().text_xs().child("包内启动路径"))
                                        .child(Input::new(&self.gh_team_entrypoint)),
                                )
                            },
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w(px(180.0))
                                        .gap_1()
                                        .child(div().text_xs().child("分类 ID"))
                                        .child(Input::new(&self.gh_team_category)),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w(px(180.0))
                                        .gap_1()
                                        .child(
                                            div()
                                                .text_xs()
                                                .child("团队策略 · required / recommended / optional"),
                                        )
                                        .child(Input::new(&self.gh_team_policy)),
                                ),
                        )
                        .child(
                            v_flex()
                                .gap_1()
                                .child(div().text_xs().child("分配团队 ID · 逗号分隔"))
                                .child(Input::new(&self.gh_team_ids)),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w(px(180.0))
                                        .gap_1()
                                        .child(div().text_xs().child("最低允许版本 · SemVer"))
                                        .child(Input::new(&self.gh_team_minimum)),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .min_w(px(180.0))
                                        .gap_1()
                                        .child(div().text_xs().child("推荐版本 · SemVer"))
                                        .child(Input::new(&self.gh_team_recommended)),
                                ),
                        )
                        .child(
                            v_flex()
                                .gap_1()
                                .child(div().text_xs().child("团队说明"))
                                .child(Input::new(&self.gh_team_description)),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_wrap()
                                .justify_between()
                                .items_center()
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child("使用稳定版，ZIP 去掉一层目录，更新时不额外保留目录。"),
                                )
                                .child(
                                    Button::new("repo-team-save")
                                        .primary()
                                        .icon(IconName::Plus)
                                        .label("保存团队推荐")
                                        .disabled(self.busy)
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.save_team_recommendation(cx)),
                                        ),
                                ),
                        ),
                )
            })
            .when(
                self.inventory.is_some() && count == 0 && self.team_form.is_none(),
                |body| {
                    body.child(crate::design::empty(
                        IconName::Github,
                        "暂无团队推荐",
                        "添加推荐后，成员可在 GitHub 订阅页查看并按需安装。",
                        cx,
                    ))
                },
            )
            .child(team_rows)
    }
    fn render_repository_app(&self, app: &RepositoryApp, cx: &mut Context<Self>) -> impl IntoElement {
        let expanded = self.expanded_repo_app.as_deref() == Some(&app.folder);
        let expand_id = app.folder.clone();
        let removal_app = app.clone();
        let publish_app = app.clone();
        let repair_app = app.clone();
        let mut versions = v_flex().w_full().min_w_0().flex_shrink_0().gap_1();
        for (index, version) in app.versions.iter().enumerate() {
            let item = app.clone();
            let selected_version = version.clone();
            versions = versions.child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .py_2()
                    .px_3()
                    .items_center()
                    .child(
                        Icon::new(IconName::Folder)
                            .small()
                            .text_color(cx.theme().muted_foreground),
                    )
                    .child(div().text_sm().font_semibold().child(format!("v{version}")))
                    .when(index == 0, |row| {
                        row.child(Tag::success().xsmall().outline().child("默认安装版本"))
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new(SharedString::from(format!(
                            "remove-version-{}-{index}",
                            app.folder
                        )))
                        .ghost()
                        .small()
                        .icon(IconName::Delete)
                        .label("移除此版本…")
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.open_remove_dialog(item.clone(), Some(selected_version.clone()), window, cx)
                        })),
                    ),
            );
        }
        v_flex()
            .w_full()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .w_full()
                    .p_4()
                    .gap_3()
                    .items_center()
                    .flex_wrap()
                    .child(
                        h_flex()
                            .size(px(44.0))
                            .items_center()
                            .justify_center()
                            .rounded_lg()
                            .bg(cx.theme().secondary)
                            .child(
                                Icon::new(if app.kind == AppKind::UnityEditor {
                                    IconName::Cpu
                                } else {
                                    IconName::Folder
                                })
                                .large()
                                .text_color(cx.theme().primary),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(150.0))
                            .gap_1()
                            .child(div().text_base().font_semibold().child(app.name.clone()))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(format!("{} · {} 个版本", app.id, app.versions.len())),
                            ),
                    )
                    .child(
                        Button::new(SharedString::from(format!("repo-expand-{}", app.folder)))
                            .outline()
                            .small()
                            .icon(if expanded {
                                IconName::ChevronUp
                            } else {
                                IconName::ChevronDown
                            })
                            .label("版本")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.expanded_repo_app =
                                    if this.expanded_repo_app.as_deref() == Some(&expand_id) {
                                        None
                                    } else {
                                        Some(expand_id.clone())
                                    };
                                cx.notify();
                            })),
                    )
                    .when(app.kind == AppKind::UnityEditor, |row| {
                        row.child(
                            Button::new(SharedString::from(format!("repair-unity-{}", app.folder)))
                                .outline()
                                .small()
                                .icon(IconName::RefreshCw)
                                .label("重新识别模块…")
                                .disabled(self.busy || self.inventory_loading)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_unity_repair_dialog(repair_app.clone(), window, cx)
                                })),
                        )
                    })
                    .when(app.kind == AppKind::Portable, |row| {
                        row.child(
                            Button::new(SharedString::from(format!("repo-publish-{}", app.folder)))
                                .outline()
                                .small()
                                .icon(IconName::Plus)
                                .label("发布新版本")
                                .disabled(self.busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.p_id.update(cx, |input, cx| {
                                        input.set_value(publish_app.id.clone(), window, cx)
                                    });
                                    this.p_name.update(cx, |input, cx| {
                                        input.set_value(publish_app.name.clone(), window, cx)
                                    });
                                    this.p_version
                                        .update(cx, |input, cx| input.set_value("", window, cx));
                                    this.p_input
                                        .update(cx, |input, cx| input.set_value("", window, cx));
                                    this.p_entrypoint
                                        .update(cx, |input, cx| input.set_value("", window, cx));
                                    this.portable_step = 0;
                                    this.tab = PackTab::Portable;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        Button::new(SharedString::from(format!("remove-app-{}", app.folder)))
                            .ghost()
                            .small()
                            .icon(IconName::Delete)
                            .label("移除应用…")
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.open_remove_dialog(removal_app.clone(), None, window, cx)
                            })),
                    ),
            )
            .when(expanded, |panel| {
                panel.child(
                    div()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .p_2()
                        .child(versions),
                )
            })
    }

    fn open_remove_dialog(
        &mut self,
        app: RepositoryApp,
        version: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.inventory_loading {
            return;
        }
        let Some(inventory) = &self.inventory else {
            return;
        };
        let key = sanitize_user_path(&self.c_sign_key.read(cx).value());
        if inventory.signed && key.is_empty() {
            self.output_log = Some((
                false,
                "请先填写上方的原签名私钥。已签名仓库不会降级为无签名索引。".into(),
            ));
            cx.notify();
            return;
        }
        let request = RemovePublishedRequest {
            repository: inventory.root.clone(),
            folder: app.folder.clone(),
            expected_manifest_sha256: app.manifest_sha256.clone(),
            version,
            signing_key: (!key.is_empty()).then(|| PathBuf::from(key)),
        };
        let owner = cx.entity().downgrade();
        let view = cx.new(|_| RemoveDialog {
            owner,
            request,
            app,
            acknowledged: false,
        });
        window.open_dialog(cx, move |dialog, window, _| {
            dialog
                .title("移除已发布内容")
                .width(px(
                    (f32::from(window.viewport_size().width) - 64.0).clamp(360.0, 620.0)
                ))
                .overlay_closable(false)
                .on_ok(|_, _, _| false)
                .child(view.clone())
        });
    }
}

struct RemoveDialog {
    owner: WeakEntity<PackagerView>,
    request: RemovePublishedRequest,
    app: RepositoryApp,
    acknowledged: bool,
}
impl Render for RemoveDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let all = self.request.version.is_none() || self.app.versions.len() == 1;
        let target = match &self.request.version {
            Some(version) => format!("{} · v{version}", self.app.name),
            None => format!("{} · 全部 {} 个版本", self.app.name, self.app.versions.len()),
        };
        v_flex().w_full().min_w_0().flex_shrink_0().gap_4()
            .child(h_flex().gap_3().items_center()
                .child(Icon::new(IconName::TriangleAlert).text_color(cx.theme().warning))
                .child(div().text_lg().font_semibold().child(target)))
            .child(div().text_sm().child(if all {
                "确认后，该应用将从仓库应用库下架，不再向新客户端提供安装。已安装的应用不受影响。"
            } else { "确认后，此版本将从发布清单移除。若它是默认版本，仓库会使用剩余版本中的首个版本。" }))
            .when(self.request.version.is_some() && all, |body| body.child(Tag::warning().small().child("这是最后一个版本，应用也将下架")))
            .child(v_flex().p_3().gap_2().rounded_lg().bg(cx.theme().secondary)
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child("目标仓库"))
                .child(div().text_sm().child(self.request.repository.display().to_string()))
                .child(div().text_xs().child(format!("应用 ID：{}", self.app.id))))
            .child(div().text_xs().text_color(cx.theme().muted_foreground)
                .child("保留历史安装包与不可变清单，避免破坏正在下载的客户端；原发布元数据将备份到仓库的 .drydock-trash。此操作不会释放安装包空间。"))
            .child(Checkbox::new("confirm-unpublish-ack").label("我确认移除以上发布内容，并了解不会卸载本机应用")
                .checked(self.acknowledged).on_change(cx.listener(|this, value, _, cx| { this.acknowledged = *value; cx.notify(); })))
            .child(h_flex().justify_end().gap_2()
                .child(Button::new("cancel-unpublish").outline().label("取消").on_click(|_, window, cx| window.close_dialog(cx)))
                .child(Button::new("confirm-unpublish").danger().icon(IconName::Delete).label("确认移除").disabled(!self.acknowledged)
                    .on_click(cx.listener(|this, _, window, cx| {
                        if !this.acknowledged { return; }
                        let request = this.request.clone();
                        let accepted = this.owner.update(cx, |view, cx| {
                            if view.busy { return false; }
                            let valid = view.inventory.as_ref().is_some_and(|inventory| inventory.root == request.repository
                                && inventory.apps.iter().any(|app| app.folder == request.folder && app.manifest_sha256 == request.expected_manifest_sha256));
                            if !valid { view.output_log = Some((false, "仓库选择或内容已变化，请重新读取后操作。".into())); cx.notify(); return true; }
                            view.run_bg(move || remove_published(&request).map(|result| format!(
                                "{}。剩余 {} 个版本。安装包未删除。\n元数据备份：{}",
                                if result.app_removed { "应用已下架" } else { "版本已移除" }, result.remaining_versions, result.backup_dir.display()
                            )).map_err(|e| e.to_string()), cx);
                            true
                        }).unwrap_or(true);
                        if accepted { window.close_dialog(cx); }
                    }))))
    }
}
