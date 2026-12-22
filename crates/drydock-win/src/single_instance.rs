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
            // Signal the existing running instance (even if hidden in the system tray) to show itself.
            signal_existing_instance_wakeup();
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

    /// Starts a lightweight listener that invokes `on_wakeup` whenever a second launch of
    /// `drydock.exe` requests bringing the existing window to the foreground.
    pub fn spawn_wakeup_listener<F>(on_wakeup: F)
    where
        F: Fn() + Send + 'static,
    {
        #[cfg(windows)]
        {
            use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
            use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
            use windows::core::w;

            let _ = std::thread::Builder::new()
                .name("drydock-wakeup-listener".into())
                .spawn(move || {
                    // SAFETY: Auto-reset named event in local session namespace.
                    #[allow(unsafe_code)]
                    let Ok(evt) = (unsafe {
                        CreateEventW(None, false, false, w!("Local\\DrydockLauncherWakeupEvent"))
                    }) else {
                        return;
                    };
                    loop {
                        // SAFETY: Blocking wait on our owned Win32 event handle.
                        #[allow(unsafe_code)]
                        let wait = unsafe { WaitForSingleObject(evt, INFINITE) };
                        if wait == WAIT_OBJECT_0 {
                            on_wakeup();
                        } else {
                            break;
                        }
                    }
                    // SAFETY: Closing our owned handle on loop exit.
                    #[allow(unsafe_code)]
                    let _ = unsafe { CloseHandle(evt) };
                });
        }
        #[cfg(not(windows))]
        {
            let _ = on_wakeup;
        }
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

#[cfg(windows)]
fn signal_existing_instance_wakeup() {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{EVENT_MODIFY_STATE, OpenEventW, SetEvent};
    use windows::core::w;

    // SAFETY: Opening and signaling the named auto-reset event created by the primary instance.
    #[allow(unsafe_code)]
    unsafe {
        if let Ok(evt) = OpenEventW(EVENT_MODIFY_STATE, false, w!("Local\\DrydockLauncherWakeupEvent")) {
            let _ = SetEvent(evt);
            let _ = CloseHandle(evt);
        }
    }
}

const _: fn() = || {
    fn assert_send<T: Send>() {}
    assert_send::<SingleInstanceGuard>();
};
