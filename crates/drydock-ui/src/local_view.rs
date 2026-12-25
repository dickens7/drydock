//! Search both shortcut sources without making the user fill out a form first.
use super::{
    ActiveTheme, Arc, Button, ButtonVariants, Context, Disableable, DrydockApp, FluentBuilder, HashSet, Icon,
    IconName, Input, IntoElement, LocalTab, ParentElement, PathBuf, SharedString, Sizable, Styled, StyledExt,
    Tag, div, h_flex, img, matches_pinyin_query, open_folder_in_file_manager, px, v_flex,
};
use crate::design;
impl DrydockApp {
    fn rescan_menu(&mut self, cx: &mut Context<Self>) {
        if self.scanning_menu {
            return;
        }
        self.scanning_menu = true;
        let eng = Arc::clone(&self.engine);
        let scan = self.tokio.spawn(async move {
            eng.refresh_start_menu_index().await;
            eng.snapshot().start_menu_apps.len()
        });
        cx.spawn(async move |this, cx| {
            let result = scan.await;
            let _ = this.update(cx, |app, cx| {
                app.scanning_menu = false;
                app.status_toast = Some(match result {
                    Ok(n) => format!("开始菜单索引中有 {n} 个应用"),
                    Err(e) => format!("扫描中断，{e}"),
                });
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    pub(super) fn render_local_apps_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let pinned_set: HashSet<&str> = self
            .snapshot
            .config
            .pinned_quick_keys
            .iter()
            .map(String::as_str)
            .collect();
        let hidden_set: HashSet<&str> = self
            .snapshot
            .config
            .hidden_start_menu_ids
            .iter()
            .map(String::as_str)
            .collect();

        let sm_query = self.sm_search_query.trim();
        let custom: Vec<_> = self
            .snapshot
            .config
            .custom_apps
            .iter()
            .filter(|app| matches_pinyin_query(sm_query, &app.name, &[&app.category, &app.exe_path]))
            .collect();
        let mut custom_list = v_flex().w_full().gap_2();
        if self.local_tab != LocalTab::StartMenu {
            for app in &custom {
                let local_name = app.name.clone();
                let launch_id = app.id.clone();
                let remove_id = app.id.clone();
                let pin_key = format!("custom:{}", app.id);
                let is_pinned = pinned_set.contains(pin_key.as_str());
                let exe_path_buf = PathBuf::from(&app.exe_path);
                let open_dir = exe_path_buf.parent().map(std::path::Path::to_path_buf);
                let custom_icon = self.icon_cache.get(&exe_path_buf, &self.snapshot.file_icons);
                custom_list = custom_list.child(
                    h_flex()
                        .w_full()
                        .p_3()
                        .rounded_lg()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().secondary)
                        .justify_between()
                        .items_center()
                        .gap_3()
                        .child(
                            h_flex()
                                .flex_1()
                                .gap_3()
                                .items_center()
                                .overflow_hidden()
                                .child(
                                    h_flex()
                                        .size(px(34.0))
                                        .flex_shrink_0()
                                        .rounded_lg()
                                        .bg(cx.theme().secondary)
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .items_center()
                                        .justify_center()
                                        .map(|tile| match custom_icon {
                                            Some(icon_img) => {
                                                tile.child(img(icon_img).size(px(22.0)).rounded_sm())
                                            }
                                            None => tile.child(Icon::new(IconName::SquareTerminal).small()),
                                        }),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .overflow_hidden()
                                        .gap(px(2.0))
                                        .child(
                                            h_flex()
                                                .gap_2()
                                                .items_center()
                                                .child(
                                                    div().text_sm().font_semibold().child(app.name.clone()),
                                                )
                                                .child(Tag::secondary().xsmall().child(app.category.clone()))
                                                .when(is_pinned, |el| {
                                                    el.child(Tag::warning().xsmall().outline().child("置顶"))
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .truncate()
                                                .child(app.exe_path.clone()),
                                        ),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_shrink_0()
                                .gap_1()
                                .child(
                                    Button::new(SharedString::from(format!("run-custom-{}", app.id)))
                                        .ghost()
                                        .bg(cx.theme().accent)
                                        .text_color(cx.theme().accent_foreground)
                                        .small()
                                        .icon(IconName::Play)
                                        .label("启动")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let eng = Arc::clone(&this.engine);
                                            let id = launch_id.clone();
                                            this.tokio.spawn(async move {
                                                if let Err(e) = eng.launch_custom_app(&id).await {
                                                    eng.set_notice(Some(format!("启动失败: {e}"))).await;
                                                }
                                            });
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("pin-custom-{}", app.id)))
                                        .outline()
                                        .xsmall()
                                        .label(if is_pinned { "取消置顶" } else { "置顶" })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let eng = Arc::clone(&this.engine);
                                            let k = pin_key.clone();
                                            this.tokio.spawn(async move {
                                                if let Err(err) = eng.toggle_pin_quick_key(&k).await {
                                                    eng.set_notice(Some(err.to_string())).await;
                                                }
                                            });
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("share-custom-{}", app.id)))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::ArrowUp)
                                        .accessibility_label("发送程序文件到设备")
                                        .tooltip("发送此文件到设备…")
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            app.review_file(exe_path_buf.clone(), cx)
                                        })),
                                )
                                .when_some(open_dir, |el, dir| {
                                    el.child(
                                        Button::new(SharedString::from(format!("dir-custom-{}", app.id)))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::FolderOpen)
                                            .on_click(cx.listener(move |_, _, _, _| {
                                                open_folder_in_file_manager(&dir);
                                            })),
                                    )
                                })
                                .child(
                                    Button::new(SharedString::from(format!("rm-custom-{}", app.id)))
                                        .ghost()
                                        .xsmall()
                                        .icon(IconName::Delete)
                                        .tooltip("从列表移除，保留本机文件")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.confirm_disconnect(
                                                remove_id.clone(),
                                                local_name.clone(),
                                                false,
                                                window,
                                                cx,
                                            )
                                        })),
                                ),
                        ),
                );
            }
        }
        let total_sm = self.snapshot.start_menu_apps.len();
        let hidden_count = self
            .snapshot
            .start_menu_apps
            .iter()
            .filter(|a| hidden_set.contains(a.id.as_str()))
            .count();

        let filtered_sm: Vec<_> = self
            .snapshot
            .start_menu_apps
            .iter()
            .filter(|a| self.sm_show_hidden || !hidden_set.contains(a.id.as_str()))
            .filter(|a| matches_pinyin_query(sm_query, &a.name, &[&a.folder_category]))
            .collect();

        let mut sm_rows = v_flex().w_full().gap_2();
        if self.local_tab != LocalTab::Custom {
            for sm in filtered_sm.iter().take(self.sm_limit) {
                let is_hidden = hidden_set.contains(sm.id.as_str());
                let is_pinned = pinned_set.contains(sm.id.as_str());
                let sm_launch_id = sm.id.clone();
                let sm_pin_id = sm.id.clone();
                let sm_hide_id = sm.id.clone();
                let sm_dir = sm.shortcut_path.parent().map(std::path::Path::to_path_buf);
                let sm_icon = self.icon_cache.get(&sm.shortcut_path, &self.snapshot.file_icons);

                sm_rows = sm_rows.child(
                    h_flex()
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().secondary)
                        .justify_between()
                        .items_center()
                        .gap_3()
                        .child(
                            h_flex()
                                .flex_1()
                                .gap_3()
                                .items_center()
                                .overflow_hidden()
                                .child(
                                    h_flex()
                                        .size(px(34.0))
                                        .flex_shrink_0()
                                        .rounded_lg()
                                        .bg(cx.theme().secondary)
                                        .border_1()
                                        .border_color(cx.theme().border)
                                        .items_center()
                                        .justify_center()
                                        .map(|tile| match sm_icon {
                                            Some(icon_img) => {
                                                tile.child(img(icon_img).size(px(22.0)).rounded_sm())
                                            }
                                            None => tile.child(Icon::new(IconName::Folder).small()),
                                        }),
                                )
                                .child(
                                    v_flex()
                                        .flex_1()
                                        .overflow_hidden()
                                        .gap(px(2.0))
                                        .child(
                                            h_flex()
                                                .gap_2()
                                                .items_center()
                                                .child(div().text_sm().font_semibold().child(sm.name.clone()))
                                                .child(
                                                    Tag::secondary()
                                                        .xsmall()
                                                        .child(sm.folder_category.clone()),
                                                )
                                                .when(is_pinned, |el| {
                                                    el.child(Tag::warning().xsmall().outline().child("置顶"))
                                                })
                                                .when(is_hidden, |el| {
                                                    el.child(Tag::danger().xsmall().outline().child("已屏蔽"))
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .truncate()
                                                .child(sm.shortcut_path.display().to_string()),
                                        ),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_shrink_0()
                                .gap_1()
                                .child(
                                    Button::new(SharedString::from(format!("sm-run-{}", sm.id)))
                                        .ghost()
                                        .bg(cx.theme().accent)
                                        .text_color(cx.theme().accent_foreground)
                                        .small()
                                        .icon(IconName::Play)
                                        .label("启动")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let eng = Arc::clone(&this.engine);
                                            let id = sm_launch_id.clone();
                                            this.tokio.spawn(async move {
                                                if let Err(e) = eng.launch_start_menu_app(&id).await {
                                                    eng.set_notice(Some(format!("启动失败: {e}"))).await;
                                                }
                                            });
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("sm-pin-{}", sm.id)))
                                        .outline()
                                        .xsmall()
                                        .label(if is_pinned { "取消置顶" } else { "置顶" })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let eng = Arc::clone(&this.engine);
                                            let id = sm_pin_id.clone();
                                            this.tokio.spawn(async move {
                                                if let Err(err) = eng.toggle_pin_quick_key(&id).await {
                                                    eng.set_notice(Some(err.to_string())).await;
                                                }
                                            });
                                            cx.notify();
                                        })),
                                )
                                .when_some(sm_dir, |el, dir| {
                                    el.child(
                                        Button::new(SharedString::from(format!("sm-dir-{}", sm.id)))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::FolderOpen)
                                            .on_click(cx.listener(move |_, _, _, _| {
                                                open_folder_in_file_manager(&dir);
                                            })),
                                    )
                                })
                                .child(
                                    Button::new(SharedString::from(format!("sm-hide-{}", sm.id)))
                                        .ghost()
                                        .xsmall()
                                        .icon(if is_hidden {
                                            IconName::Eye
                                        } else {
                                            IconName::EyeOff
                                        })
                                        .label(if is_hidden { "恢复" } else { "屏蔽" })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let eng = Arc::clone(&this.engine);
                                            let id = sm_hide_id.clone();
                                            this.tokio.spawn(async move {
                                                if let Err(err) = eng.toggle_hide_start_menu_app(&id).await {
                                                    eng.set_notice(Some(err.to_string())).await;
                                                }
                                            });
                                            cx.notify();
                                        })),
                                ),
                        ),
                );
            }
            if filtered_sm.len() > self.sm_limit {
                sm_rows = sm_rows.child(
                    Button::new("more-start")
                        .outline()
                        .w_full()
                        .label(format!(
                            "显示更多  ·  已显示 {} / {}",
                            self.sm_limit,
                            filtered_sm.len()
                        ))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sm_limit += 60;
                            cx.notify();
                        })),
                );
            }
        }
        let mut tabs = design::segment(cx);
        for (id, title, tab) in [
            (
                "local-all",
                format!("全部  {}", custom.len() + filtered_sm.len()),
                LocalTab::All,
            ),
            (
                "local-custom",
                format!("手动添加  {}", custom.len()),
                LocalTab::Custom,
            ),
            (
                "local-start",
                format!("开始菜单  {}", filtered_sm.len()),
                LocalTab::StartMenu,
            ),
        ] {
            tabs = tabs.child(
                design::segment_button(id, title, self.local_tab == tab, cx).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.local_tab = tab;
                        cx.notify();
                    },
                )),
            );
        }
        let controls = h_flex()
            .gap_2()
            .flex_wrap()
            .items_center()
            .when(hidden_count > 0, |bar| {
                bar.child(
                    Button::new("sm-toggle-hidden")
                        .outline()
                        .small()
                        .icon(if self.sm_show_hidden {
                            IconName::EyeOff
                        } else {
                            IconName::Eye
                        })
                        .label(if self.sm_show_hidden {
                            "隐藏已屏蔽项".to_owned()
                        } else {
                            format!("已屏蔽 ({hidden_count})")
                        })
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.sm_show_hidden = !this.sm_show_hidden;
                            cx.notify();
                        })),
                )
            })
            .child(
                Button::new("rescan-start-menu")
                    .outline()
                    .small()
                    .icon(IconName::RefreshCw)
                    .label("重新扫描")
                    .loading(self.scanning_menu)
                    .disabled(self.scanning_menu)
                    .on_click(cx.listener(|this, _, _, cx| this.rescan_menu(cx))),
            );
        let show_custom = self.local_tab != LocalTab::StartMenu && !custom.is_empty();
        let show_start = self.local_tab != LocalTab::Custom && !filtered_sm.is_empty();
        v_flex()
            .w_full()
            .min_w_0()
            .gap_4()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .child(design::heading(
                        "本机应用",
                        "管理本机快捷方式，按 Ctrl+K 直接搜索和启动。",
                        cx,
                    ))
                    .child(
                        Button::new("toggle-import")
                            .primary()
                            .icon(if self.import_open {
                                IconName::Close
                            } else {
                                IconName::Plus
                            })
                            .label(if self.import_open {
                                "收起表单"
                            } else {
                                "添加本机应用"
                            })
                            .aria_expanded(self.import_open)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.import_open = !this.import_open;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.import_open, |body| {
                body.child(
                    design::surface(cx)
                        .child(div().font_semibold().child("添加启动入口"))
                        .child(design::section_label(
                            "选择可执行文件或快捷方式，名称会自动填写。分类和启动参数可选。",
                            cx,
                        ))
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_wrap()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(200.0))
                                        .child(Input::new(&self.custom_exe_input).disabled(self.importing)),
                                )
                                .child(
                                    Button::new("browse-custom-exe")
                                        .disabled(self.importing)
                                        .outline()
                                        .small()
                                        .icon(IconName::FolderOpen)
                                        .label("选择启动文件")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.browse_custom_exe(window, cx);
                                        })),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_wrap()
                                .items_center()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(150.0))
                                        .child(Input::new(&self.custom_name_input).disabled(self.importing)),
                                )
                                .child(
                                    div().w(px(136.0)).child(
                                        Input::new(&self.custom_category_input).disabled(self.importing),
                                    ),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w(px(180.0))
                                        .child(Input::new(&self.custom_args_input).disabled(self.importing)),
                                )
                                .child(
                                    Button::new("add-custom-app")
                                        .primary()
                                        .small()
                                        .icon(IconName::Plus)
                                        .label("确认添加")
                                        .disabled(self.importing)
                                        .loading(self.importing)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.add_custom_local_app(window, cx);
                                        })),
                                ),
                        ),
                )
            })
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .items_center()
                    .flex_wrap()
                    .child(
                        div().flex_1().min_w(px(230.)).child(
                            Input::new(&self.sm_search_input)
                                .prefix(Icon::new(IconName::Search).small())
                                .cleanable(true),
                        ),
                    )
                    .child(controls),
            )
            .child(h_flex().child(tabs))
            .when(show_custom, |b| {
                b.child(design::section_label("手动添加", cx)).child(custom_list)
            })
            .when(show_start, |b| {
                b.child(design::section_label("Windows 开始菜单", cx))
                    .child(sm_rows)
            })
            .when(!show_start && !show_custom && !self.import_open, |b| {
                let (title, help) = if !sm_query.is_empty() {
                    ("没有匹配的本机应用", "换一个名称、拼音或分类，或清除搜索。")
                } else if self.local_tab == LocalTab::Custom {
                    (
                        "还没有手动添加的应用",
                        "选择上方的「添加本机应用」，从文件或快捷方式创建入口。",
                    )
                } else if !self.snapshot.config.ui.index_start_menu {
                    (
                        "开始菜单索引已关闭",
                        "可在偏好设置的快捷启动中开启，也可以直接添加本机应用。",
                    )
                } else if total_sm > 0 {
                    ("这里的应用已被屏蔽", "点击「已屏蔽」查看并恢复这些应用。")
                } else {
                    (
                        "还没有本机应用",
                        "添加一个启动文件，或重新扫描 Windows 开始菜单。",
                    )
                };
                b.child(
                    design::surface(cx)
                        .child(design::empty(IconName::HardDrive, title, help, cx))
                        .when(!sm_query.is_empty(), |p| {
                            p.child(
                                h_flex().justify_center().child(
                                    Button::new("reset-local").outline().label("清除搜索").on_click(
                                        cx.listener(|this, _, w, cx| {
                                            this.sm_search_input.update(cx, |s, cx| s.set_value("", w, cx));
                                        }),
                                    ),
                                ),
                            )
                        })
                        .when(
                            sm_query.is_empty()
                                && !self.snapshot.config.ui.index_start_menu
                                && self.local_tab != LocalTab::Custom,
                            |p| {
                                p.child(
                                    h_flex().justify_center().child(
                                        Button::new("local-settings")
                                            .outline()
                                            .label("打开快捷启动设置")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.settings_section = super::SettingsSection::QuickLaunch;
                                                this.navigate(super::NavTab::Settings, cx);
                                            })),
                                    ),
                                )
                            },
                        ),
                )
            })
    }
}
