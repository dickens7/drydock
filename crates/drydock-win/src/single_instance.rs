use crate::error::WinError;

/// Ensures only one interactive Drydock instance runs per user session.
/// Can be explicitly released via [`SingleInstanceGuard::release`] right before
/// spawning a newly updated process during self-update.
pub struct SingleInstanceGuard {
    #[cfg(windows)]
    handle: Option<windows::Win32::Foundation::HANDLE>,
}

impl SingleInstanceGuard {
    #[cfg(windows)]
    pub fn acquire() -> Result<Option<Self>, WinError> {
        use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
        use windows::Win32::System::Threading::CreateMutexW;
        use windows::core::w;

        // SAFETY: Creating a named per-session mutex with a static wide string literal.
        #[allow(unsafe_code)]
        let handle = unsafe { CreateMutexW(None, false, w!("Local\\DrydockLauncherSingleInstance")) }
            .map_err(|e| WinError::Win32 {
                api: "CreateMutexW",
                code: e.code().0 as u32,
                message: e.to_string(),
            })?;

        // SAFETY: `GetLastError` immediately inspects the mutex creation status on this thread.
        #[allow(unsafe_code)]
        let last_err = unsafe { GetLastError() };
        if last_err == ERROR_ALREADY_EXISTS {
            // SAFETY: closing duplicate handle since another instance owns the mutex.
            #[allow(unsafe_code)]
            let _ = unsafe { CloseHandle(handle) };
            return Ok(None);
        }

        Ok(Some(Self { handle: Some(handle) }))
    }

    #[cfg(not(windows))]
    pub fn acquire() -> Result<Option<Self>, WinError> {
        Ok(Some(Self {}))
    }

    /// Explicitly releases the OS mutex handle (e.g. before self-update relaunch).
    pub fn release(&mut self) {
        #[cfg(windows)]
        if let Some(handle) = self.handle.take() {
            // SAFETY: closing our owned mutex handle once.
            #[allow(unsafe_code)]
            let _ = unsafe { windows::Win32::Foundation::CloseHandle(handle) };
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        self.release();
    }
}

// SAFETY: The named mutex is created with `bInitialOwner = false` (never locked/owned by a
// specific thread) and the only operation performed on the HANDLE is `CloseHandle`, which is
// thread-safe from any thread in the same process on Windows.
#[allow(unsafe_code)]
unsafe impl Send for SingleInstanceGuard {}

const _: fn() = || {
    fn assert_send<T: Send>() {}
    assert_send::<SingleInstanceGuard>();
};
