use std::path::PathBuf;
use std::sync::Arc;

use drydock_core::packager::{
    LauncherPackOptions, PortablePackOptions, build_catalog, generate_keypair, pack_launcher, pack_portable,
    pack_unity,
};
use drydock_core::{Engine, to_pinyin_forms};
use drydock_manifest::{SourceKind, sanitize_user_path};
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
use gpui_kit::{AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Window, div, px};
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

/// Graphical repository packager view unlocked when launching `drydock --pack`.
pub struct PackagerView {
    engine: Arc<Engine>,
    tokio: TokioHandle,
    tab: PackTab,

    // Portable form
    p_input: Entity<InputState>,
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
            .find(|s| matches!(s.kind, SourceKind::Local | SourceKind::Smb));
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
        self.output_log = Some((true, "正在后台计算 SHA-256 并生成清单，请稍候...".into()));
        cx.notify();

        let tokio = self.tokio.clone();
        let eng = Arc::clone(&self.engine);
        cx.spawn(async move |this, cx| {
            let res = tokio
                .spawn_blocking(work)
                .await
                .unwrap_or_else(|e| Err(format!("后台任务异常: {e}")));
            if res.is_ok() {
                let refresh_engine = Arc::clone(&eng);
                let _ = tokio
                    .spawn(async move { refresh_engine.refresh_catalog().await })
                    .await;
            }
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                view.output_log = Some(match res {
                    Ok(msg) => (true, msg),
                    Err(err) => (false, err),
                });
                cx.notify();
            });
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
        let initial = sanitize_user_path(&target.read(cx).value());
        let initial_dir = if initial.is_empty() {
            None
        } else {
            let p = PathBuf::from(&initial);
            if p.is_dir() {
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
                let text = path.display().to_string();
                target.update(cx, |state, cx| {
                    state.set_value(text, window, cx);
                });
                if target == view.p_input
                    && let Some(raw_stem) = path.file_stem().and_then(|s| s.to_str())
                {
                    let stem = raw_stem.strip_suffix(".tar").unwrap_or(raw_stem);
                    let slug = slugify_id_with_pinyin(stem);
                    if view.p_id.read(cx).value().trim().is_empty() && !slug.is_empty() {
                        view.p_id.update(cx, |s, cx| s.set_value(slug, window, cx));
                    }
                    if view.p_name.read(cx).value().trim().is_empty() {
                        view.p_name
                            .update(cx, |s, cx| s.set_value(stem.to_owned(), window, cx));
                    }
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

        if input.is_empty() || id.is_empty() || name.is_empty() || version.is_empty() || repo_dir.is_empty() {
            self.output_log = Some((
                false,
                "请填写源文件、应用 ID、显示名称、版本号和仓库根目录。".into(),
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
                let manifest = pack_portable(&PortablePackOptions {
                    id: id.clone(),
                    name,
                    version,
                    input: PathBuf::from(input),
                    entrypoint: None,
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
                .child(div().flex_1().child(Input::new(input)))
                .child(
                    Button::new(btn_id)
                        .outline()
                        .small()
                        .icon(icon)
                        .label("浏览...")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.browse_into_input(target.clone(), spec, window, cx);
                        })),
                ),
        )
    }

    fn render_portable_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .gap_4()
            .child(self.path_row(
                "源文件（单文件 .exe 或绿色压缩包 .zip / .tar.zst）",
                "pk-browse-input",
                &self.p_input,
                BrowseSpec::file("选择要打包的应用文件", "应用包", &["exe", "zip", "zst"]),
                cx,
            ))
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .child(Self::field_label("应用 ID（支持自动转拼音）", cx))
                            .child(Input::new(&self.p_id)),
                    )
                    .child(
                        v_flex()
                            .flex_1()
                            .gap_1()
                            .child(Self::field_label("应用显示名称", cx))
                            .child(Input::new(&self.p_name)),
                    )
                    .child(
                        v_flex()
                            .w(px(140.0))
                            .gap_1()
                            .child(Self::field_label("版本号", cx))
                            .child(Input::new(&self.p_version)),
                    ),
            )
            .child(
                h_flex()
                    .gap_3()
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
                            .gap_1()
                            .child(Self::field_label("搜索标签（逗号分隔）", cx))
                            .child(Input::new(&self.p_tags)),
                    ),
            )
            .child(
                v_flex()
                    .gap_1()
                    .child(Self::field_label("应用简介", cx))
                    .child(Input::new(&self.p_summary)),
            )
            .child(self.path_row(
                "目标分发源仓库根目录（自动发布到 <仓库>/apps/<应用 ID>/）",
                "pk-browse-repo",
                &self.p_repo_dir,
                BrowseSpec::folder("选择分发源仓库根目录"),
                cx,
            ))
            .child(
                h_flex()
                    .p_3()
                    .rounded_lg()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .child(
                        v_flex()
                            .gap(px(2.0))
                            .child(div().text_sm().font_semibold().child("自动更新仓库索引"))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(cx.theme().muted_foreground)
                                    .child("打包完成后立即重新扫描该仓库并生成 catalog.json"),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .items_center()
                            .when(self.p_auto_catalog, |el| {
                                el.child(div().w(px(200.0)).child(Input::new(&self.p_repo_name)))
                            })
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
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("pk-run-portable")
                        .primary()
                        .loading(self.busy)
                        .icon(IconName::Plus)
                        .label(if self.busy {
                            "正在打包..."
                        } else {
                            "一键打包并发布"
                        })
                        .on_click(cx.listener(|this, _, _, cx| this.submit_portable(cx))),
                ),
            )
    }

    fn render_unity_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .gap_4()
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

