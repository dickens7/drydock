#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod elevation;
pub mod env_detect;
pub mod error;
pub mod held_file;
pub mod self_update;
pub mod shortcut;
pub mod single_instance;
pub mod smb_auth;

pub use elevation::{
    BatchExecutionReport, ElevatedBatchPlan, ElevatedStep, ElevatedStepKind, StepOutcome, run_elevated_batch,
};
pub use error::WinError;
pub use held_file::HeldFile;
pub use self_update::{apply_self_update, cleanup_old_binaries};
pub use single_instance::SingleInstanceGuard;
pub use smb_auth::{
    SmbErrorKind, classify_io_error, classify_win32_error, disconnect_smb_share, extract_smb_share_root,
    prompt_native_smb_login,
};
