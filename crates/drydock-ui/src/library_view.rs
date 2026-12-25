//! Searchable application library. Cards and rows share exactly the same actions.
use super::{
    ActiveTheme, AppKind, Arc, BTreeSet, Button, ButtonVariants, CatalogAppEntry, ClipboardItem, Context,
    Disableable, DrydockApp, FluentBuilder, Icon, IconName, Input, InstalledFilter, InstalledSort,
    InteractiveElement, IntoElement, NavTab, ParentElement, SettingsSection, SharedString, Sizable,
    StoreFilter, Styled, StyledExt, WindowExt, div, h_flex, img, matches_pinyin_query,
    open_folder_in_file_manager, px, v_flex,
};
use crate::design;
use std::cmp::Reverse;

impl DrydockApp {
    pub(super) fn render_installed_home_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_library(true, cx)
    }
    pub(super) fn render_store_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_library(false, cx)
    }

    fn render_library(&self, local: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let all = if local {
            self.collect_catalog_entries()
        } else {
            self.snapshot.catalog_apps.clone()
        };
        let pinned = |id: &str| {
            self.snapshot
                .config
                .pinned_quick_keys
                .iter()
                .any(|key| key == &format!("drydock:{id}"))
        };
        let updates = |entry: &CatalogAppEntry| self.snapshot.app_has_update(&entry.summary.id);
        let query = if local {
            self.search_query.trim()
        } else {
            self.store_search_query.trim()
        };
        let mut entries: Vec<_> = all
            .iter()
            .filter(|entry| {
                let app = &entry.summary;
                let installed = self.snapshot.state.installed.contains_key(&app.id);
                let visible = if local {
                    installed
                        && match self.installed_filter {
                            InstalledFilter::All => true,
                            InstalledFilter::Pinned => pinned(&app.id),
                            InstalledFilter::Updates => updates(entry),
                        }
                } else {
                    match self.store_filter {
                        StoreFilter::All => true,
                        StoreFilter::Installed => installed,
                        StoreFilter::NotInstalled => !installed,
                        StoreFilter::Updatable => updates(entry),
                    }
                };
                visible
                    && self.library_kind.is_none_or(|kind| kind == app.kind)
                    && (local
                        || self
                            .source_filter
                            .as_ref()
                            .is_none_or(|id| id == &entry.source_id))
                    && (local
                        || self
                            .category_filter
                            .as_ref()
                            .is_none_or(|category| category == &app.category))
                    && matches_pinyin_query(
                        query,
                        &app.name,
                        &[
                            &app.id,
                            &app.category,
                            &app.summary,
                            &entry.source_name,
                            &app.tags.join(" "),
                        ],
                    )
            })
            .collect();
        entries.sort_by_cached_key(|entry| {
            let recent = if local && self.installed_sort == InstalledSort::Recent {
                self.snapshot
                    .state
                    .launch_history
                    .get(&format!("drydock:{}", entry.summary.id))
                    .map_or(0, |history| history.last_launched_at.timestamp_millis())
            } else {
                0
            };
            (
                local && !pinned(&entry.summary.id),
                Reverse(recent),
                entry.summary.name.to_lowercase(),
            )
        });
        let installed_count = self.snapshot.state.installed.len();
        let update_count = all.iter().filter(|entry| updates(entry)).count();
        let mut tabs = h_flex().gap_1().items_center().flex_wrap();
        if local {
            for (id, title, filter) in [
                (
                    "home-filter-all",
                    format!("全部 {installed_count}"),
                    InstalledFilter::All,
                ),
                ("home-filter-pinned", "已置顶".into(), InstalledFilter::Pinned),
                (
                    "home-filter-updates",
                    format!("可更新 {update_count}"),
                    InstalledFilter::Updates,
                ),
            ] {
                tabs = tabs.child(
                    Button::new(id)
                        .ghost()
                        .small()
                        .label(title)
                        .when(self.installed_filter == filter, |button| {
                            button
                                .bg(cx.theme().accent)
                                .text_color(cx.theme().accent_foreground)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.installed_filter = filter;
                            cx.notify();
                        })),
                );
            }
        } else {
            for (id, title, filter) in [
                ("f-st-all", "全部应用", StoreFilter::All),
                ("f-st-uninst", "未安装", StoreFilter::NotInstalled),
                ("f-st-inst", "已安装", StoreFilter::Installed),
                ("f-st-upd", "可更新", StoreFilter::Updatable),
            ] {
                tabs = tabs.child(
                    Button::new(id)
                        .ghost()
                        .small()
                        .label(title)
                        .when(self.store_filter == filter, |button| {
                            button
                                .bg(cx.theme().accent)
                                .text_color(cx.theme().accent_foreground)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.store_filter = filter;
                            cx.notify();
                        })),
                );
            }
        }
        let filter_active = self.library_kind.is_some()
            || (!local && (self.source_filter.is_some() || self.category_filter.is_some()));
        let mut filters = v_flex()
            .gap_3()
            .p_4()
            .rounded_lg()
            .bg(cx.theme().secondary)
            .border_1()
            .border_color(cx.theme().border);
        let mut kind_row = h_flex()
            .gap_1()
            .items_center()
            .flex_wrap()
            .child(design::section_label("类型", cx).w(px(42.0)));
        for (id, name, kind) in [
            ("kind-all", "全部", None),
            ("kind-unity", "Unity 编辑器", Some(AppKind::UnityEditor)),
            ("kind-portable", "便携应用", Some(AppKind::Portable)),
            ("kind-native", "安装程序", Some(AppKind::Installer)),
        ] {
            kind_row = kind_row.child(
                Button::new(id)
                    .ghost()
                    .small()
                    .label(name)
                    .when(self.library_kind == kind, |button| {
                        button
                            .bg(cx.theme().accent)
                            .text_color(cx.theme().accent_foreground)
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.library_kind = kind;
                        cx.notify();
                    })),
            );
        }
        filters = filters.child(kind_row);
        if !local {
            let sources: std::collections::BTreeMap<_, _> = all
                .iter()
                .map(|entry| (entry.source_id.clone(), entry.source_name.clone()))
                .collect();
            let categories: BTreeSet<_> = all
                .iter()
                .map(|entry| entry.summary.category.clone())
                .filter(|name| !name.is_empty())
                .collect();
            let mut sources_row = h_flex()
                .gap_1()
                .items_center()
                .flex_wrap()
                .child(design::section_label("仓库", cx).w(px(42.0)))
                .child(
                    Button::new("f-src-all")
                        .ghost()
                        .small()
                        .label("全部")
                        .when(self.source_filter.is_none(), |button| {
                            button.bg(cx.theme().accent)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.source_filter = None;
                            cx.notify();
                        })),
                );
            for (id, name) in sources {
                let active = self.source_filter.as_deref() == Some(&id);
                sources_row = sources_row.child(
                    Button::new(SharedString::from(format!("f-src-{id}")))
                        .ghost()
                        .small()
                        .label(name)
                        .when(active, |button| button.bg(cx.theme().accent))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.source_filter = Some(id.clone());
                            cx.notify();
                        })),
                );
            }
            let mut categories_row = h_flex()
                .gap_1()
                .items_center()
                .flex_wrap()
                .child(design::section_label("分类", cx).w(px(42.0)))
                .child(
                    Button::new("f-cat-all")
                        .ghost()
                        .small()
                        .label("全部")
                        .when(self.category_filter.is_none(), |button| {
                            button.bg(cx.theme().accent)
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.category_filter = None;
                            cx.notify();
                        })),
                );
            for name in categories {
                let active = self.category_filter.as_deref() == Some(&name);
                categories_row = categories_row.child(
                    Button::new(SharedString::from(format!("f-cat-{name}")))
                        .ghost()
                        .small()
                        .label(name.clone())
                        .when(active, |button| button.bg(cx.theme().accent))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.category_filter = Some(name.clone());
                            cx.notify();
                        })),
                );
            }
            filters = filters.child(sources_row).child(categories_row);
        }
        let mut grid = div()
            .w_full()
            .min_w_0()
            .grid()
            .grid_cols(if self.grid_view { self.grid_columns } else { 1 })
            .gap_4();
        for entry in &entries {
            grid = grid.child(self.render_app_card(entry, local, cx));
        }
        let none = entries.is_empty();
        let (empty_title, empty_detail) = if local && installed_count == 0 {
            (
                "把常用工具放进工作区",
                "从团队仓库安装应用，或者在「本机应用」中添加你已有的工具。",
            )
        } else if !local && all.is_empty() {
            (
                "连接仓库，发现团队应用",
                "添加本地目录、内网共享或 HTTP 仓库。已有应用在离线时仍可启动。",
            )
        } else {
            (
                "没有找到匹配的应用",
                "试试名称、拼音或首字母，也可以清除筛选后查看全部应用。",
            )
        };
        v_flex()
            .w_full()
            .gap_6()
            .child(
                h_flex()
                    .w_full()
                    .gap_4()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .child(design::heading(
                        if local { "我的应用" } else { "发现应用" },
                        if local {
                            "你的工具，随时就绪。"
                        } else {
                            "从团队仓库安装工具与 Unity 编辑器。"
                        },
                        cx,
                    ))
                    .child(
                        Button::new("library-primary")
                            .primary()
                            .icon(if local {
                                IconName::Plus
                            } else {
                                IconName::RefreshCw
                            })
                            .label(if local { "发现新应用" } else { "同步应用" })
                            .disabled(!local && self.refreshing)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if local {
                                    this.reset_store_filters(window, cx);
                                    this.navigate(NavTab::Store, cx);
                                } else {
                                    this.trigger_refresh(cx);
                                }
                            })),
                    ),
            )
            .child(
                v_flex()
                    .gap_4()
                    .child(
                        h_flex()
                            .w_full()
                            .gap_3()
                            .items_center()
                            .flex_wrap()
                            .child(
                                div().flex_1().min_w(px(220.0)).child(
                                    Input::new(if local {
                                        &self.search_input
                                    } else {
                                        &self.store_search_input
                                    })
                                    .prefix(Icon::new(IconName::Search).small())
                                    .cleanable(true),
                                ),
                            )
                            .child(
                                Button::new("library-filters")
                                    .outline()
                                    .small()
                                    .icon(IconName::Settings2)
                                    .label(if filter_active {
                                        "筛选 · 已启用"
                                    } else {
                                        "筛选"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.library_filters_open = !this.library_filters_open;
                                        cx.notify();
                                    })),
                            )
                            .when(local, |row| {
                                row.child(
                                    Button::new("home-sort")
                                        .ghost()
                                        .small()
                                        .icon(IconName::ArrowDown)
                                        .label(if self.installed_sort == InstalledSort::Recent {
                                            "最近使用"
                                        } else {
                                            "名称排序"
                                        })
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.installed_sort =
                                                if this.installed_sort == InstalledSort::Recent {
                                                    InstalledSort::Name
                                                } else {
                                                    InstalledSort::Recent
                                                };
                                            cx.notify();
                                        })),
                                )
                            })
                            .child(self.render_view_toggle(cx)),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap_3()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .child(tabs)
                            .child(design::section_label(format!("{} 个结果", entries.len()), cx)),
                    )
                    .when(self.library_filters_open, |body| body.child(filters))
                    .when(filter_active || !query.is_empty(), |body| {
                        body.child(
                            Button::new("library-clear")
                                .ghost()
                                .small()
                                .icon(IconName::Close)
                                .label("清除搜索与筛选")
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.library_kind = None;
                                    if local {
                                        this.reset_installed_filters(window, cx);
                                    } else {
                                        this.reset_store_filters(window, cx);
                                    }
                                })),
                        )
                    }),
            )
            .when(!none, |body| body.child(grid))
            .when(none, |body| {
                body.child(
                    design::surface(cx)
                        .child(design::empty(IconName::Inbox, empty_title, empty_detail, cx))
                        .child(
                            h_flex()
                                .gap_2()
                                .justify_center()
                                .pb_4()
                                .child(
                                    Button::new("library-empty-action")
                                        .outline()
                                        .label(if local && installed_count == 0 {
                                            "浏览应用库"
                                        } else {
                                            "清除筛选"
                                        })
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.library_kind = None;
                                            if local && this.snapshot.state.installed.is_empty() {
                                                this.navigate(NavTab::Store, cx);
                                            } else if local {
                                                this.reset_installed_filters(window, cx);
                                            } else {
                                                this.reset_store_filters(window, cx);
                                            }
                                        })),
                                )
                                .child(
                                    Button::new("library-empty-sources")
                                        .ghost()
                                        .label("连接仓库")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.settings_section = SettingsSection::Repositories;
                                            this.navigate(NavTab::Settings, cx);
                                        })),
                                ),
                        ),
                )
            })
    }

    pub(super) fn render_app_card(
        &self,
        entry: &CatalogAppEntry,
        _: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let app = &entry.summary;
        let installed = self.snapshot.state.installed.get(&app.id);
        let busy = self.app_is_busy(&app.id);
        let update = self.snapshot.app_has_update(&app.id);
        let pin = self
            .snapshot
            .config
            .pinned_quick_keys
            .contains(&format!("drydock:{}", app.id));
        let icon_source = installed
            .map(|item| {
                self.snapshot
                    .installed_app_icon_path(self.engine.layout(), &app.id, item)
            })
            .unwrap_or_else(|| self.snapshot.catalog_icon_path(&app.id));
        let native = icon_source
            .as_deref()
            .and_then(|path| self.icon_cache.get(path, &self.snapshot.file_icons));
        let glyph = if app.kind == AppKind::UnityEditor {
            IconName::Cpu
        } else {
            IconName::SquareTerminal
        };
        let icon = h_flex()
            .size(px(if self.grid_view { 48.0 } else { 40.0 }))
            .rounded_lg()
            .items_center()
            .justify_center()
            .bg(cx.theme().accent)
            .flex_shrink_0()
            .map(|icon| match native {
                Some(image) => icon.child(img(image).size(px(28.0))),
                None => icon.child(Icon::new(glyph).large().text_color(cx.theme().primary)),
            });
        let status = if busy {
            "处理中"
        } else if update {
            "可更新"
        } else if installed.is_some() {
            "已安装"
        } else {
            "可安装"
        };
        let tone = if update {
            cx.theme().warning
        } else if installed.is_some() {
            cx.theme().primary
        } else {
            cx.theme().muted_foreground
        };
        let action_entry = entry.clone();
        let mut actions = h_flex().min_w_0().gap_2().flex_wrap().items_center();
        actions = actions.child(
            Button::new(SharedString::from(format!("primary-{}", app.id)))
                .primary()
                .small()
                .when(self.grid_view, |button| button.flex_1())
                .icon(if busy {
                    IconName::ArrowDown
                } else if installed.is_some() {
                    IconName::Play
                } else {
                    IconName::Plus
                })
                .label(if busy {
                    "查看任务"
                } else if installed.is_some() && app.kind == AppKind::Installer {
                    "本机入口"
                } else if installed.is_some() {
                    "启动"
                } else {
                    "安装"
                })
                .disabled(!busy && installed.is_none() && !self.snapshot.manifests.contains_key(&app.id))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if this.app_is_busy(&action_entry.summary.id) {
                        this.navigate(NavTab::Tasks, cx);
                    } else if this
                        .snapshot
                        .state
                        .installed
                        .contains_key(&action_entry.summary.id)
                    {
                        if this.snapshot.state.installed.get(&action_entry.summary.id)
                            .is_some_and(|installed| installed.entrypoint_rel.is_none()) {
                            this.navigate(NavTab::LocalApps, cx);
                            this.status_toast = Some("该应用由系统安装器管理。请在本机应用中选择开始菜单入口，或添加实际启动文件；无需重新安装。".into());
                            cx.notify();
                        } else {
                            this.trigger_launch(action_entry.summary.id.clone(), cx);
                        }
                    } else {
                        this.open_install_dialog(&action_entry, window, cx);
                    }
                })),
        );
        if update {
            let target = entry.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("upgrade-{}", app.id)))
                    .outline()
                    .small()
                    .icon(IconName::ArrowUp)
                    .tooltip(format!("更新至 {}", app.latest_version))
                    .disabled(busy)
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.open_install_dialog(&target, window, cx)),
                    ),
            );
        }
        let detail_id = app.id.clone();
        actions = actions.child(
            Button::new(SharedString::from(format!("more-{}", app.id)))
                .ghost()
                .small()
                .icon(IconName::Ellipsis)
                .tooltip("应用详情与管理")
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.expanded_app_menu = Some(detail_id.clone());
                    this.show_operation_dialog(window, cx);
                    cx.notify();
                })),
        );
        let key = format!("drydock:{}", app.id);
        let pin_button = Button::new(SharedString::from(format!("pin-{}", app.id)))
            .ghost()
            .xsmall()
            .icon(if pin { IconName::StarOff } else { IconName::Star })
            .tooltip(if pin { "取消置顶" } else { "置顶应用" })
            .disabled(installed.is_none() || busy)
            .on_click(cx.listener(move |this, _, _, _| {
                let engine = Arc::clone(&this.engine);
                let key = key.clone();
                this.tokio.spawn(async move {
                    if let Err(error) = engine.toggle_pin_quick_key(&key).await {
                        engine.set_notice(Some(error.to_string())).await;
                    }
                });
            }));
        let title = v_flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(
                div()
                    .text_base()
                    .font_semibold()
                    .truncate()
                    .child(app.name.clone()),
            )
            .child(design::section_label(
                if app.kind == AppKind::UnityEditor {
                    "Unity Editor".into()
                } else if app.category.is_empty() {
                    "应用工具".into()
                } else {
                    app.category.clone()
                },
                cx,
            ));
        let version = installed.map_or(app.latest_version.as_str(), |installed| {
            installed.version.as_str()
        });
        let mut card = v_flex()
            .id(SharedString::from(format!("app-card-{}", app.id)))
            .min_w_0()
            .w_full()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .hover(|style| style.border_color(cx.theme().primary))
            .overflow_hidden();
        if self.grid_view {
            card = card
                .child(
                    v_flex()
                        .p_5()
                        .gap_4()
                        .h(px(196.0))
                        .child(
                            h_flex()
                                .gap_3()
                                .items_center()
                                .child(icon)
                                .child(div().flex_1())
                                .child(design::badge(status, tone, cx))
                                .child(pin_button),
                        )
                        .child(title)
                        .child(
                            div()
                                .min_h(px(36.0))
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .overflow_hidden()
                                .child(if app.summary.is_empty() {
                                    if app.kind == AppKind::UnityEditor {
                                        "编辑器与可选平台组件，按需安装。"
                                    } else {
                                        "来自团队应用仓库的开发工具。"
                                    }
                                    .to_owned()
                                } else {
                                    app.summary.clone()
                                }),
                        ),
                )
                .child(
                    v_flex()
                        .px_5()
                        .pb_4()
                        .gap_3()
                        .child(
                            h_flex()
                                .gap_2()
                                .justify_between()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .child(entry.source_name.clone()),
                                )
                                .child(div().text_xs().child(format!("v{version}"))),
                        )
                        .child(actions.w_full()),
                );
        } else {
            card = card.child(
                h_flex()
                    .p_4()
                    .gap_4()
                    .items_center()
                    .child(icon)
                    .child(title)
                    .child(
                        div()
                            .w(px(110.0))
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .truncate()
                            .child(format!("v{version}")),
                    )
                    .child(design::badge(status, tone, cx))
                    .child(pin_button)
                    .child(actions),
            );
        }
        card
    }

    pub(super) fn render_app_details(
        &self,
        entry: &CatalogAppEntry,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let app = &entry.summary;
        let installed = self.snapshot.state.installed.get(&app.id);
        let busy = self.app_is_busy(&app.id);
        let update_entry = entry.clone();
        let install_label = if installed.is_none() {
            "配置安装"
        } else if app.kind == AppKind::UnityEditor {
            "选择安装模块"
        } else {
            "重新安装 / 更新"
        };
        let mut body = v_flex()
            .gap_4()
            .w_full()
            .child(design::heading(
                app.name.clone(),
                format!("{} · {}", app.id, entry.source_name),
                cx,
            ))
            .child(
                div()
                    .text_sm()
                    .text_color(cx.theme().muted_foreground)
                    .child(app.summary.clone()),
            )
            .child(
                h_flex()
                    .gap_3()
                    .flex_wrap()
                    .child(design::badge(
                        format!("仓库版本 {}", app.latest_version),
                        cx.theme().primary,
                        cx,
                    ))
                    .when_some(installed, |row, installed| {
                        row.child(design::badge(
                            format!("已安装 {}", installed.version),
                            cx.theme().muted_foreground,
                            cx,
                        ))
                    }),
            )
            .child(
                Button::new("details-install")
                    .primary()
                    .label(install_label)
                    .disabled(busy || !self.snapshot.manifests.contains_key(&app.id))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        window.close_dialog(cx);
                        this.expanded_app_menu = None;
                        this.open_install_dialog(&update_entry, window, cx);
                    })),
            );
        if let Some(installed) = installed {
            let dir = self.engine.layout().resolve_stored_path(&installed.install_dir);
            let open = dir.clone();
            let copy = dir.display().to_string();
            let reloc_id = app.id.clone();
            let reloc_name = app.name.clone();
            let reloc_path = copy.clone();
            let remove_id = app.id.clone();
            let package_id = app.id.clone();
            body = body
                .child(
                    design::surface(cx)
                        .child(design::section_label("安装位置", cx))
                        .child(div().text_sm().child(copy.clone()))
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    Button::new("details-open-dir")
                                        .outline()
                                        .small()
                                        .icon(IconName::FolderOpen)
                                        .label("打开目录")
                                        .on_click(move |_, _, _| open_folder_in_file_manager(&open)),
                                )
                                .child(
                                    Button::new("details-copy-path")
                                        .ghost()
                                        .small()
                                        .label("复制路径")
                                        .on_click(move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                                        }),
                                )
                                .when(app.kind != AppKind::Installer, |row| {
                                    row.child(
                                        Button::new("details-relocate")
                                            .ghost()
                                            .small()
                                            .label("迁移位置")
                                            .disabled(busy)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                window.close_dialog(cx);
                                                this.expanded_app_menu = None;
                                                this.open_relocate_dialog(
                                                    reloc_id.clone(),
                                                    reloc_name.clone(),
                                                    reloc_path.clone(),
                                                    window,
                                                    cx,
                                                );
                                            })),
                                    )
                                }),
                        ),
                )
                .when(app.kind == AppKind::Portable, |body| {
                    body.child(
                        Button::new("details-publish")
                            .outline()
                            .label("打包到内部仓库")
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let engine = Arc::clone(&this.engine);
                                let id = package_id.clone();
                                this.status_toast = Some("正在将已安装应用打包到内部仓库…".into());
                                this.tokio.spawn(async move {
                                    let notice = match engine.pack_installed_app_to_repository(&id).await {
                                        Ok(path) => format!("已发布：{}", path.display()),
                                        Err(error) => format!("发布失败：{error}"),
                                    };
                                    engine.set_notice(Some(notice)).await;
                                });
                                cx.notify();
                            })),
                    )
                })
                .child(
                    h_flex()
                        .pt_3()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .justify_between()
                        .items_center()
                        .child(design::section_label("危险操作需要再次确认", cx))
                        .child(
                            Button::new("details-uninstall")
                                .danger()
                                .small()
                                .label(if app.kind == AppKind::Installer {
                                    "移除管理记录…"
                                } else {
                                    "卸载应用…"
                                })
                                .disabled(busy)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    window.close_dialog(cx);
                                    this.expanded_app_menu = None;
                                    this.trigger_uninstall(remove_id.clone(), window, cx);
                                })),
                        ),
                );
        }
        body
    }
}
