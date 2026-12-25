use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use crate::design;
use drydock_core::{
    Engine, EngineSnapshot, ResolvedUnityEditor, UnityEditorOrigin, collect_all_local_unity_editors,
    guess_unity_version_from_exe_path, matches_pinyin_query, normalize_unity_version,
};
use drydock_manifest::{AppKind, UnityProjectConfig, sanitize_user_path};
use drydock_win::{pick_file_async, pick_folder_async};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable;
use gpui_kit::component::WindowExt;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::tag::Tag;
use gpui_kit::component::{StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render, SharedString, Styled,
    Subscription, Window, div, img, px,
};
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::mpsc::UnboundedSender;

use crate::format::{UiIconCache, open_folder_in_file_manager};
use crate::quick_launcher::QuickLauncherCallback;

struct EditingProject {
    project_id: String,
    project_name: String,
    args_input: Entity<InputState>,
    notes_input: Entity<InputState>,
}

/// Multi-version Unity Projects view: zero-render-I/O cached `ProjectVersion.txt` matching,
/// workspace batch import, UnityVersion filter chips, and one-click install from repo when missing.
pub struct UnityProjectsView {
    engine: Arc<Engine>,
    tokio: TokioHandle,
    install_req_tx: UnboundedSender<QuickLauncherCallback>,
    icon_cache: Arc<UiIconCache>,
    snapshot: EngineSnapshot,

    search_input: Entity<InputState>,
    search_query: String,
    version_filter: Option<String>,
    expanded_project_id: Option<String>,
    editing_project: Option<EditingProject>,

