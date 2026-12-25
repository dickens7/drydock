//! Explicit repair of ZIP launch paths from already verified download-cache metadata.
use super::GithubView;
use drydock_core::github::{CachedZipInspection, inspect_cached_github_zip, select_zip_for_inspection};
use gpui_kit::component::button::Button;
use gpui_kit::component::{ActiveTheme, Disableable, Sizable, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Context, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement,
    Styled, Window, div, px,
};

impl GithubView {
    pub(super) fn matching_zip_inspection(&self, cx: &Context<Self>) -> Option<&CachedZipInspection> {
        let recipe = self.input_recipe(cx).ok()?;
        let release = self.active_release(cx)?;
        self.zip_inspection
            .as_ref()
            .filter(|preview| preview.matches(&recipe, release))
    }

    fn inspect_cached_package(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let request = self.input_recipe(cx).and_then(|recipe| {
            let release = self
                .active_release(cx)
                .cloned()
                .ok_or_else(|| "请先载入当前订阅，或读取 Release 并选择一个 ZIP。".to_owned())?;
            select_zip_for_inspection(&recipe, &release).map_err(|error| error.to_string())?;
            Ok((recipe, release))
        });
        let (recipe, release) = match request {
            Ok(request) => request,
            Err(error) => {
                self.notice = Some((false, error));
                cx.notify();
                return;
            }
        };
        let downloads = self.engine.layout().downloads_dir();
        self.busy = true;
        self.trusted = false;
        self.zip_inspection = None;
        self.notice = Some((
            true,
            "正在核对已下载 ZIP 的 SHA-256 并读取文件目录，不会解压、安装或执行程序。".into(),
        ));
        let job = self
            .tokio
            .spawn_blocking(move || inspect_cached_github_zip(&downloads, &recipe, &release));
        cx.spawn_in(window, async move |this, cx| {
            let result = job.await.map_err(|error| error.to_string()).and_then(|result| result.map_err(|error| error.to_string()));
            let _ = this.update_in(cx, |view, _, cx| {
                view.busy = false;
                match result {
                    Ok(preview) => {
                        let unchanged = view.input_recipe(cx).ok().zip(view.active_release(cx))
                            .is_some_and(|(recipe, release)| preview.matches(&recipe, release));
                        if unchanged {
                            view.notice = Some((true, format!("包内找到 {} 个 EXE。请在下方选择主程序，核对配置后保存订阅；列表也可能包含辅助程序。", preview.layout.executables.len())));
                            view.zip_inspection = Some(preview);
                        } else {
                            view.notice = Some((false, "项目或资产已变化，请重新读取 ZIP 文件列表。".into()));
                        }
                    }
                    Err(error) => view.notice = Some((false, error)),
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    pub(super) fn validate_inspected_entrypoint(&self, cx: &Context<Self>) -> Result<(), String> {
        if let Some(preview) = self.matching_zip_inspection(cx) {
            let recipe = self.input_recipe(cx)?;
            if !preview
                .layout
                .contains_entrypoint(&recipe.entrypoint, recipe.strip_components)
            {
                return Err(
                    "当前启动路径不在 ZIP 的实际文件列表中，请选择下方主程序，并核对解压层数。".into(),
                );
            }
        }
        Ok(())
    }

    pub(super) fn render_zip_inspection(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let preview = self.matching_zip_inspection(cx);
        let strip = self
            .input_recipe(cx)
            .ok()
            .map_or(0, |recipe| recipe.strip_components);
        let mut paths = v_flex()
            .id("gh-zip-launch-paths")
            .w_full()
            .min_w_0()
            .max_h(px(180.0))
            .overflow_y_scroll()
            .gap_2();
        if let Some(preview) = preview {
            let candidates = preview.layout.launch_paths(strip);
            for (index, path) in candidates.iter().enumerate() {
                let choice = path.clone();
                paths = paths.child(
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap_2()
                        .items_center()
                        .child(div().flex_1().min_w_0().text_sm().child(path.clone()))
                        .child(
                            Button::new(SharedString::from(format!("gh-zip-exe-{index}")))
                                .outline()
                                .small()
                                .label("用作启动文件")
                                .disabled(self.busy)
                                .on_click(cx.listener(move |view, _, window, cx| {
                                    let current = view.input_recipe(cx).ok();
                                    let valid = current
                                        .as_ref()
                                        .zip(view.matching_zip_inspection(cx))
                                        .is_some_and(|(recipe, preview)| {
                                            preview
                                                .layout
                                                .contains_entrypoint(&choice, recipe.strip_components)
                                        });
                                    if valid {
                                        view.entrypoint.update(cx, |input, cx| {
                                            input.set_value(choice.clone(), window, cx)
                                        });
                                        view.trusted = false;
                                        cx.notify();
                                    }
                                })),
                        ),
                );
            }
            if candidates.is_empty() {
                paths = paths.child(div().text_sm().text_color(cx.theme().warning).child(
                    if preview.layout.executables.is_empty() {
                        "ZIP 中没有 EXE。请确认不是源码包，且确实是 Windows 绿色程序包。"
                    } else {
                        "当前解压层数去掉了全部 EXE 路径，请先把解压层数改回 0。"
                    },
                ));
            }
        }
        v_flex()
            .w_full()
            .min_w_0()
            .gap_2()
            .p_3()
            .rounded_lg()
            .bg(cx.theme().background)
            .child(
                div()
                    .text_sm()
                    .child("启动文件是 ZIP 内的主程序，不一定与下载文件同名。不要直接把 .zip 改成 .exe。"),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .items_center()
                    .child(
                        Button::new("gh-inspect-cached-zip")
                            .outline()
                            .small()
                            .label("读取已下载 ZIP")
                            .disabled(self.busy || self.active_release(cx).is_none())
                            .on_click(
                                cx.listener(|view, _, window, cx| view.inspect_cached_package(window, cx)),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child("仅核对缓存和读取目录，不下载、不执行"),
                    ),
            )
            .when_some(preview, |body, preview| {
                body.child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(format!(
                            "{} · {} 个文件 · 以下路径已去掉 {} 层目录",
                            preview.asset_name, preview.layout.file_count, strip
                        )),
                )
                .child(paths)
            })
    }
}
