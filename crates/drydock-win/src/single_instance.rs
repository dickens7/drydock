use crate::error::WinError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceRequest {
    ShowMainWindow,
    ShowPackagerWindow,
}

/// Ensures only one interactive Drydock instance runs per user session.
/// Can be explicitly released via [`SingleInstanceGuard::release`] right before
/// spawning a newly updated process during self-update.
pub struct SingleInstanceGuard {
    #[cfg(windows)]
    handle: Option<windows::Win32::Foundation::HANDLE>,
    #[cfg(windows)]
    request_events: Option<InstanceEvents>,
}

impl SingleInstanceGuard {
    pub fn acquire() -> Result<Option<Self>, WinError> {
        Self::acquire_with_request(InstanceRequest::ShowMainWindow)
    }

    /// Acquires the instance guard or forwards the requested view to the running instance.
    #[cfg(windows)]
    pub fn acquire_with_request(request: InstanceRequest) -> Result<Option<Self>, WinError> {
        use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError};
        use windows::Win32::System::Threading::CreateMutexW;
        use windows::core::w;

        // Hold both events before publishing the mutex so launches during startup remain queued.
        let request_events = InstanceEvents::create(MAIN_EVENT_NAME, PACKAGER_EVENT_NAME)?;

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
            let forwarded = request_events.signal(request);
            // SAFETY: closing duplicate handle since another instance owns the mutex.
            #[allow(unsafe_code)]
            let _ = unsafe { CloseHandle(handle) };
            forwarded?;
            return Ok(None);
        }

        Ok(Some(Self {
            handle: Some(handle),
            request_events: Some(request_events),
        }))
    }

    #[cfg(not(windows))]
    pub fn acquire_with_request(_request: InstanceRequest) -> Result<Option<Self>, WinError> {
        Ok(Some(Self {}))
    }

    /// Starts a lightweight listener that invokes `on_wakeup` whenever a second launch of
    /// `drydock.exe` requests bringing the existing window to the foreground.
    pub fn spawn_wakeup_listener<F>(on_wakeup: F)
    where
        F: Fn() + Send + 'static,
    {
        Self::spawn_request_listener(move |_| on_wakeup());
    }

    /// Listens for view requests forwarded by subsequent command-line launches.
    pub fn spawn_request_listener<F>(on_request: F)
    where
        F: Fn(InstanceRequest) + Send + 'static,
    {
        #[cfg(windows)]
        {
            use windows::Win32::System::Threading::INFINITE;

            let _ = std::thread::Builder::new()
                .name("drydock-wakeup-listener".into())
                .spawn(move || {
                    let Ok(events) = InstanceEvents::create(MAIN_EVENT_NAME, PACKAGER_EVENT_NAME) else {
                        return;
                    };
                    while let Some(request) = events.wait_for_request(INFINITE) {
                        on_request(request);
                    }
                });
        }
        #[cfg(not(windows))]
        {
            let _ = on_request;
        }
    }

    /// Explicitly releases the OS mutex handle (e.g. before self-update relaunch).
    pub fn release(&mut self) {
        #[cfg(windows)]
        {
            self.request_events.take();
            if let Some(handle) = self.handle.take() {
                // SAFETY: closing our owned mutex handle once.
                #[allow(unsafe_code)]
                let _ = unsafe { windows::Win32::Foundation::CloseHandle(handle) };
            }
        }
    }
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        self.release();
    }
}

// SAFETY: The mutex uses `bInitialOwner = false` and the events have no thread affinity.
// Their handles can be signalled, waited on, and closed from any thread in this process.
#[allow(unsafe_code)]
unsafe impl Send for SingleInstanceGuard {}

#[cfg(windows)]
const MAIN_EVENT_NAME: windows::core::PCWSTR = windows::core::w!("Local\\DrydockLauncherWakeupEvent");
#[cfg(windows)]
const PACKAGER_EVENT_NAME: windows::core::PCWSTR = windows::core::w!("Local\\DrydockLauncherPackagerEvent");