    show_editors_panel: bool,
    needs_editor: bool,
    ext_ver_input: Entity<InputState>,
    ext_exe_input: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl UnityProjectsView {
    pub fn new(
        engine: Arc<Engine>,
        tokio: TokioHandle,
        install_req_tx: UnboundedSender<QuickLauncherCallback>,
        icon_cache: Arc<UiIconCache>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let snapshot = engine.snapshot();
        let search_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("搜索项目名称、拼音、Unity 版本号或备注..."));
        let ext_ver_input =
            cx.new(|cx| InputState::new(window, cx).placeholder("版本号（可自动识别，如 6000.7.1f1）"));
        let ext_exe_input = cx.new(|cx| InputState::new(window, cx).placeholder("Unity.exe 路径或安装目录"));

        let search_sub = cx.subscribe_in(&search_input, window, |this, state, ev, _, cx| {
            if matches!(ev, InputEvent::Change) {
                this.search_query = state.read(cx).value().to_string();
                cx.notify();
            }
        });

        let mut rx = engine.subscribe();
        cx.spawn(async move |this, cx| {
            while rx.changed().await.is_ok() {
                let snap = rx.borrow().clone();
                if this
                    .update(cx, |view, cx| {
                        view.snapshot = snap;
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        Self {
            engine,
            tokio,
            install_req_tx,
            icon_cache,
            snapshot,
            search_input,
            search_query: String::new(),
            version_filter: None,
            expanded_project_id: None,
            editing_project: None,
            show_editors_panel: false,
            needs_editor: false,
            ext_ver_input,
            ext_exe_input,
            _subscriptions: vec![search_sub],
        }
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.show_editors_panel = false;
        cx.notify();
        window.focus(&self.search_input.read(cx).focus_handle(cx), cx);
    }

    fn add_single_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = pick_folder_async("选择 Unity 项目根目录（含 ProjectSettings）", None);
        let eng = Arc::clone(&self.engine);
        let tokio = self.tokio.clone();
        cx.spawn_in(window, async move |_, _| {
            let Ok(Some(dir)) = rx.await else {
                return;
            };
            tokio.spawn(async move {
                match eng.add_unity_project(&dir).await {
                    Ok(proj) => {
                        let ver = eng
                            .snapshot()
                            .effective_unity_project_version(&proj)
                            .unwrap_or_else(|| "未知版本".to_owned());
                        eng.set_notice(Some(format!(
                            "已添加 Unity 项目「{}」（识别版本：Unity {ver}）",
                            proj.name
                        )))
                        .await;
                    }
                    Err(e) => {
                        eng.set_notice(Some(format!("添加 Unity 项目失败: {e}"))).await;
                    }
                }
            });
        })
        .detach();
    }

    fn import_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = pick_folder_async("选择包含多个 Unity 项目的工作区父目录", None);
        let eng = Arc::clone(&self.engine);
        let tokio = self.tokio.clone();
        cx.spawn_in(window, async move |_, _| {
            let Ok(Some(dir)) = rx.await else {
                return;
            };
            tokio.spawn(async move {
                match eng.import_unity_workspace(&dir).await {
                    Ok(count) => {
                        eng.set_notice(Some(format!("工作区扫描完成：新导入 {count} 个 Unity 项目")))
                            .await;
                    }
                    Err(e) => {
                        eng.set_notice(Some(format!("扫描工作区失败: {e}"))).await;
                    }
                }
            });
        })
        .detach();
    }

    fn auto_discover_projects(&mut self, cx: &mut Context<Self>) {
        let eng = Arc::clone(&self.engine);
        self.tokio.spawn(async move {
            let discovered = eng.auto_discover_unity_projects().await;
            eng.refresh_unity_editors().await;
            match discovered {
                Ok(count) if count > 0 => {
                    eng.set_notice(Some(format!("本机自动发现完成：新导入 {count} 个 Unity 项目")))
                        .await;
                }
                Ok(_) => {
                    eng.set_notice(Some("已刷新本机 Unity 编辑器与项目列表（无新增项目）".into()))
                        .await;
                }
                Err(e) => {
                    eng.set_notice(Some(format!("自动发现本机项目失败: {e}"))).await;
                }
            }
        });
        cx.notify();
    }

    fn browse_external_unity_exe(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = pick_file_async("选择本机已有的 Unity.exe", "Unity Editor", &["exe"], None);
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Some(path)) = rx.await else {
                return;
            };
            let _ = this.update_in(cx, |view, window, cx| {
                let p_str = path.display().to_string();
                view.ext_exe_input
                    .update(cx, |s, cx| s.set_value(p_str, window, cx));
                if let Some(ver) = guess_unity_version_from_exe_path(&path) {
                    view.ext_ver_input
                        .update(cx, |s, cx| s.set_value(ver, window, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn submit_external_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ver = self.ext_ver_input.read(cx).value().trim().to_owned();
        let exe = sanitize_user_path(&self.ext_exe_input.read(cx).value());
        if exe.is_empty() {
            return;
        }
        self.ext_ver_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        self.ext_exe_input
            .update(cx, |s, cx| s.set_value(String::new(), window, cx));
        let eng = Arc::clone(&self.engine);
        self.tokio.spawn(async move {
            match eng.add_external_unity_editor(ver, exe).await {
                Ok(norm_ver) => {
                    eng.set_notice(Some(format!("已登记本机 Unity {norm_ver}"))).await;
                }
                Err(e) => eng.set_notice(Some(format!("登记 Unity 失败: {e}"))).await,
            }
        });
    }

    fn open_edit_panel(&mut self, proj: &UnityProjectConfig, window: &mut Window, cx: &mut Context<Self>) {
        let args_str = proj.extra_args.join(" ");
        let notes_str = proj.notes.clone();
        let args_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("附加启动参数，例如 -buildTarget Android")
                .default_value(args_str)
        });
        let notes_input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("项目备注 / 分支说明（支持拼音搜索）")
                .default_value(notes_str)
        });
        self.editing_project = Some(EditingProject {
            project_id: proj.id.clone(),
            project_name: proj.name.clone(),
            args_input,
            notes_input,
        });
        cx.notify();
    }

    fn save_edit_panel(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.editing_project.take() else {
            return;
        };
        let Some(mut proj) = self
            .snapshot
            .config
            .unity_projects
            .iter()
            .find(|p| p.id == edit.project_id)
            .cloned()
        else {
            return;
        };
        proj.extra_args = edit
            .args_input
            .read(cx)
            .value()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        proj.notes = edit.notes_input.read(cx).value().trim().to_owned();
        let eng = Arc::clone(&self.engine);
        self.tokio.spawn(async move {
            if let Err(error) = eng.update_unity_project(proj).await {
                eng.set_notice(Some(format!("保存 Unity 项目配置失败: {error}")))
                    .await;
            } else {
                eng.set_notice(Some("Unity 项目配置已保存".to_owned())).await;
            }
        });
        cx.notify();
    }

    fn find_repo_unity_app_id(&self, wanted_version: &str) -> Option<String> {
        let norm_wanted = normalize_unity_version(wanted_version);
        self.snapshot
            .catalog_apps
            .iter()
            .find(|e| {
                e.summary.kind == AppKind::UnityEditor
                    && normalize_unity_version(&e.summary.latest_version) == norm_wanted
            })
            .map(|e| e.summary.id.clone())
    }

    fn render_editors_panel(
        &self,
        editors: &[ResolvedUnityEditor],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut rows = v_flex().w_full().gap_2();
        if editors.is_empty() {
            rows = rows.child(
                div()
                    .p_3()
                    .rounded_lg()
                    .bg(cx.theme().background)
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child("暂未检测到编辑器。在下方登记已有的 Unity.exe，或到「发现应用」安装。"),
            );
        } else {
            for ed in editors {
                let origin_tag = match ed.origin {
                    UnityEditorOrigin::DrydockInstalled => Tag::success().xsmall().child("Drydock 安装"),
                    UnityEditorOrigin::ManualConfig => Tag::primary().xsmall().outline().child("手动登记"),
                    UnityEditorOrigin::UnityHub => Tag::secondary().xsmall().child("Unity Hub"),
                };
                let ver_rm = ed.version.clone();
                let is_manual = ed.origin == UnityEditorOrigin::ManualConfig;
                let ed_dir = ed.exe_path.parent().map(std::path::Path::to_path_buf);

                rows = rows.child(
                    h_flex()
                        .w_full()
                        .px_3()
                        .py_2()
                        .rounded_lg()
                        .border_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().background)
                        .justify_between()
                        .items_center()
                        .gap_3()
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
                                            div()
                                                .text_sm()
                                                .font_semibold()
                                                .child(format!("Unity {}", ed.version)),
                                        )
                                        .child(origin_tag),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(cx.theme().muted_foreground)
                                        .truncate()
                                        .child(ed.exe_path.display().to_string()),
                                ),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .when_some(ed_dir, |el, dir| {
                                    el.child(
                                        Button::new(SharedString::from(format!("dir-ed-{}", ed.version)))
                                            .ghost()
                                            .xsmall()
                                            .icon(IconName::FolderOpen)
                                            .label("目录")
                                            .on_click(cx.listener(move |_, _, _, _| {
                                                open_folder_in_file_manager(&dir);
                                            })),
                                    )
                                })
                                .when(is_manual, |el| {
                                    el.child(
                                        Button::new(SharedString::from(format!("rm-ed-{ver_rm}")))
                                            .ghost()
                                            .xsmall()
                                            .label("移除")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let eng = Arc::clone(&this.engine);
                                                let v = ver_rm.clone();
                                                this.tokio.spawn(async move {
                                                    if let Err(error) =
                                                        eng.remove_external_unity_editor(&v).await
                                                    {
                                                        eng.set_notice(Some(format!(
                                                            "移除 Unity 编辑器失败: {error}"
                                                        )))
                                                        .await;
                                                    }
                                                });
                                                cx.notify();
                                            })),
                                    )
                                }),
                        ),
                );
            }
        }

        v_flex()
            .w_full()
            .p_4()
            .gap_3()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .child(
                h_flex()
                    .justify_between()
                    .items_center()
                    .child(div().text_sm().font_semibold().child("本机可用 Unity 编辑器列表"))
                    .child(
                        Button::new("up-rescan-eds")
                            .ghost()
                            .xsmall()
                            .icon(IconName::RefreshCw)
                            .label("重新扫描")
                            .on_click(cx.listener(|this, _, _, cx| {
                                let eng = Arc::clone(&this.engine);
                                this.tokio.spawn(async move {
                                    eng.refresh_unity_editors().await;
                                });
                                cx.notify();
                            })),
                    ),
            )
            .child(rows)
            .child(
                v_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("登记其他路径下的 Unity.exe"),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().w(px(160.0)).child(Input::new(&self.ext_ver_input)))
                            .child(div().flex_1().child(Input::new(&self.ext_exe_input)))
                            .child(
                                Button::new("up-browse-unity-exe")
                                    .outline()
                                    .small()
                                    .icon(IconName::FolderOpen)
                                    .label("浏览")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.browse_external_unity_exe(window, cx);
                                    })),
                            )
                            .child(
                                Button::new("up-add-ext-editor")
                                    .primary()
                                    .small()
                                    .label("登记")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.submit_external_editor(window, cx);
                                    })),
                            ),
                    ),
            )
    }

    fn render_project_card(
        &self,
        proj: &UnityProjectConfig,
        editors: &[ResolvedUnityEditor],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let detected = self.snapshot.unity_project_versions.get(&proj.id).cloned();
        let wanted = self.snapshot.effective_unity_project_version(proj);
        let is_overridden = proj
            .preferred_editor_version
            .as_deref()
            .is_some_and(|v| !v.trim().is_empty());

        let matched_editor = wanted
            .as_deref()
            .and_then(|v| editors.iter().find(|e| e.version == v));
        let repo_app_id = wanted.as_deref().and_then(|v| self.find_repo_unity_app_id(v));

        let status_tag = if matched_editor.is_some() {
            Tag::success().xsmall().child("已就绪")
        } else if repo_app_id.is_some() {
            Tag::warning().xsmall().child("仓库可安装")
        } else {
            Tag::danger().xsmall().outline().child("缺少编辑器")
        };

        let ver_badge = wanted
            .as_deref()
            .map(|v| {
                if is_overridden {
                    format!("Unity {v} · 指定")
                } else {
                    format!("Unity {v}")
                }
            })
            .unwrap_or_else(|| "未识别版本".to_owned());

        let pid = proj.id.clone();
        let expanded = self.expanded_project_id.as_deref() == Some(proj.id.as_str());
        let pin_key = format!("unityproj:{}", proj.id);
        let is_pinned = self
            .snapshot
            .config
            .pinned_quick_keys
            .iter()
            .any(|k| k == &pin_key);

        let mut primary_actions = h_flex().flex_shrink_0().gap_2().items_center();
        if matched_editor.is_some() {
            let pid_open = pid.clone();
            primary_actions = primary_actions.child(
                Button::new(SharedString::from(format!("uproj-open-{pid_open}")))
                    .primary()
                    .small()
                    .icon(IconName::Play)
                    .label("打开项目")
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let eng = Arc::clone(&this.engine);
                        let id = pid_open.clone();
                        this.tokio.spawn(async move {
                            if let Err(e) = eng.open_unity_project(&id).await {
                                eng.set_notice(Some(format!("打开 Unity 项目失败: {e}"))).await;
                            }
                        });
                        cx.notify();
                    })),
            );
        } else if let Some(app_id) = repo_app_id {
            let ver_label = wanted.clone().unwrap_or_default();
            let tx = self.install_req_tx.clone();
            primary_actions = primary_actions.child(
                Button::new(SharedString::from(format!("uproj-inst-{pid}")))
                    .primary()
                    .small()
                    .icon(IconName::ArrowDown)
                    .label(format!("安装 {ver_label}"))
                    .on_click(cx.listener(move |_, _, _, _| {
                        let _ = tx.send(QuickLauncherCallback::OpenInstallInMain(app_id.clone()));
                    })),
            );
        } else {
            primary_actions = primary_actions.child(
                Button::new(SharedString::from(format!("uproj-missing-{pid}")))
                    .outline()
                    .small()
                    .label("配置编辑器")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.show_editors_panel = true;
                        cx.notify();
                    })),
            );
        }

        let pid_toggle = pid.clone();
        primary_actions = primary_actions.child(
            Button::new(SharedString::from(format!("uproj-more-{pid_toggle}")))
                .tooltip("版本、启动参数与项目管理")
                .aria_expanded(expanded)
                .ghost()
                .small()
                .icon(if expanded {
                    IconName::ChevronUp
                } else {
                    IconName::Ellipsis
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.expanded_project_id.as_deref() == Some(pid_toggle.as_str()) {
                        this.expanded_project_id = None;
                    } else {
                        this.expanded_project_id = Some(pid_toggle.clone());
                    }
                    cx.notify();
                })),
        );

        let proj_dir = PathBuf::from(&proj.path);
        let proj_for_edit = proj.clone();
        let proj_for_auto = proj.clone();
        let pid_rm = pid.clone();
        let project_title = proj.name.clone();
        let pin_key_click = pin_key;

        let mut version_switcher = h_flex().gap_1().items_center().flex_wrap().child(
            div()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .mr_1()
                .child("编辑器版本"),
        );
        {
            let mut auto_btn = Button::new(SharedString::from(format!("uproj-ver-auto-{pid}")))
                .xsmall()
                .label(match &detected {
                    Some(v) => format!("自动 ({v})"),
                    None => "自动".to_owned(),
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    let mut updated = proj_for_auto.clone();
                    updated.preferred_editor_version = None;
                    let eng = Arc::clone(&this.engine);
                    this.tokio.spawn(async move {
                        let _ = eng.update_unity_project(updated).await;
                    });
                    cx.notify();
                }));
            auto_btn = if !is_overridden {
                auto_btn.primary()
            } else {
                auto_btn.outline()
            };
            version_switcher = version_switcher.child(auto_btn);

            for ed in editors {
                let active = is_overridden && wanted.as_deref() == Some(ed.version.as_str());
                let p_clone = proj.clone();
                let v_clone = ed.version.clone();
                let mut b = Button::new(SharedString::from(format!("uproj-ver-{pid}-{}", ed.version)))
                    .xsmall()
                    .label(ed.version.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let mut updated = p_clone.clone();
                        updated.preferred_editor_version = Some(v_clone.clone());
                        let eng = Arc::clone(&this.engine);
                        this.tokio.spawn(async move {
                            let _ = eng.update_unity_project(updated).await;
                        });
                        cx.notify();
                    }));
                b = if active { b.primary() } else { b.outline() };
                version_switcher = version_switcher.child(b);
            }
        }

        let editor_icon = matched_editor
            .or_else(|| editors.first())
            .and_then(|e| self.icon_cache.get(&e.exe_path, &self.snapshot.file_icons));

        v_flex()
            .w_full()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .overflow_hidden()
            .child(
                h_flex()
                    .w_full()
                    .p_4()
                    .justify_between()
                    .items_center()
                    .gap_4()
                    .child(
                        h_flex()
                            .flex_1()
                            .gap_3()
                            .items_center()
                            .overflow_hidden()
                            .child(
                                h_flex()
                                    .size(px(42.0))
                                    .flex_shrink_0()
                                    .rounded_xl()
                                    .bg(cx.theme().background)
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .items_center()
                                    .justify_center()
                                    .map(|tile| match editor_icon {
                                        Some(icon_img) => {
                                            tile.child(img(icon_img).size(px(26.0)).rounded_md())
                                        }
                                        None => tile.child(Icon::new(IconName::Cpu)),
                                    }),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .overflow_hidden()
                                    .gap_1()
                                    .child(
                                        h_flex()
                                            .gap_2()
                                            .items_center()
                                            .flex_wrap()
                                            .child(div().text_base().font_semibold().child(proj.name.clone()))
                                            .child(status_tag)
                                            .child(Tag::info().xsmall().outline().child(ver_badge))
                                            .when(is_pinned, |el| {
                                                el.child(Tag::warning().xsmall().outline().child("置顶"))
                                            }),
                                    )
                                    .when(!proj.notes.is_empty() || !proj.extra_args.is_empty(), |el| {
                                        let mut meta = Vec::new();
                                        if !proj.notes.is_empty() {
                                            meta.push(proj.notes.clone());
                                        }
                                        if !proj.extra_args.is_empty() {
                                            meta.push(format!("参数: {}", proj.extra_args.join(" ")));
                                        }
                                        el.child(
                                            div()
                                                .text_xs()
                                                .text_color(cx.theme().muted_foreground)
                                                .truncate()
                                                .child(meta.join(" · ")),
                                        )
                                    })
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .truncate()
                                            .child(proj.path.clone()),
                                    ),
                            ),
                    )
                    .child(primary_actions),
            )
            .when(expanded, |el| {
                el.child(
                    v_flex()
                        .w_full()
                        .px_4()
                        .py_3()
                        .gap_2()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .bg(cx.theme().background)
                        .child(version_switcher)
                        .child(
                            h_flex()
                                .justify_end()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    Button::new(SharedString::from(format!("uproj-edit-{pid}")))
                                        .outline()
                                        .xsmall()
                                        .icon(IconName::Settings2)
                                        .label("参数与备注")
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.open_edit_panel(&proj_for_edit, window, cx);
                                        })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("uproj-pin-{pid}")))
                                        .outline()
                                        .xsmall()
                                        .icon(if is_pinned {
                                            IconName::StarOff
                                        } else {
                                            IconName::Star
                                        })
                                        .label(if is_pinned {
                                            "取消置顶"
                                        } else {
                                            "快速启动置顶"
                                        })
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let eng = Arc::clone(&this.engine);
                                            let k = pin_key_click.clone();
                                            this.tokio.spawn(async move {
                                                if let Err(err) = eng.toggle_pin_quick_key(&k).await {
                                                    eng.set_notice(Some(err.to_string())).await;
                                                }
                                            });
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("uproj-dir-{pid}")))
                                        .outline()
                                        .xsmall()
                                        .icon(IconName::FolderOpen)
                                        .label("打开目录")
                                        .on_click(cx.listener(move |_, _, _, _| {
                                            open_folder_in_file_manager(&proj_dir);
                                        })),
                                )
                                .child(
                                    Button::new(SharedString::from(format!("uproj-rm-{pid_rm}")))
                                        .danger()
                                        .xsmall()
                                        .icon(IconName::Delete)
                                        .label("移除记录")
                                        .on_click(cx.listener(move |this, _, w, cx| {
                                            let id = pid_rm.clone();
                                            let title = project_title.clone();
                                            let eng = Arc::clone(&this.engine);
                                            let runtime = this.tokio.clone();
                                            w.open_dialog(cx, move |dialog, _, _| {
                                                let eng = Arc::clone(&eng);
                                                let id = id.clone();
                                                let runtime = runtime.clone();
                                                dialog
                                                    .title("移除项目记录")
                                                    .on_ok(|_, _, _| false)
                                                    .overlay_closable(false)
                                                    .child(div().text_sm().child(format!(
                                                        "从列表移除「{title}」？项目目录和编辑器将保留。"
                                                    )))
                                                    .child(
                                                        h_flex()
                                                            .gap_2()
                                                            .justify_end()
                                                            .child(
                                                                Button::new("keep-project")
                                                                    .outline()
                                                                    .label("取消")
                                                                    .on_click(|_, w, cx| w.close_dialog(cx)),
                                                            )
                                                            .child(
                                                                Button::new("forget-project")
                                                                    .danger()
                                                                    .label("移除记录")
                                                                    .on_click(move |_, w, cx| {
                                                                        let eng = Arc::clone(&eng);
                                                                        let id = id.clone();
                                                                        runtime.spawn(async move {
                                                                            if let Err(err) = eng
                                                                                .remove_unity_project(&id)
                                                                                .await
                                                                            {
                                                                                eng.set_notice(Some(
                                                                                    err.to_string(),
                                                                                ))
                                                                                .await;
                                                                            }
                                                                        });
                                                                        w.close_dialog(cx);
                                                                    }),
                                                            ),
                                                    )
                                            });
                                        })),
                                ),
                        ),
                )
            })
    }
}

