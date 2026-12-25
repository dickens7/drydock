//! Searchable application library. Cards and rows share exactly the same actions.
use super::{
    ActiveTheme, AppKind, Arc, BTreeSet, Button, ButtonVariants, CatalogAppEntry, ClipboardItem, Context,
    Disableable, DrydockApp, FluentBuilder, Icon, IconName, Input, InstalledFilter, InstalledSort,
    InteractiveElement, IntoElement, NavTab, ParentElement, SharedString, Sizable, StoreFilter, Styled,
    StyledExt, WindowExt, div, h_flex, img, matches_pinyin_query, open_folder_in_file_manager, px, v_flex,
};
use crate::design;
use gpui_kit::StatefulInteractiveElement;
use gpui_kit::component::scroll::ScrollableElement;
use std::cmp::Reverse;

fn monogram(name: &str) -> String {
    let mut words = name
        .split(|c: char| !c.is_alphanumeric())
        .filter_map(|word| word.chars().next());
    let Some(first) = words.next() else {
        return "?".into();
    };
    let mut mark = first.to_string();
    if first.is_ascii()
        && let Some(next) = words.next()
        && next.is_ascii()
    {
        mark.push(next);
    }
    mark.make_ascii_uppercase();
    mark
}

fn icon_tone(id: &str, dark: bool) -> gpui_kit::Hsla {
    let palette = if dark {
        [0x8eb7ff, 0xc7a6ff, 0x6edfd0, 0xffb78b, 0xff96bd, 0x81d7ff]
    } else {
        [0x265bcd, 0x7345be, 0x087969, 0xb44b17, 0xb13469, 0x08699c]
    };
    let seed = id.bytes().fold(7_usize, |n, b| n.wrapping_mul(33) ^ (b as usize));
    let seed = seed ^ (seed >> 11);
    gpui_kit::rgb(palette[seed % palette.len()]).into()
}

