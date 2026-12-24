use std::path::PathBuf;
use std::sync::Arc;

use drydock_core::packager::{
    LauncherPackOptions, PortablePackOptions, build_catalog, generate_keypair, pack_launcher, pack_portable,
    pack_unity,
};
use drydock_core::{Engine, to_pinyin_forms};
use drydock_manifest::{BUILTIN_REPOSITORY_ID, SourceKind, sanitize_user_path};
use drydock_win::{pick_file_async, pick_folder_async};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use tokio::runtime::Handle as TokioHandle;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PackTab {
    Portable,
    Unity,
    Catalog,
    Launcher,
}

#[derive(Debug, Clone, Copy)]
struct BrowseSpec {
    folder: bool,
    title: &'static str,
    filter_name: &'static str,
    exts: &'static [&'static str],
}

impl BrowseSpec {
    const fn folder(title: &'static str) -> Self {
        Self {
            folder: true,
            title,
            filter_name: "",
            exts: &[],
        }
    }

    const fn file(title: &'static str, filter_name: &'static str, exts: &'static [&'static str]) -> Self {
        Self {
            folder: false,
            title,
            filter_name,
            exts,
        }
    }
}

#[derive(Clone, Copy)]
struct PackWorkflowItem {
    id: &'static str,
    number: &'static str,
    icon: IconName,
    title: &'static str,
    detail: &'static str,
    tab: PackTab,
}

/// Graphical repository packager view unlocked when launching `drydock --pack`.
pub struct PackagerView {
    engine: Arc<Engine>,
    tokio: TokioHandle,
    tab: PackTab,

    // Portable form
    p_input: Entity<InputState>,
    p_directory: bool,
    p_entrypoint: Entity<InputState>,
    p_id: Entity<InputState>,
    p_name: Entity<InputState>,
    p_version: Entity<InputState>,
    p_category: Entity<InputState>,
    p_summary: Entity<InputState>,
    p_tags: Entity<InputState>,
    p_repo_dir: Entity<InputState>,
    p_repo_name: Entity<InputState>,
    p_auto_catalog: bool,

    // Unity form
    u_dir: Entity<InputState>,
    u_version: Entity<InputState>,
    u_changeset: Entity<InputState>,

    // Catalog form
    c_repo_dir: Entity<InputState>,
    c_repo_name: Entity<InputState>,
    c_sign_key: Entity<InputState>,

    // Launcher / Keygen form
    l_keygen_dir: Entity<InputState>,
    l_version: Entity<InputState>,
    l_launcher_exe: Entity<InputState>,
    l_helper_exe: Entity<InputState>,
    l_key_file: Entity<InputState>,
    l_out_dir: Entity<InputState>,
    l_mandatory: bool,

    busy: bool,
    output_log: Option<(bool, String)>,
}

impl PackagerView {
    pub fn new(engine: Arc<Engine>, tokio: TokioHandle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let snap = engine.snapshot();
        // Pre-populate repo directory & name from the user's first configured Local or SMB source!
        let default_fs_source = snap
            .config
            .sources
            .iter()
            .filter(|s| s.enabled && matches!(s.kind, SourceKind::Local | SourceKind::Smb))
            .min_by_key(|s| (s.id != BUILTIN_REPOSITORY_ID, s.priority));
        let prefill_repo_dir = default_fs_source.map(|s| s.url.as_str()).unwrap_or("");
        let prefill_repo_name = default_fs_source
            .map(|s| s.name.as_str())
            .filter(|n| !n.trim().is_empty())
            .unwrap_or("本地分发源");

        let mk = |placeholder: &'static str, default: &str, window: &mut Window, cx: &mut Context<Self>| {
            let def_owned = default.to_owned();
            cx.new(|cx| {
                let s = InputState::new(window, cx).placeholder(placeholder);
                if def_owned.is_empty() {
                    s
                } else {
                    s.default_value(def_owned)
                }
            })
        };

