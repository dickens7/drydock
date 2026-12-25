//! Explicit GitHub Release subscriptions. Inspection never installs an application.
#[path = "github_package_view.rs"]
mod package_view;

use crate::{design, format::format_bytes, quick_launcher::QuickLauncherCallback};
use drydock_core::github::{
    GithubChannel, GithubInstallMode, GithubRecipe, GithubRelease, GithubRepository, GithubSubscription,
    select_asset, suggest_asset_pattern,
};
use drydock_core::{Engine, EngineSnapshot};
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, Disableable, Icon, Sizable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    AppContext, ClipboardItem, Context, Entity, Focusable, InteractiveElement, IntoElement, ParentElement,
    Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, px,
};
use std::sync::Arc;
use tokio::runtime::Handle;
use tokio::sync::mpsc::UnboundedSender;

pub struct GithubView {
    engine: Arc<Engine>,
    tokio: Handle,
    install_tx: UnboundedSender<QuickLauncherCallback>,
    snapshot: EngineSnapshot,
    repository: Entity<InputState>,
    display_name: Entity<InputState>,
    pattern: Entity<InputState>,
    entrypoint: Entity<InputState>,
    strip: Entity<InputState>,
    keep: Entity<InputState>,
    minimum_version: Entity<InputState>,
    recommended_version: Entity<InputState>,
    channel: GithubChannel,
    mode: GithubInstallMode,
    inspected: Option<(GithubRepository, GithubChannel, GithubRelease)>,
    trusted: bool,
    form_open: bool,
    team_view: bool,
    search: Entity<InputState>,
    notes_open: bool,
    all_assets: bool,
    selected_team: Option<String>,
    selected_category: Option<String>,
    busy: bool,
    zip_inspection: Option<drydock_core::github::CachedZipInspection>,
    notice: Option<(bool, String)>,
    _subscriptions: Vec<Subscription>,
}
impl GithubView {
    pub fn new(
        engine: Arc<Engine>,
        tokio: Handle,
        install_tx: UnboundedSender<QuickLauncherCallback>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let snapshot = engine.snapshot();
        let mut mk =
            |placeholder: &'static str| cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        let repository = mk("owner/repository 或 https://github.com/owner/repository");
        let display_name = mk("应用显示名称");
        let pattern = mk("例如 App-*-windows-x64.zip，必须只匹配一个文件");
        let entrypoint = mk("解压后的相对路径，例如 bin/App.exe");
        let strip = mk("0");
        let keep = mk("更新时保留的相对路径，用逗号分隔，如 data,settings.json");
        let minimum_version = mk("最低允许版本，例如 1.2.0；留空不限制");
        let recommended_version = mk("团队推荐版本，例如 1.4.2；仅提示，不强制降级");
        let search = mk("按名称或 GitHub 仓库搜索");
        let mut subscriptions = vec![cx.subscribe_in(&search, window, |_, _, event, _, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })];
        for input in [
            &repository,
            &display_name,
            &pattern,
            &entrypoint,
            &strip,
            &keep,
            &minimum_version,
            &recommended_version,
        ] {
            subscriptions.push(cx.subscribe_in(input, window, |this, _, event, _, cx| {
                if matches!(event, InputEvent::Change) {
                    this.trusted = false;
                    cx.notify();
                }
            }));
        }
        let mut rx = engine.subscribe();
        cx.spawn(async move |this, cx| {
            while rx.changed().await.is_ok() {
                let snapshot = rx.borrow().clone();
                if this
                    .update(cx, |view, cx| {
                        view.snapshot = snapshot;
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
            install_tx,
            snapshot,
            repository,
            display_name,
            pattern,
            entrypoint,
            strip,
            keep,
            minimum_version,
            recommended_version,
            channel: GithubChannel::Stable,
            mode: GithubInstallMode::PortableZip,
            inspected: None,
            trusted: false,
            form_open: false,
            team_view: false,
            search,
            notes_open: false,
            all_assets: false,
            selected_team: None,
            selected_category: None,
            busy: false,
            zip_inspection: None,
            notice: None,
            _subscriptions: subscriptions,
        }
    }
    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        let input = if self.form_open {
            &self.repository
        } else {
            &self.search
        };
        window.focus(&input.read(cx).focus_handle(cx), cx);
    }

    fn begin_subscription(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.inspected = None;
        self.zip_inspection = None;
        self.notice = None;
        self.trusted = false;
        self.notes_open = false;
        self.all_assets = false;
        self.mode = GithubInstallMode::PortableZip;
        self.channel = GithubChannel::Stable;
        for field in [
            &self.repository,
            &self.display_name,
            &self.pattern,
            &self.entrypoint,
            &self.strip,
            &self.keep,
            &self.minimum_version,
            &self.recommended_version,
        ] {
            field.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.form_open = true;
        self.focus_search(window, cx);
        cx.notify();
    }
    fn active_release(&self, cx: &Context<Self>) -> Option<&GithubRelease> {
        let parsed = GithubRepository::parse(&self.repository.read(cx).value()).ok()?;
        self.inspected
            .as_ref()
            .filter(|(repo, channel, _)| *repo == parsed && *channel == self.channel)
            .map(|(_, _, release)| release)
    }
    fn input_recipe(&self, cx: &Context<Self>) -> Result<GithubRecipe, String> {
        let recipe = GithubRecipe {
            repository: GithubRepository::parse(&self.repository.read(cx).value())
                .map_err(|e| e.to_string())?,
            name: self.display_name.read(cx).value().trim().to_owned(),
            channel: self.channel,
            asset_pattern: self.pattern.read(cx).value().trim().to_owned(),
            mode: self.mode,
            entrypoint: self.entrypoint.read(cx).value().trim().replace('\\', "/"),
            strip_components: if self.strip.read(cx).value().trim().is_empty() {
                0
            } else {
                self.strip
                    .read(cx)
                    .value()
                    .trim()
                    .parse()
                    .map_err(|_| "解压层数需要是 0–8 的整数".to_owned())?
            },
            keep_paths: self
                .keep
                .read(cx)
                .value()
                .split([',', '，', '\n'])
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(|p| p.replace('\\', "/"))
                .collect(),
            minimum_version: {
                let value = self.minimum_version.read(cx).value().trim().to_owned();
                (!value.is_empty()).then_some(value)
            },
            recommended_version: {
                let value = self.recommended_version.read(cx).value().trim().to_owned();
                (!value.is_empty()).then_some(value)
            },
        };
        Ok(recipe)
    }
    fn recipe(&self, cx: &Context<Self>) -> Result<GithubRecipe, String> {
        let recipe = self.input_recipe(cx)?;
        recipe.validate().map_err(|error| error.to_string())?;
        self.validate_inspected_entrypoint(cx)?;
        Ok(recipe)
    }
    fn inspect(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let repo = match GithubRepository::parse(&self.repository.read(cx).value()) {
            Ok(repo) => repo,
            Err(error) => {
                self.notice = Some((false, error.to_string()));
                cx.notify();
                return;
            }
        };
        self.busy = true;
        self.trusted = false;
        self.inspected = None;
        self.notice = None;
        let engine = Arc::clone(&self.engine);
        let query = repo.slug();
        let channel = self.channel;
        let recommended = self.recommended_version.read(cx).value().trim().to_owned();
        let job = self.tokio.spawn(async move {
            if recommended.is_empty() {
                engine.inspect_github(&query, channel).await
            } else {
                engine.inspect_github_tag(&query, &recommended, channel).await
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = job
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = this.update_in(cx, |view, window, cx| {
                view.busy = false;
                if GithubRepository::parse(&view.repository.read(cx).value())
                    .ok()
                    .as_ref()
                    != Some(&repo)
                    || view.channel != channel
                {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(release) => {
                        if view.display_name.read(cx).value().trim().is_empty() {
                            view.display_name
                                .update(cx, |input, cx| input.set_value(repo.repo.clone(), window, cx));
                        }
                        view.notice = Some((
                            true,
                            format!(
                                "已读取 {} Release：{} 个发布资产。请选择适合本机的安装包。",
                                release.tag_name,
                                release.assets.len()
                            ),
                        ));
                        view.inspected = Some((repo, channel, release));
                    }
                    Err(error) => view.notice = Some((false, error)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
    fn choose_asset(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(release) = self.active_release(cx).cloned() else {
            return;
        };
        let Some(asset) = release.assets.get(index) else {
            return;
        };
        let pattern = suggest_asset_pattern(&asset.name, &release.tag_name);
        self.pattern
            .update(cx, |input, cx| input.set_value(pattern, window, cx));
        self.mode = if asset.name.to_ascii_lowercase().ends_with(".zip") {
            GithubInstallMode::PortableZip
        } else if asset.name.to_ascii_lowercase().ends_with(".msi") {
            GithubInstallMode::MsiInstaller
        } else {
            GithubInstallMode::ExeInstaller
        };
        self.trusted = false;
        cx.notify();
    }
    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.trusted {
            return;
        }
        let result = self.recipe(cx).and_then(|recipe| {
            let release = self
                .active_release(cx)
                .cloned()
                .ok_or_else(|| "项目或通道已变化，请重新读取 Release".to_owned())?;
            select_asset(&recipe, &release).map_err(|e| e.to_string())?;
            Ok((recipe, release))
        });
        let (recipe, release) = match result {
            Ok(pair) => pair,
            Err(error) => {
                self.notice = Some((false, error));
                cx.notify();
                return;
            }
        };
        let engine = Arc::clone(&self.engine);
        let job = self
            .tokio
            .spawn(async move { engine.subscribe_github(recipe, release).await.map(|_| ()) });
        self.finish_job(
            job,
            "订阅已保存。应用已加入「发现应用」；点击安装仍会先确认，不会自动执行安装包。".into(),
            cx,
        );
    }
    fn finish_job(
        &mut self,
        job: tokio::task::JoinHandle<Result<(), drydock_core::CoreError>>,
        success: String,
        cx: &mut Context<Self>,
    ) {
        let saving = self.form_open;
        self.busy = true;
        self.notice = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = job
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                view.snapshot = view.engine.snapshot();
                if saving && result.is_ok() {
                    view.form_open = false;
                    view.team_view = false;
                    view.trusted = false;
                }
                view.notice = Some(match result {
                    Ok(()) => (true, success),
                    Err(error) => (false, error),
                });
                cx.notify();
            });
        })
        .detach();
    }
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let engine = Arc::clone(&self.engine);
        let job = self.tokio.spawn(async move { engine.refresh_github(true).await });
        self.finish_job(
            job,
            "检查结束。各项目结果见下方；暂停项和距上次检查不足 60 秒的项目不会重复请求。".into(),
            cx,
        );
    }
    fn use_recommendation(
        &mut self,
        item: drydock_manifest::GithubRecommendation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy {
            return;
        }
        self.form_open = true;
        self.trusted = false;
        self.zip_inspection = None;
        self.channel = if item.channel == "preview" {
            GithubChannel::Preview
        } else {
            GithubChannel::Stable
        };
        self.mode = match item.install_mode.as_str() {
            "standalone-exe" => GithubInstallMode::StandaloneExe,
            "exe-installer" => GithubInstallMode::ExeInstaller,
            "msi-installer" => GithubInstallMode::MsiInstaller,
            _ => GithubInstallMode::PortableZip,
        };
        for (entity, text) in [
            (&self.repository, item.repository.clone()),
            (&self.display_name, item.name.clone()),
            (&self.pattern, item.asset_pattern.clone()),
            (&self.entrypoint, item.entrypoint.clone()),
            (&self.strip, item.strip_components.to_string()),
            (&self.keep, item.keep_paths.join(", ")),
            (
                &self.minimum_version,
                item.minimum_version.clone().unwrap_or_default(),
            ),
            (
                &self.recommended_version,
                item.recommended_version.clone().unwrap_or_default(),
            ),
        ] {
            entity.update(cx, |input, cx| input.set_value(text, window, cx));
        }
        self.inspected = None;
        self.notice = Some((
            true,
            "已载入团队推荐规则。接下来读取实时 Release、核对资产并由你确认信任后，才会加入个人订阅。".into(),
        ));
        self.inspect(window, cx);
        cx.notify();
    }

    fn edit_subscription(&mut self, item: GithubSubscription, window: &mut Window, cx: &mut Context<Self>) {
        let recipe = &item.recipe;
        self.form_open = true;
        self.trusted = false;
        self.channel = recipe.channel;
        self.mode = recipe.mode;
        for (entity, text) in [
            (&self.repository, recipe.repository.slug()),
            (&self.display_name, recipe.name.clone()),
            (&self.pattern, recipe.asset_pattern.clone()),
            (&self.entrypoint, recipe.entrypoint.clone()),
            (&self.strip, recipe.strip_components.to_string()),
            (&self.keep, recipe.keep_paths.join(", ")),
            (
                &self.minimum_version,
                recipe.minimum_version.clone().unwrap_or_default(),
            ),
            (
                &self.recommended_version,
                recipe.recommended_version.clone().unwrap_or_default(),
            ),
        ] {
            entity.update(cx, |input, cx| input.set_value(text, window, cx));
        }
        self.zip_inspection = None;
        self.inspected = Some((recipe.repository.clone(), recipe.channel, item.release));
        self.notice = Some((
            true,
            "已载入当前订阅的 Release 与规则，无需先读取新版本。安装路径错误可点击「读取已下载 ZIP」选择实际主程序，核对后保存订阅。".into(),
        ));
        cx.notify();
    }
    fn confirm_remove(&mut self, item: GithubSubscription, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        let id = item.id();
        window.open_dialog(cx, move |dialog, _, _| {
            let weak = weak.clone();
            let id = id.clone();
            dialog.title("取消 GitHub 订阅").overlay_closable(false).on_ok(|_, _, _| false)
                .child(div().text_sm().child(format!("不再检查 {} 的新版本。已安装应用、个人配置及下载缓存不会被删除；卸载请到「我的应用」操作。", item.recipe.repository.slug())))
                .child(h_flex().gap_2().justify_end()
                    .child(Button::new("gh-remove-cancel").outline().label("保留订阅").on_click(|_, window, cx| window.close_dialog(cx)))
                    .child(Button::new("gh-remove-confirm").primary().label("取消订阅，不卸载应用").on_click(move |_, window, cx| {
                        let accepted = weak.update(cx, |view, cx| {
                            if view.busy { return false; }
                            let engine = Arc::clone(&view.engine);
                            let id = id.clone();
                            let job = view.tokio.spawn(async move { engine.remove_github(&id).await });
                            view.finish_job(job, "已取消订阅，已安装应用和配置保持不变。".into(), cx);
                            true
                        }).unwrap_or(true);
                        if accepted { window.close_dialog(cx); }
                    })))
        });
    }

    fn field(
        &self,
        label: &'static str,
        entity: &Entity<InputState>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        v_flex()
            .flex_1()
            .min_w(px(200.0))
            .gap_1()
            .child(design::section_label(label, cx))
            .child(Input::new(entity).disabled(self.busy))
    }
    fn render_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let release = self.active_release(cx);
        let validation = self.recipe(cx).and_then(|recipe| {
            let release = release.ok_or_else(|| "先读取 Release，再选择一个安装包".to_owned())?;
            select_asset(&recipe, release)
                .map(|asset| asset.name.clone())
                .map_err(|e| e.to_string())
        });
        let ready = validation.is_ok() && self.trusted;
        let mut assets = v_flex()
            .id("github-assets")
            .max_h(px(224.0))
            .overflow_y_scroll()
            .gap_1();
        if let Some(release) = release {
            for (index, asset) in release.assets.iter().enumerate() {
                let (os, arch) = drydock_core::github::asset_target(&asset.name);
                let target_ok = os.is_none_or(|os| os == "Windows")
                    && !(cfg!(target_arch = "x86_64") && matches!(arch, Some("ARM64" | "ARMv7")));
                let eligible = asset.supported() && asset.sha256().is_some() && target_ok;
                if !self.all_assets && !eligible {
                    continue;
                }
                assets = assets.child(
                    h_flex()
                        .gap_2()
                        .p_2()
                        .items_center()
                        .bg(cx.theme().background)
                        .rounded_lg()
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w_0()
                                .gap_1()
                                .child(div().text_sm().child(asset.name.clone()))
                                .child(design::section_label(
                                    format!(
                                        "{} · {}",
                                        format_bytes(asset.size),
                                        if !target_ok {
                                            "平台或架构不适用于当前安装环境"
                                        } else if !asset.supported() {
                                            "暂不支持此格式"
                                        } else if asset.sha256().is_none() {
                                            "无 SHA-256，不能接入"
                                        } else {
                                            "GitHub SHA-256 可用"
                                        }
                                    ),
                                    cx,
                                )),
                        )
                        .child(
                            Button::new(SharedString::from(format!("gh-asset-{index}")))
                                .outline()
                                .small()
                                .label("选择")
                                .disabled(self.busy || !eligible)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.choose_asset(index, window, cx)
                                })),
                        ),
                );
            }
        }
        let mut modes = h_flex().gap_1().flex_wrap();
        for (id, mode) in [
            ("gh-mode-zip", GithubInstallMode::PortableZip),
            ("gh-mode-raw", GithubInstallMode::StandaloneExe),
            ("gh-mode-exe", GithubInstallMode::ExeInstaller),
            ("gh-mode-msi", GithubInstallMode::MsiInstaller),
        ] {
            modes = modes.child(
                Button::new(id)
                    .small()
                    .label(mode.label())
                    .disabled(self.busy)
                    .when(self.mode == mode, |b| b.primary())
                    .when(self.mode != mode, |b| b.ghost())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.mode = mode;
                        this.trusted = false;
                        cx.notify();
                    })),
            );
        }
        v_flex().w_full().p_5().gap_4().rounded_xl().border_1().border_color(cx.theme().border).bg(cx.theme().secondary)
            .child(div().text_lg().font_semibold().child("订阅设置"))
            .child(h_flex().gap_3().items_end().flex_wrap()
                .child(self.field("1    GitHub 仓库",&self.repository,cx))
                .child(Button::new("gh-inspect").primary().icon(IconName::Search).label("读取 Release").loading(self.busy).disabled(self.busy)
                    .on_click(cx.listener(|this,_,window,cx|this.inspect(window,cx)))))
            .child(h_flex().gap_2().flex_wrap().items_center()
                .child(Button::new("gh-stable").small().label("稳定版").disabled(self.busy).when(self.channel==GithubChannel::Stable,|b|b.primary()).when(self.channel!=GithubChannel::Stable,|b|b.ghost())
                    .on_click(cx.listener(|this,_,_,cx|{this.channel=GithubChannel::Stable;this.trusted=false;cx.notify();})))
                .child(Button::new("gh-preview").small().label("包含预发布").disabled(self.busy).when(self.channel==GithubChannel::Preview,|b|b.primary()).when(self.channel!=GithubChannel::Preview,|b|b.ghost())
                    .on_click(cx.listener(|this,_,_,cx|{this.channel=GithubChannel::Preview;this.trusted=false;cx.notify();})))
                .child(design::section_label("仅支持公开仓库，读取信息不会安装应用。",cx)))
            .when_some(release,|form,release|form
                .child(h_flex().gap_2().items_center().child(div().text_sm().font_semibold().child(format!("2 · {} · {} 个资产",release.tag_name,release.assets.len())))
                    .child(Button::new("gh-notes").ghost().small().label("发行说明").on_click(cx.listener(|this,_,_,cx|{this.notes_open = !this.notes_open;cx.notify();}))))
                .when(self.notes_open,|form|form.child(div().id("gh-release-notes").max_h(px(160.0)).overflow_y_scroll().text_sm().child(release.body.clone().unwrap_or_else(||"此 Release 未提供说明。".into()))))
                .child(Checkbox::new("gh-all-assets").label("显示全部发布文件（含不支持或缺少摘要的文件）").checked(self.all_assets)
                    .on_change(cx.listener(|this, value, _, cx| { this.all_assets = *value; cx.notify(); })))
                .child(assets)
                .child(design::section_label("默认只列出可接入的 Windows / 未标记平台的 ZIP、EXE、MSI；仍需核对文件名中的架构。", cx))
                .child(h_flex().gap_3().flex_wrap().child(self.field("显示名称",&self.display_name,cx)).child(self.field("资产文件名规则 · * 匹配版本号",&self.pattern,cx)))
                .child(design::section_label("3    选择安装方式并核对保留路径",cx)).child(modes)
                .when(self.mode.portable(),|form|form
                    .child(h_flex().gap_3().flex_wrap().child(self.field("安装后的相对启动路径",&self.entrypoint,cx)).child(self.field("ZIP 解压时去掉的顶层目录数",&self.strip,cx)))
                    .child(self.field("更新时保留的配置 / 数据路径（可选）",&self.keep,cx)))
                .when(self.mode == GithubInstallMode::PortableZip, |form| form.child(self.render_zip_inspection(cx)))
                .child(h_flex().gap_3().flex_wrap()
                    .child(self.field("最低允许版本 · 低于此版本禁止安装 / 更新",&self.minimum_version,cx))
                    .child(self.field("团队推荐版本 · 仅提示，不自动降级",&self.recommended_version,cx)))
                .when(!self.mode.portable(),|form|form.child(div().text_sm().text_color(cx.theme().muted_foreground).child("将调用系统安装器并可能请求管理员权限。不猜测静默参数；安装位置由安装器决定，卸载由 Windows 管理。")))
                .child(div().text_sm().text_color(if validation.is_ok(){cx.theme().success}else{cx.theme().warning}).child(match &validation {Ok(name)=>format!("匹配确认：{name}"),Err(error)=>error.clone()}))
                .child(Checkbox::new("gh-trust").checked(self.trusted).disabled(self.busy).label("我已核对项目所有者、系统架构与安装方式，信任此项目的发行资产。")
                    .on_change(cx.listener(|this,value,_,cx|{this.trusted = *value;cx.notify();})))
                .child(h_flex().justify_end().child(Button::new("gh-subscribe").primary().label("保存订阅，加入应用库").disabled(self.busy || !ready)
                    .on_click(cx.listener(|this,_,_,cx|this.submit(cx))))))
    }
    fn render_subscription(&self, item: &GithubSubscription, cx: &mut Context<Self>) -> impl IntoElement {
        let id = item.id();
        let installed = self.snapshot.state.installed.get(&id);
        let update = installed.is_some_and(|app| item.has_update(&app.version));
        let active = self
            .snapshot
            .tasks
            .iter()
            .any(|task| task.app_id == id && !task.phase.is_terminal());
        let copy = item.recipe.repository.html_url();
        let edit = item.clone();
        let remove = item.clone();
        let pause_id = id.clone();
        let paused = item.paused;
        let install_id = id.clone();
        let tx = self.install_tx.clone();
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
                    .gap_3()
                    .items_center()
                    .flex_wrap()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(200.0))
                            .gap_1()
                            .child(div().text_base().font_semibold().child(item.recipe.name.clone()))
                            .child(design::section_label(
                                format!(
                                    "{} · {} · {}",
                                    item.recipe.repository.slug(),
                                    item.recipe.channel.label(),
                                    item.recipe.mode.label()
                                ),
                                cx,
                            )),
                    )
                    .child(design::badge(
                        if item.error.is_some() {
                            "需要处理"
                        } else if paused {
                            "已暂停检查"
                        } else if update {
                            "有更新"
                        } else if installed.is_some() {
                            "已安装"
                        } else {
                            "已订阅"
                        },
                        if item.error.is_some() {
                            cx.theme().warning
                        } else {
                            cx.theme().primary
                        },
                        cx,
                    )),
            )
            .child(div().text_sm().child(format!(
                "已安装 {}   →   已知 Release {}",
                installed.map_or("—", |entry| entry.version.as_str()),
                item.release.tag_name
            )))
            .child(design::section_label(
                format!(
                    "资产规则 {} · 最低 {} · 推荐 {} · 上次检查 {} UTC",
                    item.recipe.asset_pattern,
                    item.recipe.minimum_version.as_deref().unwrap_or("不限"),
                    item.recipe.recommended_version.as_deref().unwrap_or("跟随稳定版"),
                    item.checked_at.format("%m-%d %H:%M")
                ),
                cx,
            ))
            .when_some(item.error.clone(), |row, error| {
                row.child(div().text_sm().text_color(cx.theme().danger).child(error))
            })
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        Button::new(SharedString::from(format!("gh-install-{id}")))
                            .primary()
                            .small()
                            .label(if installed.is_none() {
                                "安装…"
                            } else if update {
                                "检查并更新…"
                            } else {
                                "安装配置…"
                            })
                            .disabled(self.busy || active || item.error.is_some())
                            .on_click(move |_, _, _| {
                                let _ = tx.send(QuickLauncherCallback::OpenInstallInMain(install_id.clone()));
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("gh-edit-{id}")))
                            .outline()
                            .small()
                            .label("编辑规则 / 核对资产")
                            .disabled(self.busy || active)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.edit_subscription(edit.clone(), window, cx)
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("gh-pause-{id}")))
                            .ghost()
                            .small()
                            .label(if paused { "恢复检查" } else { "暂停检查" })
                            .disabled(self.busy)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let engine = Arc::clone(&this.engine);
                                let id = pause_id.clone();
                                let job = this
                                    .tokio
                                    .spawn(async move { engine.pause_github(&id, !paused).await });
                                this.finish_job(job, "已更新订阅检查状态。".into(), cx);
                            })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("gh-url-{id}")))
                            .ghost()
                            .small()
                            .label("复制项目地址")
                            .on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("gh-remove-{id}")))
                            .ghost()
                            .small()
                            .label("取消订阅…")
                            .disabled(self.busy || active)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.confirm_remove(remove.clone(), window, cx)
                            })),
                    ),
            )
    }
}
impl Render for GithubView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.search.read(cx).value().to_string();
        let matches =
            |name: &str, repo: &str| drydock_core::matches_pinyin_query(query.trim(), name, &[repo]);
        let mut list = v_flex().gap_3();
        let subscriptions = &self.snapshot.github.subscriptions;
        let mut matching = 0;
        for item in subscriptions {
            if matches(&item.recipe.name, &item.recipe.repository.slug()) {
                matching += 1;
                list = list.child(self.render_subscription(item, cx));
            }
        }
        let catalog = self.snapshot.catalog.as_ref();
        let all_recommendations = catalog
            .map(|catalog| catalog.github_apps.clone())
            .unwrap_or_default();
        let teams = catalog
            .map(|catalog| catalog.github_teams.clone())
            .unwrap_or_default();
        let categories = catalog
            .map(|catalog| catalog.github_categories.clone())
            .unwrap_or_default();
        let recommendations: Vec<_> = all_recommendations
            .iter()
            .filter(|item| matches(&item.name, &item.repository))
            .filter(|item| {
                self.selected_team
                    .as_ref()
                    .is_none_or(|team| item.team_ids.contains(team))
            })
            .filter(|item| {
                self.selected_category
                    .as_ref()
                    .is_none_or(|category| &item.category == category)
            })
            .cloned()
            .collect();
        let mut category_filters = h_flex().gap_2().flex_wrap();
        category_filters = category_filters.child(
            Button::new("gh-category-all")
                .small()
                .label("全部分类")
                .when(self.selected_category.is_none(), |button| button.primary())
                .when(self.selected_category.is_some(), |button| button.ghost())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.selected_category = None;
                    cx.notify();
                })),
        );
        for category in &categories {
            let id = category.id.clone();
            category_filters = category_filters.child(
                Button::new(SharedString::from(format!("gh-category-filter-{}", category.id)))
                    .small()
                    .label(category.name.clone())
                    .when(
                        self.selected_category.as_deref() == Some(&category.id),
                        |button| button.primary(),
                    )
                    .when(
                        self.selected_category.as_deref() != Some(&category.id),
                        |button| button.ghost(),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_category = Some(id.clone());
                        cx.notify();
                    })),
            );
        }
        let mut team_filters = h_flex().gap_2().flex_wrap();
        team_filters = team_filters.child(
            Button::new("gh-team-all")
                .small()
                .label("全部团队")
                .when(self.selected_team.is_none(), |button| button.primary())
                .when(self.selected_team.is_some(), |button| button.ghost())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.selected_team = None;
                    cx.notify();
                })),
        );
        for team in &teams {
            let id = team.id.clone();
            team_filters = team_filters.child(
                Button::new(SharedString::from(format!("gh-team-filter-{}", team.id)))
                    .small()
                    .label(team.name.clone())
                    .when(self.selected_team.as_deref() == Some(&team.id), |button| {
                        button.primary()
                    })
                    .when(self.selected_team.as_deref() != Some(&team.id), |button| {
                        button.ghost()
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_team = Some(id.clone());
                        cx.notify();
                    })),
            );
        }
        let mut team_list = v_flex().gap_2();
        for item in &recommendations {
            let selected = self
                .snapshot
                .github
                .find(
                    &drydock_core::github::GithubRepository::parse(&item.repository)
                        .map(|repo| repo.id())
                        .unwrap_or_default(),
                )
                .is_some();
            let action = item.clone();
            team_list =
                team_list.child(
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
                                .child(
                                    h_flex()
                                        .gap_2()
                                        .items_center()
                                        .flex_wrap()
                                        .child(design::section_label(
                                            categories
                                                .iter()
                                                .find(|category| category.id == item.category)
                                                .map(|category| category.name.clone())
                                                .unwrap_or_else(|| item.category.clone()),
                                            cx,
                                        ))
                                        .child(design::section_label(
                                            match item.policy.as_str() {
                                                "required" => "团队必备",
                                                "optional" => "可选",
                                                _ => "推荐",
                                            },
                                            cx,
                                        )),
                                )
                                .child(div().text_xs().text_color(cx.theme().muted_foreground).child(
                                    format!(
                                        "{} · {} · 最低 {} · 推荐 {}",
                                        item.repository,
                                        item.description,
                                        item.minimum_version.as_deref().unwrap_or("不限"),
                                        item.recommended_version.as_deref().unwrap_or("跟随稳定版")
                                    ),
                                )),
                        )
                        .child(
                            Button::new(SharedString::from(format!("team-gh-{}", item.id)))
                                .outline()
                                .small()
                                .label(if selected {
                                    "已加入个人订阅"
                                } else {
                                    "使用团队配置"
                                })
                                .disabled(self.busy || selected)
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.use_recommendation(action.clone(), window, cx)
                                })),
                        ),
                );
        }
        let heading = h_flex()
            .gap_3()
            .items_center()
            .justify_between()
            .flex_wrap()
            .child(design::heading(
                "GitHub 订阅",
                if self.form_open {
                    "读取发行信息，核对安装文件和规则后保存。"
                } else {
                    "按项目检查新版本，安装和更新由你确认。"
                },
                cx,
            ))
            .when(self.form_open, |h| {
                h.child(
                    Button::new("gh-back")
                        .outline()
                        .icon(IconName::ArrowLeft)
                        .label("返回列表")
                        .disabled(self.busy)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.form_open = false;
                            this.trusted = false;
                            this.notice = None;
                            cx.notify();
                        })),
                )
            })
            .when(!self.form_open, |h| {
                h.child(
                    h_flex()
                        .gap_2()
                        .when(!subscriptions.is_empty(), |r| {
                            r.child(
                                Button::new("gh-check-all")
                                    .outline()
                                    .icon(IconName::RefreshCw)
                                    .label("检查更新")
                                    .disabled(self.busy)
                                    .loading(self.busy)
                                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                            )
                        })
                        .child(
                            Button::new("gh-add")
                                .primary()
                                .icon(IconName::Plus)
                                .label("添加订阅")
                                .disabled(self.busy)
                                .on_click(cx.listener(|this, _, w, cx| this.begin_subscription(w, cx))),
                        ),
                )
            });
        let view = v_flex()
            .w_full()
            .min_w_0()
            .flex_shrink_0()
            .gap_4()
            .child(heading)
            .when_some(self.notice.clone(), |b, (ok, message)| {
                let tone = if ok {
                    cx.theme().primary
                } else {
                    cx.theme().warning
                };
                b.child(
                    h_flex()
                        .gap_2()
                        .p_3()
                        .rounded_lg()
                        .bg(design::wash(tone, 0.1))
                        .items_center()
                        .child(
                            Icon::new(if ok {
                                IconName::Info
                            } else {
                                IconName::TriangleAlert
                            })
                            .small()
                            .text_color(tone),
                        )
                        .child(div().flex_1().min_w_0().text_sm().child(message))
                        .child(
                            Button::new("gh-notice-close")
                                .ghost()
                                .small()
                                .icon(IconName::Close)
                                .tooltip("关闭提示")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.notice = None;
                                    cx.notify();
                                })),
                        ),
                )
            });
        if self.form_open {
            return view.child(self.render_form(cx));
        }
        let nav = design::segment(cx)
            .child(
                design::segment_button(
                    "subscriptions",
                    format!("我的订阅  {}", subscriptions.len()),
                    !self.team_view,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.team_view = false;
                    cx.notify();
                })),
            )
            .child(
                design::segment_button(
                    "recommendations",
                    format!("团队推荐  {}", all_recommendations.len()),
                    self.team_view,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.team_view = true;
                    cx.notify();
                })),
            );
        let view = view.child(
            h_flex()
                .items_center()
                .gap_2()
                .flex_wrap()
                .justify_between()
                .child(nav)
                .child(
                    div().w(px(270.0)).child(
                        Input::new(&self.search)
                            .prefix(Icon::new(IconName::Search).small())
                            .cleanable(true),
                    ),
                ),
        );
        if self.team_view {
            let filtering =
                !query.is_empty() || self.selected_category.is_some() || self.selected_team.is_some();
            return view
                .when(!categories.is_empty(), |b| b.child(category_filters))
                .when(!teams.is_empty(), |b| b.child(team_filters))
                .when(recommendations.is_empty(), |b| {
                    b.child(
                        design::surface(cx)
                            .child(design::empty(
                                IconName::Github,
                                if filtering {
                                    "没有匹配的推荐"
                                } else {
                                    "暂无团队推荐"
                                },
                                if filtering {
                                    "调整分类和团队，或清除搜索条件。"
                                } else {
                                    "同步仓库获取团队推荐，也可以直接添加公开仓库。"
                                },
                                cx,
                            ))
                            .when(filtering, |s| {
                                s.child(
                                    h_flex().justify_center().child(
                                        Button::new("reset-recommendations")
                                            .outline()
                                            .label("清除搜索和筛选")
                                            .on_click(cx.listener(|this, _, w, cx| {
                                                this.selected_category = None;
                                                this.selected_team = None;
                                                this.search.update(cx, |s, cx| s.set_value("", w, cx));
                                                cx.notify();
                                            })),
                                    ),
                                )
                            }),
                    )
                })
                .child(team_list);
        }
        view.child(list).when(matching == 0, |b| {
            b.child(
                design::surface(cx)
                    .child(design::empty(
                        IconName::Github,
                        if subscriptions.is_empty() {
                            "订阅第一个 GitHub 项目"
                        } else {
                            "没有匹配的订阅"
                        },
                        if subscriptions.is_empty() {
                            "使用 owner/repository 或仓库链接，选择 Windows 安装包并核对来源。"
                        } else {
                            "试试应用名称或仓库地址。"
                        },
                        cx,
                    ))
                    .child(
                        h_flex()
                            .justify_center()
                            .pb_4()
                            .gap_2()
                            .when(!query.is_empty(), |r| {
                                r.child(Button::new("clear-gh").outline().label("清除搜索").on_click(
                                    cx.listener(|this, _, w, cx| {
                                        this.search.update(cx, |s, cx| s.set_value("", w, cx))
                                    }),
                                ))
                            })
                            .when(!all_recommendations.is_empty(), |r| {
                                r.child(Button::new("browse-gh").outline().label("查看团队推荐").on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.team_view = true;
                                        cx.notify();
                                    }),
                                ))
                            }),
                    ),
            )
        })
    }
}