#[cfg(windows)]
struct InstanceEvents {
    main: windows::Win32::Foundation::HANDLE,
    packager: windows::Win32::Foundation::HANDLE,
}

#[cfg(windows)]
impl InstanceEvents {
    fn create(
        main_name: windows::core::PCWSTR,
        packager_name: windows::core::PCWSTR,
    ) -> Result<Self, WinError> {
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::System::Threading::CreateEventW;

        // SAFETY: Names point to null-terminated strings valid for these calls.
        #[allow(unsafe_code)]
        let main = unsafe { CreateEventW(None, false, false, main_name) }
            .map_err(|e| event_error("CreateEventW", e))?;
        #[allow(unsafe_code)]
        let packager = match unsafe { CreateEventW(None, false, false, packager_name) } {
            Ok(event) => event,
            Err(error) => {
                // SAFETY: Close the owned first event if creating the second event failed.
                #[allow(unsafe_code)]
                let _ = unsafe { CloseHandle(main) };
                return Err(event_error("CreateEventW", error));
            }
        };
        Ok(Self { main, packager })
    }

    fn signal(&self, request: InstanceRequest) -> Result<(), WinError> {
        use windows::Win32::System::Threading::SetEvent;

        let event = match request {
            InstanceRequest::ShowMainWindow => self.main,
            InstanceRequest::ShowPackagerWindow => self.packager,
        };
        // SAFETY: Both event handles are owned and remain open for this call.
        #[allow(unsafe_code)]
        unsafe { SetEvent(event) }.map_err(|e| event_error("SetEvent", e))
    }

    fn wait_for_request(&self, timeout_ms: u32) -> Option<InstanceRequest> {
        use windows::Win32::Foundation::WAIT_OBJECT_0;
        use windows::Win32::System::Threading::WaitForMultipleObjects;

        // SAFETY: Both handles stay open while waiting and are valid auto-reset events.
        #[allow(unsafe_code)]
        let result = unsafe { WaitForMultipleObjects(&[self.main, self.packager], false, timeout_ms) };
        match result.0 {
            index if index == WAIT_OBJECT_0.0 => Some(InstanceRequest::ShowMainWindow),
            index if index == WAIT_OBJECT_0.0 + 1 => Some(InstanceRequest::ShowPackagerWindow),
            _ => None,
        }
    }
}

#[cfg(windows)]
impl Drop for InstanceEvents {
    fn drop(&mut self) {
        // SAFETY: These two event handles are owned and closed exactly once.
        #[allow(unsafe_code)]
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.main);
            let _ = windows::Win32::Foundation::CloseHandle(self.packager);
        }
    }
}

#[cfg(windows)]
fn event_error(api: &'static str, error: windows::core::Error) -> WinError {
    WinError::Win32 {
        api,
        code: error.code().0 as u32,
        message: error.to_string(),
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows::core::PCWSTR;

    #[test]
    fn forwards_pending_packager_and_main_requests() {
        let pid = std::process::id();
        let main_name: Vec<u16> = format!("Local\\DrydockMainRequestTest-{pid}")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let packager_name: Vec<u16> = format!("Local\\DrydockPackagerRequestTest-{pid}")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        let names = (PCWSTR(main_name.as_ptr()), PCWSTR(packager_name.as_ptr()));
        let primary = InstanceEvents::create(names.0, names.1).unwrap();
        {
            let secondary = InstanceEvents::create(names.0, names.1).unwrap();
            secondary.signal(InstanceRequest::ShowPackagerWindow).unwrap();
        }
        assert_eq!(
            primary.wait_for_request(0),
            Some(InstanceRequest::ShowPackagerWindow)
        );
        assert_eq!(primary.wait_for_request(0), None);

        let secondary = InstanceEvents::create(names.0, names.1).unwrap();
        secondary.signal(InstanceRequest::ShowMainWindow).unwrap();
        assert_eq!(primary.wait_for_request(0), Some(InstanceRequest::ShowMainWindow));
        assert_eq!(primary.wait_for_request(0), None);
    }
}

const _: fn() = || {
    fn assert_send<T: Send>() {}
    assert_send::<SingleInstanceGuard>();
};