impl Render for UnityProjectsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editors = collect_all_local_unity_editors(
            &self.snapshot.config,
            &self.snapshot.state,
            self.engine.layout(),
            &self.snapshot.hub_unity_editors,
        );

        let mut distinct_versions: BTreeSet<String> = BTreeSet::new();
        for p in &self.snapshot.config.unity_projects {
            if let Some(v) = self.snapshot.effective_unity_project_version(p) {
                distinct_versions.insert(v);
            }
        }
        let needs_editor = |project: &UnityProjectConfig| {
            self.snapshot
                .effective_unity_project_version(project)
                .is_none_or(|v| !editors.iter().any(|editor| editor.version == v))
        };
        let projects = &self.snapshot.config.unity_projects;
        let missing = projects.iter().filter(|p| needs_editor(p)).count();

        let query = self.search_query.trim();
        let mut filtered: Vec<UnityProjectConfig> = self
            .snapshot
            .config
            .unity_projects
            .iter()
            .filter(|p| {
                let ver = self
                    .snapshot
                    .effective_unity_project_version(p)
                    .unwrap_or_default();
                let ver_ok = self.version_filter.as_ref().is_none_or(|wanted| wanted == &ver);
                (!self.needs_editor || needs_editor(p))
                    && ver_ok
                    && matches_pinyin_query(query, &p.name, &[&ver, &p.path, &p.notes, "unity"])
            })
            .cloned()
            .collect();

        let version_filter_bar = if distinct_versions.len() > 1 || self.version_filter.is_some() {
            let mut bar = h_flex().gap_1().items_center().flex_wrap().child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .mr_1()
                    .child("编辑器版本"),
            );
            let mut all_btn = Button::new("up-vf-all")
                .xsmall()
                .label("全部版本")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.version_filter = None;
                    cx.notify();
                }));
            all_btn = if self.version_filter.is_none() {
                all_btn.primary()
            } else {
                all_btn.outline()
            };
            bar = bar.child(all_btn);

            for ver in distinct_versions {
                let active = self.version_filter.as_deref() == Some(ver.as_str());
                let ver_click = ver.clone();
                let mut b = Button::new(SharedString::from(format!("up-vf-{ver}")))
                    .xsmall()
                    .label(ver)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.version_filter = Some(ver_click.clone());
                        cx.notify();
                    }));
                b = if active { b.primary() } else { b.outline() };
                bar = bar.child(b);
            }
            Some(bar)
        } else {
            None
        };

        filtered.sort_by_cached_key(|p| {
            !self
                .snapshot
                .config
                .pinned_quick_keys
                .contains(&format!("unityproj:{}", p.id))
        });
        let mut list = v_flex().w_full().gap_3();
        if filtered.is_empty() {
            let empty = projects.is_empty();
            let (label, help) = if empty {
                (
                    "还没有 Unity 项目",
                    "选择单个项目目录，或从工作区和 Unity Hub 批量导入。",
                )
            } else if self.needs_editor && missing == 0 {
                ("所有项目均已匹配编辑器", "可以清除筛选，选择一个项目打开。")
            } else {
                ("没有匹配的项目", "更换关键词、版本或编辑器状态。")
            };
            list = list.child(
                design::surface(cx)
                    .child(design::empty(IconName::Cpu, label, help, cx))
                    .child(
                        h_flex()
                            .gap_3()
                            .justify_center()
                            .pb_3()
                            .when(!empty, |r| {
                                r.child(
                                    Button::new("up-reset")
                                        .outline()
                                        .label("清除搜索与筛选")
                                        .on_click(cx.listener(|this, _, w, cx| {
                                            this.search_input.update(cx, |s, cx| s.set_value("", w, cx));
                                            this.needs_editor = false;
                                            this.version_filter = None;
                                            cx.notify();
                                        })),
                                )
                            })
                            .when(empty, |r| {
                                r.child(
                                    Button::new("up-hub")
                                        .outline()
                                        .label("从 Unity Hub 导入")
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.auto_discover_projects(cx)),
                                        ),
                                )
                            }),
                    ),
            );
        } else {
            for project in &filtered {
                list = list.child(self.render_project_card(project, &editors, cx));
            }
        }
        let tabs = design::segment(cx)
            .child(
                design::segment_button(
                    "up-all",
                    format!("全部项目  {}", projects.len()),
                    !self.show_editors_panel && !self.needs_editor,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show_editors_panel = false;
                    this.needs_editor = false;
                    cx.notify();
                })),
            )
            .child(
                design::segment_button(
                    "up-missing",
                    format!("缺少编辑器  {missing}"),
                    !self.show_editors_panel && self.needs_editor,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show_editors_panel = false;
                    this.needs_editor = true;
                    cx.notify();
                })),
            )
            .child(
                design::segment_button(
                    "up-editors",
                    format!("编辑器  {}", editors.len()),
                    self.show_editors_panel,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.show_editors_panel = true;
                    cx.notify();
                })),
            );
        let page = v_flex()
            .w_full()
            .min_w_0()
            .gap_4()
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .child(div().text_2xl().font_bold().child("Unity 项目"))
                    .when(!self.show_editors_panel, |header| {
                        header.child(
                            h_flex()
                                .items_center()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    Button::new("up-auto-discover")
                                        .outline()
                                        .small()
                                        .icon(IconName::RefreshCw)
                                        .label("从 Hub 导入")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.auto_discover_projects(cx);
                                        })),
                                )
                                .child(
                                    Button::new("up-scan-ws")
                                        .outline()
                                        .small()
                                        .icon(IconName::FolderOpen)
                                        .label("扫描工作区")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.import_workspace(window, cx);
                                        })),
                                )
                                .child(
                                    Button::new("up-add-project")
                                        .primary()
                                        .icon(IconName::Plus)
                                        .label("添加项目")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.add_single_project(window, cx);
                                        })),
                                ),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap_3()
                    .flex_wrap()
                    .justify_between()
                    .items_center()
                    .child(tabs)
                    .when(!self.show_editors_panel, |r| {
                        r.child(
                            div().w(px(263.0)).child(
                                Input::new(&self.search_input)
                                    .prefix(Icon::new(IconName::Search).small())
                                    .cleanable(true),
                            ),
                        )
                    }),
            );
        if self.show_editors_panel {
            return page.child(self.render_editors_panel(&editors, cx));
        }
        page.when_some(self.editing_project.as_ref(), |el, edit| {
            el.child(
                v_flex()
                    .w_full()
                    .p_4()
                    .gap_3()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().primary)
                    .bg(cx.theme().secondary)
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .child(format!("项目启动参数与备注：{}", edit.project_name)),
                    )
                    .child(Input::new(&edit.args_input))
                    .child(Input::new(&edit.notes_input))
                    .child(
                        h_flex()
                            .justify_end()
                            .gap_2()
                            .child(
                                Button::new("up-edit-cancel")
                                    .ghost()
                                    .small()
                                    .label("取消")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.editing_project = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("up-edit-save")
                                    .primary()
                                    .small()
                                    .label("保存配置")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.save_edit_panel(cx);
                                    })),
                            ),
                    ),
            )
        })
        .when_some(version_filter_bar, |el, bar| el.child(bar))
        .child(list)
    }
}
