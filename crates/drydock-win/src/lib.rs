#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod desktop;
pub mod dialogs;
pub mod elevation;
pub mod env_detect;
pub mod error;
pub mod file_icon;
pub mod fs_retry;
pub mod held_file;
pub mod self_update;
pub mod shortcut;
pub mod single_instance;
pub mod smb_auth;
pub mod start_menu;
pub mod window_ops;

pub use desktop::{DesktopEvent, DesktopService, RecentAppMenuItem};
pub use dialogs::{pick_file, pick_file_async, pick_folder, pick_folder_async};
pub use elevation::{
    BatchExecutionReport, ElevatedBatchPlan, ElevatedStep, ElevatedStepKind, StepOutcome, run_elevated_batch,
};
pub use env_detect::{discover_registry_recent_unity_projects, discover_registry_unity_editor_dirs};
pub use error::WinError;
pub use file_icon::{extract_file_icon_png, extract_file_icons_batch};
pub use fs_retry::rename_with_retry;
pub use held_file::HeldFile;
pub use self_update::{apply_self_update, cleanup_old_binaries};
pub use single_instance::SingleInstanceGuard;
pub use smb_auth::{
    SmbErrorKind, classify_io_error, classify_win32_error, disconnect_smb_share, extract_smb_share_root,
    prompt_native_smb_login,
};
pub use start_menu::{StartMenuApp, scan_start_menu_apps};
pub use window_ops::{hide_window_hwnd, open_shell_target, show_and_focus_hwnd};
