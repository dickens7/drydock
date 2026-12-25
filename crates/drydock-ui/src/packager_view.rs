#[path = "unity_publish_view.rs"]
mod unity_publish_view;
#[path = "unity_repair_view.rs"]
mod unity_repair_view;

#[path = "publishing_forms.rs"]
mod publishing_forms;
#[path = "publishing_workspace.rs"]
mod publishing_workspace;

use std::path::PathBuf;
use std::sync::Arc;

use drydock_core::packager::{
    LauncherPackOptions, PortablePackOptions, RepositoryInventory, UnityPackageScan, build_catalog,
    generate_keypair, pack_launcher, pack_portable, publish_unity_package, scan_unity_package,
};
use drydock_core::{Engine, to_pinyin_forms};
use drydock_manifest::{BUILTIN_REPOSITORY_ID, SourceKind, sanitize_user_path};
use drydock_win::{pick_file_async, pick_folder_async};
use gpui_kit::assets::IconName;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::Disableable;
use gpui_kit::component::Icon;
use gpui_kit::component::Sizable;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{StyledExt, h_flex, v_flex};
use gpui_kit::{
    AppContext, Context, Entity, IntoElement, ParentElement, Render, Styled, Subscription, Window, div, px,
};
use tokio::runtime::Handle as TokioHandle;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PackTab {
    Repository,
    Team,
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
pub struct SharePackage(pub PathBuf);
impl gpui_kit::gpui::EventEmitter<SharePackage> for PackagerView {}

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
    u_scan: Option<(String, UnityPackageScan)>,
    u_scan_error: Option<String>,
    u_scanning: bool,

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
    inventory: Option<RepositoryInventory>,
    inventory_loading: bool,
    inventory_error: Option<String>,
    inventory_generation: u64,
    expanded_repo_app: Option<String>,
    repo_search: Entity<InputState>,
    portable_step: u8,
    repo_settings_open: bool,
    team_form: Option<bool>,
    gh_team_repo: Entity<InputState>,
    gh_team_name: Entity<InputState>,
    gh_team_pattern: Entity<InputState>,
    gh_team_mode: Entity<InputState>,
    gh_team_entrypoint: Entity<InputState>,
    gh_team_description: Entity<InputState>,
    gh_team_category: Entity<InputState>,
    gh_team_policy: Entity<InputState>,
    gh_team_ids: Entity<InputState>,
    gh_team_minimum: Entity<InputState>,
    gh_team_recommended: Entity<InputState>,
    gh_directory_categories: Entity<InputState>,
    gh_directory_teams: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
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

        let mut view = Self {
            engine,
            tokio,
            tab: PackTab::Repository,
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
            u_version: mk("例如 6000.7.0f1（从主安装器文件名读取）", "", window, cx),
            u_changeset: mk("可选 Changeset", "", window, cx),
            u_scan: None,
            u_scan_error: None,
            u_scanning: false,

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
            inventory: None,
            inventory_loading: false,
            inventory_error: None,
            inventory_generation: 0,
            expanded_repo_app: None,
            repo_search: mk("搜索已发布应用 · 名称 / ID / 拼音", "", window, cx),
            portable_step: 0,
            repo_settings_open: prefill_repo_dir.is_empty(),
            team_form: None,
            gh_team_repo: mk("owner/repository，例如 sharkdp/bat", "", window, cx),
            gh_team_name: mk("团队显示名称", "", window, cx),
            gh_team_pattern: mk(
                "资产匹配规则，例如 bat-*-x86_64-pc-windows-msvc.zip",
                "",
                window,
                cx,
            ),
            gh_team_mode: mk(
                "portable-zip / standalone-exe / exe-installer / msi-installer",
                "portable-zip",
                window,
                cx,
            ),
            gh_team_entrypoint: mk(
                "绿色程序启动路径，例如 bat.exe；安装器留空",
                "bat.exe",
                window,
                cx,
            ),
            gh_team_description: mk("团队推荐说明", "", window, cx),
            gh_team_category: mk(
                "分类 ID，例如 developer-tools / art / design / productivity",
                "developer-tools",
                window,
                cx,
            ),
            gh_team_policy: mk("required / recommended / optional", "recommended", window, cx),
            gh_team_ids: mk("团队 ID，逗号分隔，例如 client,art,qa", "", window, cx),
            gh_team_minimum: mk("最低版本，例如 1.2.0", "", window, cx),
            gh_team_recommended: mk("推荐版本，例如 1.4.2", "", window, cx),
            gh_directory_categories: mk(
                "分类定义：developer-tools=开发工具,art=美术工具,design=设计工具,productivity=效率工具",
                "developer-tools=开发工具,art=美术工具,design=设计工具,productivity=效率工具",
                window,
                cx,
            ),
            gh_directory_teams: mk(
                "团队定义：client=客户端,art=美术组,qa=测试组",
                "client=客户端,art=美术组,qa=测试组",
                window,
                cx,
            ),
            _subscriptions: Vec::new(),
        };
        // A single selected repository drives both publication and maintenance.
        view.c_repo_dir = view.p_repo_dir.clone();
        view.c_repo_name = view.p_repo_name.clone();
        view._subscriptions.push(
            cx.subscribe_in(&view.p_repo_dir, window, |this, _, event, _, cx| {
                if !matches!(event, InputEvent::Change) {
                    return;
                }
                this.inventory_generation = this.inventory_generation.wrapping_add(1);
                this.inventory = None;
                this.inventory_loading = false;
                this.inventory_error = None;
                this.expanded_repo_app = None;
                cx.notify();
            }),
        );
        for input in [
            &view.u_dir,
            &view.u_version,
            &view.repo_search,
            &view.p_input,
            &view.p_id,
            &view.p_name,
            &view.p_version,
            &view.p_entrypoint,
            &view.p_repo_name,
            &view.c_sign_key,
            &view.gh_team_repo,
            &view.gh_team_name,
            &view.gh_team_pattern,
            &view.gh_team_mode,
            &view.gh_team_entrypoint,
            &view.gh_team_description,
            &view.gh_team_category,
            &view.gh_team_policy,
            &view.gh_team_ids,
            &view.gh_team_minimum,
            &view.gh_team_recommended,
            &view.gh_directory_categories,
            &view.gh_directory_teams,
        ] {
            view._subscriptions
                .push(cx.observe(input, |_, _, cx| cx.notify()));
        }
        view.refresh_repository(cx);
        view
    }

    fn send_package_button(
        &self,
        id: impl Into<String>,
        label: &'static str,
        path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Button {
        Button::new(gpui_kit::SharedString::from(id.into()))
            .outline()
            .small()
            .icon(IconName::ArrowUp)
            .label(label)
            .tooltip("在文件传输页选择接收设备并确认发送")
            .disabled(self.busy || !path.is_absolute())
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(SharePackage(path.clone()))))
    }
    fn run_bg<F>(&mut self, work: F, cx: &mut Context<Self>)
    where
        F: FnOnce() -> Result<String, String> + Send + 'static,
    {
        if self.busy {
            return;
        }
        self.busy = true;
        self.output_log = Some((true, "正在处理发布文件、生成清单并更新索引…".into()));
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
                if succeeded {
                    view.refresh_repository(cx);
                }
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
                if target == view.u_dir {
                    view.begin_unity_scan(window, cx);
                }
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
        let sign_key = sanitize_user_path(&self.c_sign_key.read(cx).value());
        let sign_key = (!sign_key.is_empty()).then(|| PathBuf::from(sign_key));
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
                if auto_catalog && repo_path.join("catalog.json.sig").exists() && sign_key.is_none() {
                    return Err("仓库已签名，请在索引维护中选择原签名私钥后发布。".into());
                }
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
                    let (cat_path, count) = build_catalog(&repo_path, &rname, sign_key.as_deref())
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
        let repo_dir = sanitize_user_path(&self.p_repo_dir.read(cx).value());
        let repo_name = self.p_repo_name.read(cx).value().trim().to_owned();
        let signing_key = sanitize_user_path(&self.c_sign_key.read(cx).value());
        let signed = self.inventory.as_ref().is_some_and(|inventory| inventory.signed);
        if dir.is_empty() || version.is_empty() || repo_dir.is_empty() {
            self.output_log = Some((false, "请填写 Unity 原始包目录、版本号和目标仓库。".into()));
            cx.notify();
            return;
        }
        if signed && signing_key.is_empty() {
            self.output_log = Some((
                false,
                "当前仓库已签名。请先选择原签名私钥，不能发布无签名 catalog。".into(),
            ));
            cx.notify();
            return;
        }
        let Some((_, expected_scan)) = self.u_scan.as_ref().filter(|(path, scan)| {
            *path == dir && scan.version == version.to_ascii_lowercase() && scan.unrecognized_files.is_empty()
        }) else {
            self.output_log = Some((false, "请先扫描模块并处理未识别文件，再确认发布。".into()));
            cx.notify();
            return;
        };
        let expected_scan = expected_scan.clone();
        let module_names = expected_scan
            .modules
            .iter()
            .map(|module| module.name.as_str())
            .collect::<Vec<_>>()
            .join("、");
        let source = PathBuf::from(dir);
        let repository = PathBuf::from(repo_dir);
        let app_id = format!("unity-{}", version.to_ascii_lowercase());
        let app_dir = repository.join("apps").join(app_id);
        let key = (!signing_key.is_empty()).then(|| PathBuf::from(signing_key));
        let repository_name = if repo_name.is_empty() {
            "Unity 离线分发仓库".to_owned()
        } else {
            repo_name
        };
        self.run_bg(
            move || {
                if repository.join("catalog.json.sig").is_file() && key.is_none() {
                    return Err("检测到仓库签名文件，但没有提供原签名私钥；为避免生成无效索引，已停止发布。".into());
                }
                if scan_unity_package(&source).map_err(|error| error.to_string())? != expected_scan {
                    return Err("目录结构或文件大小在预览后发生变化，请重新扫描。".into());
                }
                let manifest = publish_unity_package(
                    &version,
                    (!changeset.is_empty()).then_some(changeset),
                    &source,
                    &app_dir,
                ).map_err(|error| format!("Unity 导入失败：{error}"))?;
                let (catalog, count) = build_catalog(&repository, &repository_name, key.as_deref())
                    .map_err(|error| format!("Unity 文件已导入，但仓库索引生成失败；请在索引维护中修复：{error}"))?;
                Ok(format!(
                    "Unity 已正式发布并注册到仓库。可选模块：{module_names}。\n应用清单：{}\n仓库索引：{}\n仓库应用数：{}\n原始包未修改；原始目录结构已保留。激活压缩包与脚本仅作为资源归档，没有执行。",
                    manifest.display(), catalog.display(), count
                ))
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
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(Input::new(input).cleanable(true).disabled(self.busy)),
                )
                .child(
                    Button::new(btn_id)
                        .disabled(self.busy)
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

    fn render_catalog_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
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
                        .disabled(self.busy)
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
            .min_w_0()
            .flex_shrink_0()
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
                                .disabled(self.busy)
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
        self.render_workbench(cx)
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