impl DrydockApp {
    pub(super) fn render_installed_home_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_library(true, cx)
    }
    pub(super) fn render_store_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        self.render_library(false, cx)
    }

    fn library_results<'a>(
        &self,
        all: &'a [CatalogAppEntry],
        local: bool,
        query: &str,
    ) -> Vec<&'a CatalogAppEntry> {
        let pinned = |id: &str| {
            self.snapshot
                .config
                .pinned_quick_keys
                .contains(&format!("drydock:{id}"))
        };
        let updates = |entry: &CatalogAppEntry| self.snapshot.app_has_update(&entry.summary.id);
        let kind = if local { self.library_kind } else { self.store_kind };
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
                    && kind.is_none_or(|kind| kind == app.kind)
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
        entries
    }

    /// Enter previews a unique result. Launching or installing still needs an explicit action.
    pub(super) fn review_result(&mut self, local: bool, w: &mut gpui_kit::Window, cx: &mut Context<Self>) {
        let query = if local {
            self.search_query.trim()
        } else {
            self.store_search_query.trim()
        };
        if query.is_empty() {
            return;
        }
        let entries = if local {
            self.collect_catalog_entries()
        } else {
            self.snapshot.catalog_apps.clone()
        };
        let results = self.library_results(&entries, local, query);
        if let [entry] = results.as_slice() {
            self.expanded_app_menu = Some(entry.summary.id.clone());
            self.show_operation_dialog(w, cx);
            cx.notify();
        }
    }

    fn library_filters(&self, all: &[CatalogAppEntry], local: bool, cx: &mut Context<Self>) -> gpui_kit::Div {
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
                    .when(
                        (if local { self.library_kind } else { self.store_kind }) == kind,
                        |button| {
                            button
                                .bg(cx.theme().accent)
                                .text_color(cx.theme().accent_foreground)
                        },
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if local {
                            this.library_kind = kind;
                        } else {
                            this.store_kind = kind;
                        }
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

        filters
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
        let kind = if local { self.library_kind } else { self.store_kind };
        let query = if local {
            self.search_query.trim()
        } else {
            self.store_search_query.trim()
        };
        let entries = self.library_results(&all, local, query);
        let installed_count = self.snapshot.state.installed.len();
        let update_count = all.iter().filter(|entry| updates(entry)).count();
        let first = if local {
            installed_count == 0
        } else {
            all.is_empty()
        };
        let mut tabs = design::segment(cx);
        if local {
            let stars = all
                .iter()
                .filter(|e| {
                    pinned(&e.summary.id) && self.snapshot.state.installed.contains_key(&e.summary.id)
                })
                .count();
            for (id, name, value) in [
                (
                    "home-all",
                    format!("全部  {installed_count}"),
                    InstalledFilter::All,
                ),
                ("home-pinned", format!("置顶  {stars}"), InstalledFilter::Pinned),
                (
                    "home-updates",
                    format!("可更新  {update_count}"),
                    InstalledFilter::Updates,
                ),
            ] {
                tabs = tabs.child(
                    design::segment_button(id, name, self.installed_filter == value, cx).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.installed_filter = value;
                            cx.notify();
                        }),
                    ),
                );
            }
        } else {
            for (id, name, value) in [
                ("store-all", "全部", StoreFilter::All),
                ("store-new", "未安装", StoreFilter::NotInstalled),
                ("store-installed", "已安装", StoreFilter::Installed),
                ("store-updates", "可更新", StoreFilter::Updatable),
            ] {
                tabs = tabs.child(
                    design::segment_button(id, name, self.store_filter == value, cx).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.store_filter = value;
                            cx.notify();
                        },
                    )),
                );
            }
        }
        let count = usize::from(kind.is_some())
            + if local {
                0
            } else {
                usize::from(self.source_filter.is_some()) + usize::from(self.category_filter.is_some())
            };
        let filtered = count > 0 || !query.is_empty();
        let filters_open = self.library_filters_open;
        let title = if local { "我的应用" } else { "发现应用" };
        let primary = Button::new("library-primary")
            .primary()
            .icon(if local {
                IconName::Plus
            } else {
                IconName::RefreshCw
            })
            .label(if local { "发现应用" } else { "同步仓库" })
            .loading(!local && self.refreshing)
            .disabled(!local && self.refreshing)
            .on_click(cx.listener(move |this, _, w, cx| {
                if local {
                    this.reset_store_filters(w, cx);
                    this.navigate(NavTab::Store, cx);
                } else {
                    this.trigger_refresh(cx);
                }
            }));
        let heading = h_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap_3()
            .items_center()
            .child(div().text_2xl().font_bold().child(title))
            .when(!first, |h| {
                h.child(design::section_label(
                    if !query.is_empty() && entries.len() == 1 {
                        String::from("Enter 查看详情")
                    } else {
                        format!("{} 项", entries.len())
                    },
                    cx,
                ))
            })
            .child(div().flex_1())
            .when(!first, |bar| {
                bar.child(
                    div().w(px(if self.narrow_window { 252.0 } else { 312.0 })).child(
                        Input::new(if local {
                            &self.search_input
                        } else {
                            &self.store_search_input
                        })
                        .prefix(Icon::new(IconName::Search).small())
                        .cleanable(true),
                    ),
                )
                .child(primary)
            });
        let frame = v_flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .min_w_0()
            .gap_4()
            .child(heading);
        if first && query.is_empty() && count == 0 {
            return frame.child(
                v_flex()
                    .id("start-here")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scrollbar()
                    .child(self.library_start(local, cx)),
            );
        }
        let toolbar = h_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .items_center()
            .gap_2()
            .flex_wrap()
            .child(tabs)
            .child(div().flex_1())
            .when(filtered, |bar| {
                bar.child(
                    Button::new("library-reset")
                        .ghost()
                        .small()
                        .icon(IconName::Close)
                        .label("清除")
                        .tooltip("清除关键词和筛选")
                        .on_click(cx.listener(move |this, _, w, cx| {
                            if local {
                                this.reset_installed_filters(w, cx);
                            } else {
                                this.reset_store_filters(w, cx);
                            }
                        })),
                )
            })
            .when(local, |bar| {
                bar.child(
                    Button::new("library-sort")
                        .ghost()
                        .small()
                        .icon(IconName::SortAscending)
                        .label(if self.installed_sort == InstalledSort::Recent {
                            "最近使用"
                        } else {
                            "名称排序"
                        })
                        .tooltip("在最近使用和名称排序之间切换，置顶应用始终靠前")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.installed_sort = match this.installed_sort {
                                InstalledSort::Recent => InstalledSort::Name,
                                InstalledSort::Name => InstalledSort::Recent,
                            };
                            cx.notify();
                        })),
                )
            })
            .child(
                Button::new("library-filters")
                    .ghost()
                    .small()
                    .icon(IconName::Settings2)
                    .label(if count > 0 {
                        format!("筛选 {count}")
                    } else {
                        "筛选".into()
                    })
                    .when(filters_open || count != 0, |b| {
                        b.bg(cx.theme().accent).text_color(cx.theme().accent_foreground)
                    })
                    .aria_expanded(filters_open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.library_filters_open = !this.library_filters_open;
                        cx.notify();
                    })),
            )
            .child(self.render_view_toggle(cx));
        let mut results = v_flex().w_full().min_w_0().flex_shrink_0().pb_6().gap_3();
        if filters_open {
            let filters = self.library_filters(&all, local, cx);
            results = results.child(filters);
        }
        if entries.is_empty() {
            let (symbol, label, hint) = if filtered {
                (
                    IconName::Search,
                    "没有匹配的应用",
                    "换一个关键词，或清除当前条件。",
                )
            } else if local && self.installed_filter == InstalledFilter::Pinned {
                (
                    IconName::Star,
                    "还没有置顶应用",
                    "点击应用旁的星标，常用工具就会排在前面。",
                )
            } else if (local && self.installed_filter == InstalledFilter::Updates)
                || (!local && self.store_filter == StoreFilter::Updatable)
            {
                (
                    IconName::CircleCheck,
                    "暂无可用更新",
                    "可同步仓库，检查是否有新版本。",
                )
            } else {
                (
                    IconName::Inbox,
                    "这个分类暂时没有应用",
                    "切换到全部应用继续浏览。",
                )
            };
            results = results.child(
                design::surface(cx)
                    .child(design::empty(symbol, label, hint, cx))
                    .child(
                        h_flex().justify_center().pb_3().child(
                            Button::new("library-clear")
                                .outline()
                                .label(if filtered {
                                    "清除搜索与筛选"
                                } else {
                                    "查看全部应用"
                                })
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    if local {
                                        this.reset_installed_filters(window, cx);
                                    } else {
                                        this.reset_store_filters(window, cx);
                                    }
                                })),
                        ),
                    ),
            );
        } else {
            let grid = div()
                .w_full()
                .min_w_0()
                .grid()
                .grid_cols(if self.grid_view { self.grid_columns } else { 1 })
                .when(self.grid_view, |g| g.gap_4())
                .when(!self.grid_view, |g| g.gap_2())
                .children(
                    entries
                        .iter()
                        .map(|entry| self.render_app_card(entry, local, cx).into_any_element())
                        .collect::<Vec<_>>(),
                );
            results = results.child(grid);
        }
        let scroll_id = if local {
            "installed-results"
        } else {
            "catalog-results"
        };
        frame.child(toolbar).child(
            v_flex()
                .id(scroll_id)
                .flex_1()
                .w_full()
                .min_h_0()
                .min_w_0()
                .overflow_y_scrollbar()
                .child(results),
        )
    }

    fn library_start(&self, local: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let available = !self.snapshot.catalog_apps.is_empty();
        let connected = self
            .snapshot
            .sources
            .iter()
            .any(|s| s.config.enabled && matches!(s.health, super::SourceHealth::Connected));
        let (title, desc) = if local && available {
            (
                "选择第一个应用",
                format!(
                    "仓库中有 {} 个应用。安装后可以在这里启动、置顶和更新。",
                    self.snapshot.catalog_apps.len()
                ),
            )
        } else if connected {
            (
                "仓库中暂时没有应用",
                "可以更换应用仓库，或通过 GitHub 订阅公开发布的应用。".into(),
            )
        } else if self.refreshing {
            (
                "正在同步应用仓库",
                "同步时仍可以管理本机工具和 Unity 项目。".into(),
            )
        } else {
            (
                "从哪里添加应用？",
                "连接团队仓库、订阅 GitHub 项目，或把已有工具加入快速启动。".into(),
            )
        };
        let browse = local && available;
        let panel = design::surface(cx)
            .gap_4()
            .p_6()
            .bg(cx.theme().accent)
            .child(
                h_flex()
                    .gap_5()
                    .items_center()
                    .child(img(Arc::clone(&self.brand_icon)).size(px(72.0)))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(div().text_xl().font_bold().child(title))
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(cx.theme().accent_foreground)
                                    .child(desc),
                            ),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap_3()
                    .child(
                        Button::new("start-install")
                            .primary()
                            .label(if browse {
                                "浏览仓库"
                            } else {
                                "管理应用仓库"
                            })
                            .icon(if browse {
                                IconName::ArrowRight
                            } else {
                                IconName::Network
                            })
                            .on_click(cx.listener(move |this, _, w, cx| {
                                if browse {
                                    this.reset_store_filters(w, cx);
                                    this.navigate(NavTab::Store, cx);
                                } else {
                                    this.open_sources(cx);
                                }
                            })),
                    )
                    .when(!available, |p| {
                        p.child(
                            Button::new("retry-sync")
                                .ghost()
                                .label("重新同步")
                                .icon(IconName::RefreshCw)
                                .disabled(self.refreshing)
                                .loading(self.refreshing)
                                .on_click(cx.listener(|this, _, _, cx| this.trigger_refresh(cx))),
                        )
                    }),
            );
        let mut routes = div()
            .grid()
            .grid_cols(if self.narrow_window || self.grid_columns < 3 {
                2
            } else {
                4
            })
            .gap_3()
            .w_full();
        for (id, name, desc, icon, tab) in [
            (
                "start-local",
                "本机应用",
                "从文件或快捷方式添加启动入口。",
                IconName::HardDrive,
                NavTab::LocalApps,
            ),
            (
                "start-github",
                "GitHub 订阅",
                "从 Release 选择适合 Windows 的安装包。",
                IconName::Github,
                NavTab::Github,
            ),
            (
                "start-project",
                "Unity 项目",
                "导入已有项目，匹配本机编辑器。",
                IconName::Cpu,
                NavTab::UnityProjects,
            ),
            (
                "start-pack",
                "发布中心",
                "将本机工具发布到团队仓库。",
                IconName::Frame,
                NavTab::Packager,
            ),
        ] {
            routes = routes.child(
                design::surface(cx)
                    .gap_2()
                    .child(
                        Button::new(id)
                            .ghost()
                            .w_full()
                            .justify_start()
                            .icon(icon)
                            .label(name)
                            .child(div().flex_1())
                            .child(Icon::new(IconName::ArrowRight).small())
                            .on_click(cx.listener(move |this, _, w, cx| {
                                if tab == NavTab::LocalApps {
                                    this.import_open = true;
                                }
                                if tab == NavTab::Packager {
                                    this.open_packager(w, cx);
                                } else {
                                    this.navigate(tab, cx);
                                }
                            })),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(desc),
                    ),
            );
        }
        v_flex()
            .w_full()
            .gap_4()
            .flex_shrink_0()
            .pb_6()
            .child(panel)
            .child(routes)
    }

    pub(super) fn render_app_card(
        &self,
        entry: &CatalogAppEntry,
        local: bool,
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
        let dark = self.snapshot.config.ui.theme == super::ThemePreference::Dark;
        let tone = icon_tone(&app.id, dark);
        let tile_size = if self.grid_view { 46.0 } else { 40.0 };
        let icon = h_flex()
            .size(px(tile_size))
            .rounded_lg()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .map(|holder| match native {
                Some(image) => holder.child(img(image).size(px(tile_size - 4.0))),
                None if app.kind == AppKind::UnityEditor => holder
                    .bg(design::wash(tone, 0.15))
                    .child(Icon::new(IconName::Cpu).large().text_color(tone)),
                None => holder
                    .bg(design::wash(tone, 0.14))
                    .text_lg()
                    .font_bold()
                    .text_color(tone)
                    .child(monogram(&app.name)),
            });
        let unavailable = installed.is_none() && !self.snapshot.manifests.contains_key(&app.id);
        let no_entry = installed.is_some_and(|i| i.entrypoint_rel.is_none());
        let version = installed.map_or(app.latest_version.as_str(), |i| i.version.as_str());
        let primary = if busy {
            "查看任务"
        } else if no_entry {
            "本机入口"
        } else if installed.is_some() {
            "启动"
        } else if unavailable {
            "暂不可用"
        } else {
            "安装"
        };
        let action_entry = entry.clone();
        let launch=Button::new(SharedString::from(format!("primary-{}",app.id)))
            .small().h(px(32.0)).when(installed.is_none()||busy,|b|b.primary())
            .when(installed.is_some()&&!busy,|b|b.ghost().bg(cx.theme().accent).text_color(cx.theme().accent_foreground))
            .icon(if busy||installed.is_none(){IconName::ArrowDown}else if no_entry{IconName::HardDrive}else{IconName::Play})
            .label(primary).disabled(!busy&&unavailable)
            .accessibility_label(format!("{primary} {}",app.name))
            .when(unavailable,|b|b.tooltip("安装清单不可用，请同步仓库"))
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
                }));
        let mut actions = h_flex().items_center().flex_shrink_0().gap_1();
        if update && !busy {
            let target = entry.clone();
            actions = actions.child(
                Button::new(SharedString::from(format!("upgrade-{}", app.id)))
                    .ghost()
                    .small()
                    .h(px(32.0))
                    .icon(IconName::ArrowUp)
                    .label("更新")
                    .text_color(cx.theme().warning)
                    .bg(design::wash(cx.theme().warning, 0.10))
                    .tooltip(format!("更新至 {}", app.latest_version))
                    .disabled(!self.snapshot.manifests.contains_key(&app.id))
                    .on_click(cx.listener(move |this, _, w, cx| this.open_install_dialog(&target, w, cx))),
            );
        }
        actions = actions.child(launch);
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
            .small()
            .icon(if pin { IconName::StarFill } else { IconName::Star })
            .when(pin, |b| b.text_color(cx.theme().warning))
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
        let detail_id = app.id.clone();
        let category = if app.kind == AppKind::UnityEditor {
            "Unity 编辑器"
        } else if app.category.is_empty() {
            "应用工具"
        } else {
            app.category.as_str()
        };
        let info = if update {
            format!("v{version}  →  v{}", app.latest_version)
        } else {
            format!("{category}   ·   v{version}")
        };
        let name = h_flex()
            .id(SharedString::from(format!("detail-{}", app.id)))
            .cursor_pointer()
            .flex_1()
            .min_w_0()
            .gap_3()
            .items_center()
            .child(icon)
            .child(
                v_flex()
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
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(if update {
                                cx.theme().warning
                            } else {
                                cx.theme().muted_foreground
                            })
                            .child(info),
                    ),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.expanded_app_menu = Some(detail_id.clone());
                this.show_operation_dialog(window, cx);
                cx.notify();
            }));
        let status = if busy {
            Some(("处理中", cx.theme().primary))
        } else if update {
            Some(("可更新", cx.theme().warning))
        } else if installed.is_some() && !local {
            Some(("已安装", cx.theme().success))
        } else if unavailable {
            Some(("缺少清单", cx.theme().danger))
        } else {
            None
        };
        let source = div()
            .flex_1()
            .min_w_0()
            .text_xs()
            .truncate()
            .text_color(cx.theme().muted_foreground)
            .child(entry.source_name.clone());
        let card = v_flex()
            .id(SharedString::from(format!("app-card-{}", app.id)))
            .w_full()
            .min_w_0()
            .rounded_xl()
            .overflow_hidden()
            .border_1()
            .border_color(if pin && local {
                design::wash(cx.theme().primary, 0.46)
            } else {
                cx.theme().border
            })
            .bg(cx.theme().secondary)
            .hover(|s| s.border_color(cx.theme().primary));
        if self.grid_view {
            let description = if app.summary.trim().is_empty() {
                format!("{category} · {}", entry.source_name)
            } else {
                app.summary.split_whitespace().collect::<Vec<_>>().join(" ")
            };
            card.child(
                v_flex()
                    .p_4()
                    .gap_3()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(name)
                            .when(installed.is_some(), |r| r.child(pin_button)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .overflow_hidden()
                            .when(local, |d| d.truncate())
                            .when(!local, |d| d.h(px(42.0)))
                            .child(description),
                    ),
            )
            .child(
                h_flex()
                    .mt_auto()
                    .px_3()
                    .py_2()
                    .items_center()
                    .gap_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .map(|row| {
                        if let Some((text, tone)) = status {
                            row.child(design::badge(text, tone, cx)).child(div().flex_1())
                        } else {
                            row.child(source)
                        }
                    })
                    .child(actions),
            )
        } else {
            card.child(
                h_flex()
                    .px_4()
                    .py_3()
                    .items_center()
                    .gap_3()
                    .child(name)
                    .when(!self.narrow_window, |r| r.child(source))
                    .when_some(status, |r, (text, tone)| r.child(design::badge(text, tone, cx)))
                    .when(installed.is_some(), |r| r.child(pin_button))
                    .child(actions),
            )
        }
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
            "重新安装或更新"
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
            let share_dir = dir.clone();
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
                                .child(
                                    Button::new("details-send")
                                        .ghost()
                                        .small()
                                        .icon(IconName::ArrowUp)
                                        .label("发送目录中的文件…")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            window.close_dialog(cx);
                                            this.expanded_app_menu = None;
                                            this.navigate(NavTab::Transfers, cx);
                                            this.sync.recipient = None;
                                            this.choose_send_file(Some(share_dir.clone()), cx);
                                        })),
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
                        .child(design::section_label("移除前将再次确认操作范围", cx))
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
#[cfg(test)]
mod tests {
    use super::monogram;
    #[test]
    fn marks_keep_non_latin_names_and_ignore_separators() {
        assert_eq!(monogram("构建工具"), "构");
        assert_eq!(monogram("shader-inspector"), "SI");
        assert_eq!(monogram("  "), "?");
    }
}
