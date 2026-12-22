use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use drydock_core::TaskPhase;
use drydock_manifest::{AppKind, ArtifactFormat, SourceKind};
use drydock_transport::SourceHealth;
use gpui_kit::{Image, ImageFormat, Window};

pub const BRAND_ICON_PNG: &[u8] = include_bytes!("../../../assets/drydock-256.png");
pub const TRAY_ICON_RGBA_32: &[u8] = include_bytes!("../../../assets/drydock-32.rgba");

pub fn load_brand_icon() -> Arc<Image> {
    Arc::new(Image::from_bytes(ImageFormat::Png, BRAND_ICON_PNG.to_vec()))
}

/// Shared UI-side cache mapping file paths to stable [`gpui_kit::Image`] handles so GPUI
/// reuses decoded GPU textures across frames and across Quick Launcher (`Alt+Space`) open/close cycles.
#[derive(Default)]
pub struct UiIconCache {
    entries: Mutex<HashMap<PathBuf, (usize, Arc<Image>)>>,
}

impl UiIconCache {
    pub fn get(&self, path: &Path, raw_icons: &BTreeMap<PathBuf, Arc<Vec<u8>>>) -> Option<Arc<Image>> {
        let bytes_arc = raw_icons.get(path)?;
        let ptr_key = Arc::as_ptr(bytes_arc) as usize;

        if let Ok(guard) = self.entries.lock()
            && let Some((cached_ptr, img)) = guard.get(path)
            && *cached_ptr == ptr_key
        {
            return Some(Arc::clone(img));
        }

        let fmt = detect_image_format(bytes_arc);
        let img = Arc::new(Image::from_bytes(fmt, (**bytes_arc).clone()));
        if let Ok(mut guard) = self.entries.lock() {
            guard.insert(path.to_path_buf(), (ptr_key, Arc::clone(&img)));
        }
        Some(img)
    }
}

fn detect_image_format(bytes: &[u8]) -> ImageFormat {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        ImageFormat::Png
    } else if bytes.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        ImageFormat::Ico
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        ImageFormat::Jpeg
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        ImageFormat::Webp
    } else if bytes.starts_with(b"BM") {
        ImageFormat::Bmp
    } else {
        ImageFormat::Png
    }
}

pub fn extract_window_hwnd(window: &Window) -> isize {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};

        if let Ok(handle) = HasWindowHandle::window_handle(window)
            && let RawWindowHandle::Win32(win) = handle.as_raw()
        {
            return win.hwnd.get();
        }
        0
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        0
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;

    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn kind_badge(kind: AppKind, format: Option<ArtifactFormat>) -> &'static str {
    match kind {
        AppKind::UnityEditor => "Unity Editor",
        AppKind::Portable => match format {
            Some(ArtifactFormat::RawExe) => "单文件 EXE",
            _ => "绿色便携包",
        },
        AppKind::Installer => "静默安装器",
    }
}

pub fn source_kind_label(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Smb => "SMB 内网共享",
        SourceKind::Http => "HTTP / HTTPS",
        SourceKind::Local => "本地目录",
    }
}

pub fn source_health_label(health: &SourceHealth) -> String {
    match health {
        SourceHealth::Unknown => "未检测".to_owned(),
        SourceHealth::Disabled => "已禁用".to_owned(),
        SourceHealth::Connected => "已连接".to_owned(),
        SourceHealth::AuthRequired { .. } => "未登录".to_owned(),
        SourceHealth::CredentialConflict { .. } => "凭据冲突 (1219)".to_owned(),
        SourceHealth::Unreachable { reason } => format!("不可达: {reason}"),
    }
}

pub fn task_phase_label(phase: &TaskPhase) -> &'static str {
    match phase {
        TaskPhase::Queued => "排队中",
        TaskPhase::Downloading => "下载中",
        TaskPhase::Verifying => "校验 SHA-256",
        TaskPhase::Extracting => "解压中",
        TaskPhase::RunningInstaller => "静默安装中",
        TaskPhase::Finalizing => "收尾写入状态",
        TaskPhase::Cancelling => "正在取消...",
        TaskPhase::Completed => "已完成",
        TaskPhase::Failed => "失败",
        TaskPhase::Cancelled => "已取消",
    }
}

pub fn open_folder_in_file_manager(dir: &std::path::Path) {
    #[cfg(windows)]
    let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(dir).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
}