        Self {
            engine,
            tokio,
            tab: PackTab::Portable,
            p_input: mk("选择或粘贴 .exe / .zip / .tar.zst 路径", "", window, cx),
            p_directory: false,
            p_entrypoint: mk("相对应用目录的路径，如 bin/App.exe", "", window, cx),
            p_id: mk("小写字母/数字/连字符，如 free-unity-hub", "", window, cx),
            p_name: mk("应用显示名称（支持中文）", "", window, cx),
            p_version: mk("例如 1.0.0", "1.0.0", window, cx),
            p_category: mk("如 Tools / 内部工具 / 美术", "Tools", window, cx),
            p_summary: mk("一句话说明应用用途（显示在卡片上）", "", window, cx),
            p_tags: mk("逗号分隔，如 unity,内部,工具", "", window, cx),
            p_repo_dir: mk(
                "分发源仓库根目录（如 F:\\debug\\drydock-repo）",
                prefill_repo_dir,
                window,
                cx,
            ),
            p_repo_name: mk("仓库名称", prefill_repo_name, window, cx),
            p_auto_catalog: true,

            u_dir: mk("含 UnitySetup64*.exe 与模块包的目录", "", window, cx),
            u_version: mk("如 2022.3.50f1", "", window, cx),
            u_changeset: mk("可选 Changeset", "", window, cx),

            c_repo_dir: mk(
                "分发源仓库根目录（扫描 apps/*/manifest.json）",
                prefill_repo_dir,
                window,
                cx,
            ),
            c_repo_name: mk("仓库显示名称", prefill_repo_name, window, cx),
            c_sign_key: mk("可选：Ed25519 私钥路径（生成 catalog.json.sig）", "", window, cx),

            l_keygen_dir: mk("密钥输出目录（生成 drydock-release.key / .pub）", "", window, cx),
            l_version: mk("新版本号，如 0.2.0", "0.2.0", window, cx),
            l_launcher_exe: mk("新版本 drydock.exe 路径", "", window, cx),
            l_helper_exe: mk("可选：新版本 drydock-helper.exe 路径", "", window, cx),
            l_key_file: mk("Ed25519 私钥文件路径（drydock-release.key）", "", window, cx),
            l_out_dir: mk("输出目录（通常为 <repo>/launcher）", "", window, cx),
            l_mandatory: false,

            busy: false,
            output_log: None,
        }
    }

    fn run_bg<F>(&mut self, work: F, cx: &mut Context<Self>)
    where
        F: FnOnce() -> Result<String, String> + Send + 'static,
    {
        if self.busy {
            return;
        }
        self.busy = true;
        self.output_log = Some((true, "正在处理文件并生成仓库清单…".into()));
        cx.notify();

        let tokio = self.tokio.clone();
        let eng = Arc::clone(&self.engine);
        cx.spawn(async move |this, cx| {
            let res = tokio
                .spawn_blocking(work)
                .await
                .unwrap_or_else(|e| Err(format!("后台任务异常: {e}")));
            let succeeded = res.is_ok();
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                view.output_log = Some(match res {
                    Ok(msg) => (true, msg),
                    Err(err) => (false, err),
                });
                cx.notify();
            });
            if succeeded {
                tokio.spawn(async move {
                    if let Err(error) = eng.refresh_catalog().await {
                        eng.set_notice(Some(format!("文件已生成，刷新应用列表失败：{error}")))
                            .await;
                    }
                });
            }
        })
        .detach();
    }

    fn browse_into_input(
        &mut self,
        target: Entity<InputState>,
        spec: BrowseSpec,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let current = sanitize_user_path(&target.read(cx).value());
        let initial = if target == self.p_entrypoint && self.p_directory {
            PathBuf::from(sanitize_user_path(&self.p_input.read(cx).value()))
                .join(&current)
                .display()
                .to_string()
        } else {
            current
        };
        let initial_dir = if initial.is_empty() {
            None
        } else {
            let p = PathBuf::from(&initial);
            if spec.folder
                || (target == self.p_entrypoint
                    && self.p_directory
                    && self.p_entrypoint.read(cx).value().is_empty())
            {
                Some(p)
            } else {
                p.parent().map(std::path::Path::to_path_buf)
            }
        };
        let rx = if spec.folder {
            pick_folder_async(spec.title, initial_dir)
        } else {
            pick_file_async(spec.title, spec.filter_name, spec.exts, initial_dir)
        };

        cx.spawn_in(window, async move |this, cx| {
            let Ok(Some(path)) = rx.await else {
                return;
            };
            let _ = this.update_in(cx, |view, window, cx| {
                let text = if target == view.p_entrypoint {
                    let root = PathBuf::from(sanitize_user_path(&view.p_input.read(cx).value()));
                    match relative_entrypoint(&root, &path) {
                        Some(relative) => relative,
                        None => {
                            view.output_log = Some((false, "启动文件需要位于所选应用目录内。".into()));
                            cx.notify();
                            return;
                        }
                    }
                } else {
                    path.display().to_string()
                };
                target.update(cx, |state, cx| {
                    state.set_value(text, window, cx);
                });
                if target == view.p_input {
                    let raw_stem = if view.p_directory {
                        path.file_name()
                    } else {
                        path.file_stem()
                    }
                    .and_then(|s| s.to_str())
                    .unwrap_or("");
                    let stem = raw_stem.strip_suffix(".tar").unwrap_or(raw_stem);
                    let slug = slugify_id_with_pinyin(stem);
                    if view.p_id.read(cx).value().trim().is_empty() && !slug.is_empty() {
                        view.p_id.update(cx, |s, cx| s.set_value(slug, window, cx));
                    }
                    if view.p_name.read(cx).value().trim().is_empty() {
                        view.p_name
                            .update(cx, |s, cx| s.set_value(stem.to_owned(), window, cx));
                    }
                    let entrypoint = if !view.p_directory
                        && path
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                    {
                        path.file_name()
                            .map(|name| name.to_string_lossy().into_owned())
                            .unwrap_or_default()
                    } else {
                        String::new()
                    };
                    view.p_entrypoint
                        .update(cx, |state, cx| state.set_value(entrypoint, window, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn submit_portable(&mut self, cx: &mut Context<Self>) {
        let input = sanitize_user_path(&self.p_input.read(cx).value());
        let id = self.p_id.read(cx).value().trim().to_ascii_lowercase();
        let name = self.p_name.read(cx).value().trim().to_owned();
        let version = self.p_version.read(cx).value().trim().to_owned();
        let category = self.p_category.read(cx).value().trim().to_owned();
        let summary = self.p_summary.read(cx).value().trim().to_owned();
        let tags_raw = self.p_tags.read(cx).value().to_string();
        let repo_dir = sanitize_user_path(&self.p_repo_dir.read(cx).value());
        let repo_name = self.p_repo_name.read(cx).value().trim().to_owned();
        let auto_catalog = self.p_auto_catalog;
        let directory = self.p_directory;
        let entrypoint_text = sanitize_user_path(&self.p_entrypoint.read(cx).value());
        let entrypoint = entrypoint_text;

        if input.is_empty() || id.is_empty() || name.is_empty() || version.is_empty() || repo_dir.is_empty() {
            self.output_log = Some((
                false,
                "请填写源文件、应用 ID、显示名称、版本号和仓库根目录。".into(),
            ));
            cx.notify();
            return;
        }
        if entrypoint.is_empty() && (directory || !input.to_ascii_lowercase().ends_with(".exe")) {
            self.output_log = Some((
                false,
                "请填写启动文件在应用目录或压缩包内的相对路径，例如 bin/App.exe。".into(),
            ));
            cx.notify();
            return;
        }
        let tags: Vec<String> = tags_raw
            .split([',', '，', ' '])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        let repo_path = PathBuf::from(&repo_dir);
        let out_dir = repo_path.join("apps").join(&id);

        self.run_bg(
            move || {
                if directory != PathBuf::from(&input).is_dir() {
                    return Err(if directory {
                        "请选择已安装应用的完整目录。".into()
                    } else {
                        "请选择应用文件，或切换到“迁入已有应用目录”。".into()
                    });
                }
                let entrypoint = if directory && PathBuf::from(&entrypoint).is_absolute() {
                    relative_entrypoint(&PathBuf::from(&input), &PathBuf::from(&entrypoint))
                        .ok_or_else(|| "启动文件需要位于所选应用目录内。".to_owned())?
                } else {
                    entrypoint
                };
                let manifest = pack_portable(&PortablePackOptions {
                    id: id.clone(),
                    name,
                    version,
                    input: PathBuf::from(input),
                    entrypoint: (!entrypoint.is_empty()).then_some(entrypoint),
                    subdir: None,
                    category: Some(category),
                    summary: Some(summary),
                    tags,
                    out_dir,
                    notes: String::new(),
                })
                .map_err(|e| format!("打包失败: {e}"))?;

                let mut msg = format!("已生成应用清单：{}", manifest.display());
                if auto_catalog {
                    let rname = if repo_name.is_empty() {
                        "本地分发源".to_owned()
                    } else {
                        repo_name
                    };
                    let (cat_path, count) = build_catalog(&repo_path, &rname, None)
                        .map_err(|e| format!("清单已写入，但生成 catalog.json 失败: {e}"))?;
                    msg.push_str(&format!(
                        "\n已自动刷新仓库索引：{}（共收录 {count} 个应用）",
                        cat_path.display()
                    ));
                }
                Ok(msg)
            },
            cx,
        );
    }

    fn submit_unity(&mut self, cx: &mut Context<Self>) {
        let dir = sanitize_user_path(&self.u_dir.read(cx).value());
        let version = self.u_version.read(cx).value().trim().to_owned();
        let changeset = self.u_changeset.read(cx).value().trim().to_owned();
        if dir.is_empty() || version.is_empty() {
            self.output_log = Some((
                false,
                "请填写 Unity 目录路径和版本号（例如 2022.3.50f1）。".into(),
            ));
            cx.notify();
            return;
        }
        let dir_path = PathBuf::from(dir);
        self.run_bg(
            move || {
                let manifest = pack_unity(
                    &version,
                    if changeset.is_empty() {
                        None
                    } else {
                        Some(changeset)
                    },
                    &dir_path,
                )
                .map_err(|e| format!("Unity 打包失败: {e}"))?;
                Ok(format!("已扫描并生成 Unity 清单：{}", manifest.display()))
            },
            cx,
        );
    }

    fn submit_catalog(&mut self, cx: &mut Context<Self>) {
        let repo_dir = sanitize_user_path(&self.c_repo_dir.read(cx).value());
        let repo_name = self.c_repo_name.read(cx).value().trim().to_owned();
        let sign_key = sanitize_user_path(&self.c_sign_key.read(cx).value());
        if repo_dir.is_empty() || repo_name.is_empty() {
            self.output_log = Some((false, "请填写仓库根目录和仓库名称。".into()));
            cx.notify();
            return;
        }
        let key_opt = if sign_key.is_empty() {
            None
        } else {
            Some(PathBuf::from(sign_key))
        };
        self.run_bg(
            move || {
                let (cat_path, count) =
                    build_catalog(&PathBuf::from(repo_dir), &repo_name, key_opt.as_deref())
                        .map_err(|e| format!("生成索引失败: {e}"))?;
                Ok(format!(
                    "已生成仓库索引：{}（共收录 {count} 个应用）",
                    cat_path.display()
                ))
            },
            cx,
        );
    }

    fn submit_keygen(&mut self, cx: &mut Context<Self>) {
        let out = sanitize_user_path(&self.l_keygen_dir.read(cx).value());
        if out.is_empty() {
            self.output_log = Some((false, "请先选择密钥输出目录。".into()));
            cx.notify();
            return;
        }
        self.run_bg(
            move || {
                let res =
                    generate_keypair(&PathBuf::from(out)).map_err(|e| format!("生成密钥对失败: {e}"))?;
                Ok(format!(
                    "已生成 Ed25519 密钥对：\n私钥（妥善保管）：{}\n公钥：{}\nRust 公钥常量：{:?}",
                    res.private_key_path.display(),
                    res.public_key_path.display(),
                    res.public_key_bytes
                ))
            },
            cx,
        );
    }

    fn submit_launcher(&mut self, cx: &mut Context<Self>) {
        let version = self.l_version.read(cx).value().trim().to_owned();
        let launcher_exe = sanitize_user_path(&self.l_launcher_exe.read(cx).value());
        let helper_exe = sanitize_user_path(&self.l_helper_exe.read(cx).value());
        let key_file = sanitize_user_path(&self.l_key_file.read(cx).value());
        let out_dir = sanitize_user_path(&self.l_out_dir.read(cx).value());
        let mandatory = self.l_mandatory;
        if version.is_empty() || launcher_exe.is_empty() || key_file.is_empty() || out_dir.is_empty() {
            self.output_log = Some((false, "请填写新版本号、drydock.exe、私钥文件和输出目录。".into()));
            cx.notify();
            return;
        }
        self.run_bg(
            move || {
                let (json_path, sig_path) = pack_launcher(&LauncherPackOptions {
                    version,
                    channel: "stable".to_owned(),
                    platform: "windows-x86_64".to_owned(),
                    launcher_exe: PathBuf::from(launcher_exe),
                    helper_exe: if helper_exe.is_empty() {
                        None
                    } else {
                        Some(PathBuf::from(helper_exe))
                    },
                    key_path: PathBuf::from(key_file),
                    mandatory,
                    notes: String::new(),
                    out_dir: PathBuf::from(out_dir),
                })
                .map_err(|e| format!("签发自更新包失败: {e}"))?;
                Ok(format!(
                    "已签发自更新清单：\n{}\n{}",
                    json_path.display(),
                    sig_path.display()
                ))
            },
            cx,
        );
    }

    fn field_label(text: &'static str, cx: &Context<Self>) -> impl IntoElement {
        div()
            .text_xs()
            .font_semibold()
            .text_color(cx.theme().muted_foreground)
            .child(text)
    }

    fn path_row(
        &self,
        label: &'static str,
        btn_id: &'static str,
        input: &Entity<InputState>,
        spec: BrowseSpec,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let target = input.clone();
        let icon = if spec.folder {
            IconName::FolderOpen
        } else {
            IconName::File
        };
        v_flex().gap_1().child(Self::field_label(label, cx)).child(
            h_flex()
                .gap_2()
                .items_center()
                .child(div().flex_1().min_w_0().child(Input::new(input).cleanable(true)))
                .child(
                    Button::new(btn_id)
                        .outline()
                        .small()
                        .icon(icon)
                        .label("选择")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.browse_into_input(target.clone(), spec, window, cx);
                        })),
                ),
        )
    }

    fn workflow_item(&self, item: PackWorkflowItem, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.tab == item.tab;
        let text_color = if active {
            cx.theme().primary_foreground
        } else {
            cx.theme().foreground
        };
        h_flex()
            .id(item.id)
            .w_full()
            .gap_3()
            .px_3()
            .py_3()
            .rounded_lg()
            .items_start()
            .cursor_pointer()
            .when(active, |el| el.bg(cx.theme().primary).text_color(text_color))
            .when(!active, |el| {
                el.bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().border)
                    .hover(|s| s.bg(cx.theme().accent))
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tab = item.tab;
                cx.notify();
            }))
            .child(
                div()
                    .w(px(34.0))
                    .h(px(34.0))
                    .rounded_lg()
                    .items_center()
                    .justify_center()
                    .bg(if active {
                        cx.theme().background
                    } else {
                        cx.theme().secondary
                    })
                    .child(Icon::new(item.icon).small().text_color(if active {
                        cx.theme().primary
                    } else {
                        cx.theme().muted_foreground
                    })),
            )
            .child(
                v_flex()
                    .flex_1()
                    .gap(px(2.0))
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(if active {
                                        cx.theme().primary_foreground
                                    } else {
                                        cx.theme().primary
                                    })
                                    .child(item.number),
                            )
                            .child(div().text_sm().font_semibold().child(item.title)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(if active {
                                cx.theme().primary_foreground
                            } else {
                                cx.theme().muted_foreground
                            })
                            .child(item.detail),
                    ),
            )
    }

    fn workflow_section(
        title: &'static str,
        description: &'static str,
        icon: IconName,
        content: impl IntoElement,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        v_flex()
            .w_full()
            .gap_3()
            .p_4()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .items_start()
                    .child(
                        div()
                            .p_2()
                            .rounded_lg()
                            .bg(cx.theme().secondary)
                            .child(Icon::new(icon).small().text_color(cx.theme().primary)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .gap(px(2.0))
                            .child(div().text_sm().font_semibold().child(title))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(description),
                            ),
                    ),
            )
            .child(content)
    }

    fn render_portable_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let repo_dir = sanitize_user_path(&self.p_repo_dir.read(cx).value());
        let app_id = self.p_id.read(cx).value().trim().to_owned();
        let publish_path = if repo_dir.is_empty() || app_id.is_empty() {
            "填写仓库和应用 ID 后显示发布目录".to_owned()
        } else {
            PathBuf::from(repo_dir)
                .join("apps")
                .join(&app_id)
                .display()
                .to_string()
        };
        let entrypoint_field = if self.p_directory {
            self.path_row(
                "应用启动文件（须位于所选目录内）",
                "pk-browse-entrypoint",
                &self.p_entrypoint,
                BrowseSpec::file("选择应用启动文件", "应用程序", &["exe"]),
                cx,
            )
            .into_any_element()
        } else if !sanitize_user_path(&self.p_input.read(cx).value())
            .to_ascii_lowercase()
            .ends_with(".exe")
        {
            v_flex()
                .gap_1()
                .child(Self::field_label("启动文件在包内的相对路径", cx))
                .child(Input::new(&self.p_entrypoint).cleanable(true))
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child("单个 .exe 可留空。压缩包请填写包内路径，例如 MyApp/bin/App.exe。"),
                )
                .into_any_element()
        } else {
            div().into_any_element()
        };

        v_flex()
            .w_full()
            .gap_3()
            .child(Self::workflow_section(
                "01 · 选择应用来源",
                "把分发包加入仓库，或把本机已安装的绿色应用目录迁入。",
                IconName::FolderOpen,
                v_flex()
                    .w_full()
                    .gap_3()
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .flex_wrap()
                            .child(
                                Button::new("pk-source-file")
                                    .small()
                                    .map(|button| {
                                        if self.p_directory {
                                            button.outline()
                                        } else {
                                            button.primary()
                                        }
                                    })
                                    .icon(IconName::File)
                                    .label("分发包文件")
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
                                    .small()
                                    .map(|button| {
                                        if self.p_directory {
                                            button.primary()
                                        } else {
                                            button.outline()
                                        }
                                    })
                                    .icon(IconName::FolderOpen)
                                    .label("已安装应用目录")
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
                            "现有应用目录"
                        } else {
                            "应用文件（.exe / .zip / .tar.zst）"
                        },
                        "pk-browse-input",
                        &self.p_input,
                        if self.p_directory {
                            BrowseSpec::folder("选择已安装应用的完整目录")
                        } else {
                            BrowseSpec::file("选择要发布的应用文件", "应用包", &["exe", "zip", "zst"])
                        },
                        cx,
                    ))
                    .child(entrypoint_field),
                cx,
            ))
            .child(Self::workflow_section(
                "02 · 检查应用信息",
                "确认应用库显示名称、版本和搜索信息。应用 ID 用于生成仓库目录。",
                IconName::LayoutDashboard,
                v_flex()
                    .w_full()
                    .gap_3()
                    .child(
                        h_flex()
                            .w_full()
                            .gap_3()
                            .flex_wrap()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(180.0))
                                    .gap_1()
                                    .child(Self::field_label("应用 ID", cx))
                                    .child(Input::new(&self.p_id)),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(180.0))
                                    .gap_1()
                                    .child(Self::field_label("显示名称", cx))
                                    .child(Input::new(&self.p_name)),
                            )
                            .child(
                                v_flex()
                                    .w(px(140.0))
                                    .gap_1()
                                    .child(Self::field_label("版本", cx))
                                    .child(Input::new(&self.p_version)),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap_3()
                            .flex_wrap()
                            .child(
                                v_flex()
                                    .w(px(200.0))
                                    .gap_1()
                                    .child(Self::field_label("分类", cx))
                                    .child(Input::new(&self.p_category)),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(220.0))
                                    .gap_1()
                                    .child(Self::field_label("搜索标签（逗号分隔）", cx))
                                    .child(Input::new(&self.p_tags)),
                            ),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .gap_1()
                            .child(Self::field_label("应用简介", cx))
                            .child(Input::new(&self.p_summary)),
                    ),
                cx,
            ))
            .child(Self::workflow_section(
                "03 · 发布到仓库",
                "仓库目录将创建为 apps/<应用 ID>。发布完成后可自动刷新应用库。",
                IconName::HardDrive,
                v_flex()
                    .w_full()
                    .gap_3()
                    .child(self.path_row(
                        "目标仓库根目录",
                        "pk-browse-repo",
                        &self.p_repo_dir,
                        BrowseSpec::folder("选择目标分发源仓库"),
                        cx,
                    ))
                    .child(
                        h_flex()
                            .w_full()
                            .gap_3()
                            .flex_wrap()
                            .items_center()
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(240.0))
                                    .gap_1()
                                    .child(Self::field_label("将写入目录", cx))
                                    .child(
                                        div()
                                            .px_3()
                                            .py_2()
                                            .rounded_lg()
                                            .bg(cx.theme().secondary)
                                            .text_xs()
                                            .child(publish_path),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .flex_1()
                                    .min_w(px(200.0))
                                    .gap_1()
                                    .child(Self::field_label("仓库名称", cx))
                                    .child(Input::new(&self.p_repo_name)),
                            ),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .gap_3()
                            .px_3()
                            .py_3()
                            .rounded_lg()
                            .bg(cx.theme().secondary)
                            .justify_between()
                            .items_center()
                            .flex_wrap()
                            .child(
                                v_flex()
                                    .gap(px(2.0))
                                    .child(div().text_sm().font_semibold().child("发布后更新应用库"))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child("重新扫描仓库并生成 catalog.json"),
                                    ),
                            )
                            .child(
                                Switch::new("pk-auto-cat")
                                    .accessibility_label("打包后自动刷新 catalog.json")
                                    .checked(self.p_auto_catalog)
                                    .on_change(cx.listener(|this, checked, _, cx| {
                                        this.p_auto_catalog = *checked;
                                        cx.notify();
                                    })),
                            ),
                    ),
                cx,
            ))
            .child(
                h_flex().w_full().justify_end().child(
                    Button::new("pk-run-portable")
                        .primary()
                        .loading(self.busy)
                        .icon(IconName::ArrowUp)
                        .label(if self.busy {
                            "正在发布..."
                        } else if self.p_directory {
                            "迁入目录并发布"
                        } else {
                            "打包并发布应用"
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.submit_portable(cx))),
                ),
            )
    }

    fn render_unity_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .gap_4()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .p_3()
                    .rounded_lg()
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(Icon::new(IconName::Cpu).text_color(cx.theme().primary))
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(div().text_sm().font_semibold().child("登记 Unity 编辑器分发包"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("选择包含安装程序和模块的目录，扫描后生成可安装清单。"),
                            ),
                    ),
            )
            .child(self.path_row(
                "Unity 官方安装包目录（包含 UnitySetup64*.exe 及 Android/IL2CPP/SDK/NDK/JDK）",
                "pk-browse-unity",
                &self.u_dir,
                BrowseSpec::folder("选择 Unity 安装包目录"),
                cx,
            ))
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .child(Self::field_label("Unity 版本号", cx))
                            .child(Input::new(&self.u_version)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .child(Self::field_label("Changeset（可选）", cx))
                            .child(Input::new(&self.u_changeset)),
                    ),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("pk-run-unity")
                        .primary()
                        .loading(self.busy)
                        .icon(IconName::Cpu)
                        .label(if self.busy {
                            "扫描中..."
                        } else {
                            "扫描并生成 Unity 清单"
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.submit_unity(cx))),
                ),
            )
    }

    fn render_catalog_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .gap_4()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .p_3()
                    .rounded_lg()
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(Icon::new(IconName::RefreshCw).text_color(cx.theme().primary))
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(div().text_sm().font_semibold().child("重建仓库索引"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("扫描 apps 目录，生成 catalog.json，可选同步签名。"),
                            ),
                    ),
            )
            .child(self.path_row(
                "分发源仓库根目录",
                "pk-browse-cat-repo",
                &self.c_repo_dir,
                BrowseSpec::folder("选择仓库根目录"),
                cx,
            ))
            .child(
                v_flex()
                    .gap_1()
                    .child(Self::field_label("仓库显示名称", cx))
                    .child(Input::new(&self.c_repo_name)),
            )
            .child(self.path_row(
                "Ed25519 私钥文件（可选，填了会同步生成 catalog.json.sig）",
                "pk-browse-cat-key",
                &self.c_sign_key,
                BrowseSpec::file("选择私钥文件", "Key", &["key"]),
                cx,
            ))
            .child(
                h_flex().justify_end().child(
                    Button::new("pk-run-catalog")
                        .primary()
                        .loading(self.busy)
                        .icon(IconName::RefreshCw)
                        .label(if self.busy {
                            "生成中..."
                        } else {
                            "重建仓库 catalog.json"
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.submit_catalog(cx))),
                ),
            )
    }

    fn render_launcher_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .gap_4()
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .p_3()
                    .rounded_lg()
                    .bg(cx.theme().background)
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(Icon::new(IconName::Settings2).text_color(cx.theme().primary))
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(div().text_sm().font_semibold().child("签发 Drydock 自更新包"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("先生成或选择签名密钥，再填写版本和输出目录。"),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .gap_3()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .child("1. 生成 Ed25519 发布签名密钥对"),
                    )
                    .child(self.path_row(
                        "密钥输出目录",
                        "pk-browse-keygen",
                        &self.l_keygen_dir,
                        BrowseSpec::folder("选择密钥输出目录"),
                        cx,
                    ))
                    .child(
                        h_flex().justify_end().child(
                            Button::new("pk-run-keygen")
                                .outline()
                                .small()
                                .label("生成密钥对")
                                .on_click(cx.listener(|this, _, _, cx| this.submit_keygen(cx))),
                        ),
                    ),
            )
            .child(
                v_flex()
                    .gap_3()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .child("2. 签发 Drydock 自更新包（launcher.json + .sig）"),
                    )
                    .child(
                        v_flex()
                            .gap_1()
                            .child(Self::field_label("新版本号", cx))
                            .child(Input::new(&self.l_version)),
                    )
                    .child(self.path_row(
                        "新版本 drydock.exe",
                        "pk-browse-lexe",
                        &self.l_launcher_exe,
                        BrowseSpec::file("选择 drydock.exe", "Executable", &["exe"]),
                        cx,
                    ))
                    .child(self.path_row(
                        "新版本 drydock-helper.exe（可选）",
                        "pk-browse-hexe",
                        &self.l_helper_exe,
                        BrowseSpec::file("选择 drydock-helper.exe", "Executable", &["exe"]),
                        cx,
                    ))
                    .child(self.path_row(
                        "Ed25519 私钥文件",
                        "pk-browse-lkey",
                        &self.l_key_file,
                        BrowseSpec::file("选择私钥文件", "Key", &["key"]),
                        cx,
                    ))
                    .child(self.path_row(
                        "输出目录（如 <repo>/launcher）",
                        "pk-browse-lout",
                        &self.l_out_dir,
                        BrowseSpec::folder("选择输出目录"),
                        cx,
                    ))
                    .child(
                        h_flex()
                            .justify_between()
                            .items_center()
                            .child(div().text_sm().child("标记为强制更新（mandatory）"))
                            .child(
                                Switch::new("pk-mandatory")
                                    .accessibility_label("标记为强制更新")
                                    .checked(self.l_mandatory)
                                    .on_change(cx.listener(|this, checked, _, cx| {
                                        this.l_mandatory = *checked;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        h_flex().justify_end().child(
                            Button::new("pk-run-launcher")
                                .primary()
                                .loading(self.busy)
                                .label(if self.busy {
                                    "签发中..."
                                } else {
                                    "生成签名自更新清单"
                                })
                                .on_click(cx.listener(|this, _, _, cx| this.submit_launcher(cx))),
                        ),
                    ),
            )
    }
}

fn relative_entrypoint(root: &std::path::Path, entrypoint: &std::path::Path) -> Option<String> {
    if root.as_os_str().is_empty() {
        return None;
    }
    let mut entry_components = entrypoint.components();
    for root_component in root.components() {
        let entry_component = entry_components.next()?;
        let root_name = root_component.as_os_str();
        let entry_name = entry_component.as_os_str();
        #[cfg(windows)]
        let matches =
            root_name.to_string_lossy().to_lowercase() == entry_name.to_string_lossy().to_lowercase();
        #[cfg(not(windows))]
        let matches = root_name == entry_name;
        if !matches {
            return None;
        }
    }
    let relative = entry_components.as_path();
    let text = relative.to_str()?;
    if text.is_empty()
        || relative
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
    {
        return None;
    }
    Some(text.replace('\\', "/"))
}

impl Render for PackagerView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.tab {
            PackTab::Portable => self.render_portable_form(cx).into_any_element(),
            PackTab::Unity => self.render_unity_form(cx).into_any_element(),
            PackTab::Catalog => self.render_catalog_form(cx).into_any_element(),
            PackTab::Launcher => self.render_launcher_form(cx).into_any_element(),
        };

        let (title, description, icon, step) = match self.tab {
            PackTab::Portable => (
                "发布一个应用",
                "把应用文件或本机现有目录整理成可安装的仓库应用。",
                IconName::SquareTerminal,
                "01",
            ),
            PackTab::Unity => (
                "发布 Unity 编辑器",
                "扫描安装程序和模块包，生成可分发的编辑器清单。",
                IconName::Cpu,
                "02",
            ),
            PackTab::Catalog => (
                "更新仓库索引",
                "根据 apps 目录中的清单重建应用库索引。",
                IconName::RefreshCw,
                "03",
            ),
            PackTab::Launcher => (
                "签发 Drydock 更新",
                "管理发布密钥并生成带签名的自更新清单。",
                IconName::Settings2,
                "04",
            ),
        };

        v_flex()
            .w_full()
            .gap_4()
            .child(
                h_flex()
                    .w_full()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .p_2()
                            .rounded_lg()
                            .bg(cx.theme().secondary)
                            .child(Icon::new(IconName::Frame).text_color(cx.theme().primary)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .gap(px(2.0))
                            .child(div().text_xl().font_bold().child("发布工作台"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("仓库应用 · Unity 编辑器 · 索引维护 · 启动器签名"),
                            ),
                    )
                    .when(self.busy, |el| {
                        el.child(
                            h_flex()
                                .gap_2()
                                .px_3()
                                .py_2()
                                .rounded_full()
                                .bg(cx.theme().secondary)
                                .items_center()
                                .child(Icon::new(IconName::Loader).small().text_color(cx.theme().primary))
                                .child(div().text_xs().font_semibold().child("正在生成")),
                        )
                    }),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap_4()
                    .items_start()
                    .flex_wrap()
                    .child(
                        v_flex()
                            .w(px(224.0))
                            .min_w(px(210.0))
                            .flex_shrink_0()
                            .gap_2()
                            .p_3()
                            .rounded_xl()
                            .border_1()
                            .border_color(cx.theme().border)
                            .bg(cx.theme().secondary)
                            .child(
                                div()
                                    .px_2()
                                    .pb_1()
                                    .text_xs()
                                    .font_semibold()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("发布任务"),
                            )
                            .child(self.workflow_item(
                                PackWorkflowItem {
                                    id: "pk-tab-portable",
                                    number: "01",
                                    icon: IconName::SquareTerminal,
                                    title: "应用发布",
                                    detail: "迁入应用目录或打包文件",
                                    tab: PackTab::Portable,
                                },
                                cx,
                            ))
                            .child(self.workflow_item(
                                PackWorkflowItem {
                                    id: "pk-tab-unity",
                                    number: "02",
                                    icon: IconName::Cpu,
                                    title: "Unity 编辑器",
                                    detail: "整理版本与安装模块",
                                    tab: PackTab::Unity,
                                },
                                cx,
                            ))
                            .child(self.workflow_item(
                                PackWorkflowItem {
                                    id: "pk-tab-catalog",
                                    number: "03",
                                    icon: IconName::RefreshCw,
                                    title: "仓库索引",
                                    detail: "重建应用目录索引",
                                    tab: PackTab::Catalog,
                                },
                                cx,
                            ))
                            .child(self.workflow_item(
                                PackWorkflowItem {
                                    id: "pk-tab-launcher",
                                    number: "04",
                                    icon: IconName::Settings2,
                                    title: "更新签名",
                                    detail: "密钥和启动器发布",
                                    tab: PackTab::Launcher,
                                },
                                cx,
                            ))
                            .child(
                                v_flex()
                                    .mt_1()
                                    .p_3()
                                    .gap_1()
                                    .rounded_lg()
                                    .bg(cx.theme().background)
                                    .child(div().text_xs().font_semibold().child("发布流程"))
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(cx.theme().muted_foreground)
                                            .child("选择来源 → 检查信息 → 写入仓库"),
                                    ),
                            ),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(340.0))
                            .gap_3()
                            .child(
                                h_flex()
                                    .w_full()
                                    .gap_3()
                                    .items_center()
                                    .child(div().p_2().rounded_lg().bg(cx.theme().primary).child(
                                        Icon::new(icon).small().text_color(cx.theme().primary_foreground),
                                    ))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .gap(px(2.0))
                                            .child(
                                                h_flex()
                                                    .gap_2()
                                                    .items_center()
                                                    .child(
                                                        div()
                                                            .text_xs()
                                                            .font_semibold()
                                                            .text_color(cx.theme().primary)
                                                            .child(step),
                                                    )
                                                    .child(div().text_lg().font_bold().child(title)),
                                            )
                                            .child(
                                                div()
                                                    .text_xs()
                                                    .text_color(cx.theme().muted_foreground)
                                                    .child(description),
                                            ),
                                    ),
                            )
                            .child(
                                v_flex()
                                    .w_full()
                                    .p_4()
                                    .rounded_xl()
                                    .border_1()
                                    .border_color(cx.theme().border)
                                    .bg(cx.theme().secondary)
                                    .child(body),
                            )
                            .when_some(self.output_log.clone(), |el, (ok, msg)| {
                                let (icon, border) = if self.busy {
                                    (IconName::Loader, cx.theme().primary)
                                } else if ok {
                                    (IconName::CircleCheck, cx.theme().success)
                                } else {
                                    (IconName::CircleAlert, cx.theme().danger)
                                };
                                el.child(
                                    h_flex()
                                        .w_full()
                                        .p_4()
                                        .gap_3()
                                        .items_start()
                                        .rounded_xl()
                                        .border_1()
                                        .border_color(border)
                                        .bg(cx.theme().secondary)
                                        .child(Icon::new(icon).text_color(border))
                                        .child(
                                            v_flex()
                                                .flex_1()
                                                .gap_1()
                                                .child(div().text_xs().font_semibold().child(if self.busy {
                                                    "正在处理"
                                                } else if ok {
                                                    "发布已完成"
                                                } else {
                                                    "请检查后重试"
                                                }))
                                                .child(div().text_xs().child(msg)),
                                        ),
                                )
                            }),
                    ),
            )
    }
}