impl Render for PackagerView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.tab {
            PackTab::Portable => self.render_portable_form(cx).into_any_element(),
            PackTab::Unity => self.render_unity_form(cx).into_any_element(),
            PackTab::Catalog => self.render_catalog_form(cx).into_any_element(),
            PackTab::Launcher => self.render_launcher_form(cx).into_any_element(),
        };

        let tab_btn = |id: &'static str, icon: IconName, label: &'static str, tab: PackTab| {
            let active = self.tab == tab;
            let mut b = Button::new(id)
                .small()
                .icon(icon)
                .label(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = tab;
                    cx.notify();
                }));
            if active {
                b = b.primary();
            } else {
                b = b.outline();
            }
            b
        };

        v_flex()
            .w_full()
            .gap_4()
            .child(
                v_flex()
                    .gap(px(2.0))
                    .child(div().text_xl().font_bold().child("打包与发布工作台"))
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("图形化生成应用 manifest.json、Unity 模块清单、仓库 catalog.json 与 Ed25519 自更新签名。"),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(tab_btn(
                        "pk-tab-portable",
                        IconName::SquareTerminal,
                        "单文件 / 绿色包",
                        PackTab::Portable,
                    ))
                    .child(tab_btn(
                        "pk-tab-unity",
                        IconName::Cpu,
                        "Unity 编辑器包",
                        PackTab::Unity,
                    ))
                    .child(tab_btn(
                        "pk-tab-catalog",
                        IconName::RefreshCw,
                        "重建仓库索引",
                        PackTab::Catalog,
                    ))
                    .child(tab_btn(
                        "pk-tab-launcher",
                        IconName::Settings2,
                        "密钥与自更新签名",
                        PackTab::Launcher,
                    )),
            )
            .child(
                v_flex()
                    .w_full()
                    .p_5()
                    .rounded_xl()
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().secondary)
                    .child(body),
            )
            .when_some(self.output_log.clone(), |el, (ok, msg)| {
                let (icon, border) = if ok {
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
                                .child(
                                    div()
                                        .text_xs()
                                        .font_semibold()
                                        .child(if ok { "执行完成" } else { "操作未成功" }),
                                )
                                .child(div().text_xs().child(msg)),
                        ),
                )
            })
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
