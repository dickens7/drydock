//! Explicit metadata-only repair for Unity packages published by the old scanner.
use super::PackagerView;
use drydock_core::packager::{RepairUnityRequest, RepositoryApp, repair_unity_publication};
use drydock_manifest::sanitize_user_path;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::{ActiveTheme, Disableable, StyledExt, WindowExt, h_flex, v_flex};
use gpui_kit::{
    AppContext, Context, IntoElement, ParentElement, Render, Styled, WeakEntity, Window, div, px,
};
use std::path::PathBuf;

impl PackagerView {
    pub(super) fn open_unity_repair_dialog(
        &mut self,
        app: RepositoryApp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.inventory_loading {
            return;
        }
        let Some(inventory) = &self.inventory else {
            return;
        };
        let key = sanitize_user_path(&self.c_sign_key.read(cx).value());
        if inventory.signed && key.is_empty() {
            self.output_log = Some((false, "请先填写原签名私钥，再修复已签名仓库。".into()));
            cx.notify();
            return;
        }
        let request = RepairUnityRequest {
            repository: inventory.root.clone(),
            folder: app.folder,
            expected_manifest_sha256: app.manifest_sha256,
            signing_key: (!key.is_empty()).then(|| PathBuf::from(key)),
        };
        let owner = cx.entity().downgrade();
        let view = cx.new(|_| UnityRepairDialog {
            owner,
            request,
            name: app.name,
            acknowledged: false,
        });
        window.open_dialog(cx, move |dialog, window, _| {
            dialog
                .title("重新识别 Unity 模块")
                .width(px(
                    (f32::from(window.viewport_size().width) - 64.0).clamp(360.0, 640.0)
                ))
                .overlay_closable(false)
                .on_ok(|_, _, _| false)
                .child(view.clone())
        });
    }
}

struct UnityRepairDialog {
    owner: WeakEntity<PackagerView>,
    request: RepairUnityRequest,
    name: String,
    acknowledged: bool,
}
impl Render for UnityRepairDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().w_full().gap_4()
            .child(div().text_lg().font_semibold().child(self.name.clone()))
            .child(div().text_sm().child("重新扫描仓库中已经复制的组件文件，为旧清单补上漏掉的模块。现有模块的安装规则和默认选择保持不变。"))
            .child(v_flex().p_3().gap_2().rounded_lg().bg(cx.theme().secondary)
                .child(div().text_xs().child("目标仓库"))
                .child(div().text_sm().child(self.request.repository.display().to_string()))
                .child(div().text_xs().child(format!("应用目录：apps/{}", self.request.folder))))
            .child(div().text_sm().child("此操作会读取已发布安装包以核对哈希，备份旧元数据，再更新 manifest 和 catalog；不重新复制、不删除、不执行安装包，也不修改本机 Unity。"))
            .child(div().text_xs().text_color(cx.theme().muted_foreground).child("未知包、重复模块、版本不一致或安装包校验变化会中止修复。此功能只补清单，不会凭空补回仓库里缺失的文件。"))
            .child(Checkbox::new("unity-repair-ack").label("确认备份并更新发布元数据，保留原安装包")
                .checked(self.acknowledged).on_change(cx.listener(|this, value, _, cx| { this.acknowledged = *value; cx.notify(); })))
            .child(h_flex().justify_end().gap_2()
                .child(Button::new("unity-repair-cancel").outline().label("取消").on_click(|_, window, cx| window.close_dialog(cx)))
                .child(Button::new("unity-repair-confirm").primary().label("核对并补全模块").disabled(!self.acknowledged)
                    .on_click(cx.listener(|this, _, window, cx| {
                        if !this.acknowledged { return; }
                        let request = this.request.clone();
                        let accepted = this.owner.update(cx, |owner, cx| {
                            if owner.busy { return false; }
                            let current = owner.inventory.as_ref().is_some_and(|inventory| inventory.root == request.repository
                                && inventory.apps.iter().any(|app| app.folder == request.folder && app.manifest_sha256 == request.expected_manifest_sha256));
                            if !current {
                                owner.output_log = Some((false, "仓库选择或清单已变化，请重新读取后确认。".into()));
                                cx.notify();
                                return true;
                            }
                            owner.run_bg(move || {
                                let result = repair_unity_publication(&request).map_err(|error| error.to_string())?;
                                match result.backup_dir {
                                    Some(backup) => Ok(format!("已补全 {} 个模块：{}。当前共 {} 个可选模块；索引已更新，安装包未改动。\n旧元数据备份：{}",
                                        result.added_modules.len(), result.added_modules.join("、"), result.total_modules, backup.display())),
                                    None => Ok(format!("未发现遗漏；当前清单已包含 {} 个可选模块，没有修改发布内容。", result.total_modules)),
                                }
                            }, cx);
                            true
                        }).unwrap_or(true);
                        if accepted { window.close_dialog(cx); }
                    }))))
    }
}
