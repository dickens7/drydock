//! Unity publication preview; scanning reads directory metadata only.
use super::{BrowseSpec, PackagerView};
use crate::format::format_bytes;
use drydock_core::packager::scan_unity_package;
use drydock_manifest::sanitize_user_path;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::input::Input;
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement, Styled, Window, div,
    px,
};
use std::path::PathBuf;

impl PackagerView {
    pub(super) fn begin_unity_scan(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.u_scanning {
            return;
        }
        let source = sanitize_user_path(&self.u_dir.read(cx).value());
        self.u_scan = None;
        self.u_scan_error = None;
        if source.is_empty() {
            self.u_scan_error = Some("请选择包含编辑器和平台模块的原始包根目录。".into());
            cx.notify();
            return;
        }
        self.u_scanning = true;
        let path = PathBuf::from(&source);
        let task = self.tokio.spawn_blocking(move || scan_unity_package(&path));
        cx.spawn_in(window, async move |this, cx| {
            let result = task
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r.map_err(|e| e.to_string()));
            let _ = this.update_in(cx, |view, window, cx| {
                view.u_scanning = false;
                if sanitize_user_path(&view.u_dir.read(cx).value()) == source {
                    match result {
                        Ok(scan) => {
                            view.u_version
                                .update(cx, |input, cx| input.set_value(scan.version.clone(), window, cx));
                            view.u_scan = Some((source, scan));
                        }
                        Err(error) => view.u_scan_error = Some(error),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn render_unity_form(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let source = sanitize_user_path(&self.u_dir.read(cx).value());
        let version = self.u_version.read(cx).value().trim().to_ascii_lowercase();
        let repo = sanitize_user_path(&self.p_repo_dir.read(cx).value());
        let scan = self
            .u_scan
            .as_ref()
            .filter(|(path, scan)| *path == source && scan.version == version)
            .map(|(_, scan)| scan);
        let ready = scan.is_some_and(|scan| scan.unrecognized_files.is_empty()) && !repo.is_empty();
        let target = if repo.is_empty() || version.is_empty() {
            "扫描后显示发布目录".into()
        } else {
            PathBuf::from(&repo)
                .join("apps")
                .join(format!("unity-{version}"))
                .display()
                .to_string()
        };
        let mut rows = v_flex().w_full().min_w_0().flex_shrink_0().gap_2();
        if let Some(scan) = scan {
            rows = rows.child(div().text_sm().font_semibold().child(format!(
                "编辑器：{} · {}",
                scan.editor_relative_path,
                format_bytes(scan.editor_size)
            )));
            rows = rows.child(h_flex().child(self.send_package_button(
                "sync-editor",
                "发送编辑器安装包…",
                PathBuf::from(&source).join(&scan.editor_relative_path),
                cx,
            )));
            for (index, module) in scan.modules.iter().enumerate() {
                rows = rows.child(
                    v_flex()
                        .p_2()
                        .gap_1()
                        .rounded_lg()
                        .bg(cx.theme().secondary)
                        .child(div().text_sm().child(format!(
                            "{} · {}",
                            module.name,
                            format_bytes(module.size)
                        )))
                        .child(
                            div()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(module.relative_path.clone()),
                        )
                        .child(h_flex().child(self.send_package_button(
                            format!("sync-module-{index}"),
                            "发送此模块…",
                            PathBuf::from(&source).join(&module.relative_path),
                            cx,
                        ))),
                );
            }
            for path in &scan.unrecognized_files {
                rows = rows.child(
                    div()
                        .p_2()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(format!("未识别，阻止发布：{path}")),
                );
            }
        }
        v_flex().w_full().min_w_0().flex_shrink_0().gap_4()
            .child(div().text_lg().font_semibold().child("Unity 离线包 · 扫描、核对、发布"))
            .child(div().text_sm().text_color(cx.theme().muted_foreground)
                .child("先列出实际识别的模块，再发布。扫描只读取文件名、层级和大小，不打开或执行安装包。"))
            .child(self.path_row("原始包根目录 · 不要只选 02-平台模块", "pk-browse-unity", &self.u_dir, BrowseSpec::folder("选择 Unity 原始包根目录"), cx))
            .child(h_flex().gap_3().flex_wrap().items_end()
                .child(v_flex().flex_1().min_w(px(160.0)).gap_1().child(Self::field_label("官方版本号 · 扫描自动识别", cx)).child(Input::new(&self.u_version).disabled(self.busy || self.u_scanning)))
                .child(v_flex().flex_1().min_w(px(160.0)).gap_1().child(Self::field_label("Changeset（可选）", cx)).child(Input::new(&self.u_changeset).disabled(self.busy)))
                .child(Button::new("unity-scan-modules").outline().icon(IconName::Search).label("扫描模块").loading(self.u_scanning).disabled(self.busy || self.u_scanning || source.is_empty())
                    .on_click(cx.listener(|this, _, window, cx| this.begin_unity_scan(window, cx)))))
            .when_some(self.u_scan_error.clone(), |body, error| body.child(div().text_sm().text_color(cx.theme().danger).child(error)))
            .when_some(scan, |body, scan| body
                .child(div().text_sm().font_semibold().child(format!("1 个编辑器 · {} 个可选模块 · {} 个未识别安装包", scan.modules.len(), scan.unrecognized_files.len())))
                .child(v_flex().id("unity-publish-scan-list").max_h(px(280.0)).overflow_y_scroll().child(rows))
                .when(!scan.warnings.is_empty(), |body| body.child(div().text_xs().text_color(cx.theme().muted_foreground).child(scan.warnings.join("\n")))))
            .when(scan.is_none(), |body| body.child(div().text_sm().text_color(cx.theme().muted_foreground).child("尚无有效扫描结果，或目录/版本已变化。请先扫描。")))
            .child(v_flex().p_3().gap_2().rounded_lg().bg(cx.theme().secondary)
                .child(div().text_xs().font_semibold().child("发布目标"))
                .child(div().text_sm().child(target))
                .child(div().text_xs().text_color(cx.theme().muted_foreground).child("仅将识别成功的组件加入安装清单；未知包不会静默跳过。发布后，安装者仍可逐项选择模块。")))
            .child(h_flex().justify_end().child(Button::new("pk-run-unity").primary().loading(self.busy).disabled(self.busy || self.u_scanning || !ready)
                .label("核对无误，导入并发布").on_click(cx.listener(|this, _, _, cx| this.submit_unity(cx)))))
    }
}