/// Converts a filename stem (including Chinese characters via Pinyin and `.tar.zst` stems)
/// into a valid Drydock `app_id` (`^[a-z0-9][a-z0-9._-]{1,63}$`).
fn slugify_id_with_pinyin(stem: &str) -> String {
    let (pinyin_full, _) = to_pinyin_forms(stem);
    let candidate_src = if stem.is_ascii() { stem } else { &pinyin_full };

    let mut out = String::new();
    let mut last_dash = false;
    for ch in candidate_src.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_') {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= 60 {
            break;
        }
    }
    let trimmed = out.trim_matches(['-', '.', '_']).to_owned();
    if trimmed.len() >= 2 && trimmed.as_bytes()[0].is_ascii_alphanumeric() {
        trimmed
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::relative_entrypoint;
    use std::path::Path;

    #[test]
    fn entrypoint_must_be_within_the_application_directory() {
        assert_eq!(
            relative_entrypoint(Path::new("apps/tool"), Path::new("apps/tool/bin/app.exe")),
            Some("bin/app.exe".into())
        );
        assert_eq!(
            relative_entrypoint(Path::new("apps/tool"), Path::new("apps/toolbar/app.exe")),
            None
        );
        assert_eq!(
            relative_entrypoint(Path::new("apps/tool"), Path::new("apps/tool/../other/app.exe")),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn entrypoint_comparison_accepts_windows_path_casing() {
        assert_eq!(
            relative_entrypoint(Path::new(r"D:\Apps\Tool"), Path::new(r"d:\apps\TOOL\bin\App.exe")),
            Some("bin/App.exe".into())
        );
    }
}
