use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// Events emitted from the Windows system tray icon, native tray menu, and global hotkey.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DesktopEvent {
    ShowMainWindow,
    ShowPackagerWindow,
    ShowDevices,
    SendFile,
    SetSharingPaused(bool),
    ToggleQuickLauncher,
    RefreshCatalog,
    LaunchApp(String),
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentAppMenuItem {
    pub key: String,
    pub label: String,
}

#[cfg(windows)]
mod imp {
    use std::sync::{Arc, Mutex};
    use std::thread;

    use global_hotkey::hotkey::HotKey;
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
    use tokio::sync::mpsc::UnboundedSender;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, MSG, PostQuitMessage, PostThreadMessageW, TranslateMessage, WM_APP,
    };

    use super::{DesktopEvent, RecentAppMenuItem};

    const WM_DRYDOCK_CMD: u32 = WM_APP + 7;
    const MENU_QUICK_LAUNCH: &str = "drydock.quick_launch";
    const MENU_SHOW_MAIN: &str = "drydock.show_main";
    const MENU_REFRESH: &str = "drydock.refresh";
    const DEVICES: &str = "drydock.devices";
    const SEND: &str = "drydock.send";
    const PAUSE: &str = "drydock.pause";
    const RESUME: &str = "drydock.resume";
    const MENU_QUIT: &str = "drydock.quit";
    const MENU_APP_PREFIX: &str = "drydock.app:";

    enum Command {
        UpdateHotkey(String),
        UpdateRecent(Vec<RecentAppMenuItem>),
        Collaboration(Option<(bool, usize, usize)>),
        Shutdown,
    }

    pub struct DesktopHandle {
        thread_id: u32,
        queue: Arc<Mutex<Vec<Command>>>,
    }

    impl DesktopHandle {
        pub fn start(
            initial_hotkey: &str,
            icon_rgba_32: &'static [u8],
            initial_recent: Vec<RecentAppMenuItem>,
            event_tx: UnboundedSender<DesktopEvent>,
        ) -> Self {
            let queue: Arc<Mutex<Vec<Command>>> = Arc::new(Mutex::new(Vec::new()));
            let queue_bg = Arc::clone(&queue);
            let hotkey_owned = initial_hotkey.to_owned();
            let (tid_tx, tid_rx) = std::sync::mpsc::channel::<u32>();

            // Install global callbacks once to forward events directly into the async UI channel.
            let tx_tray = event_tx.clone();
            TrayIconEvent::set_event_handler(Some(move |ev: TrayIconEvent| {
                if let TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } = ev
                {
                    let _ = tx_tray.send(DesktopEvent::ShowMainWindow);
                }
            }));

            let tx_menu = event_tx.clone();
            MenuEvent::set_event_handler(Some(Arc::new(move |ev: MenuEvent| {
                let id = ev.id.0.as_str();
                match id {
                    MENU_QUICK_LAUNCH => {
                        let _ = tx_menu.send(DesktopEvent::ToggleQuickLauncher);
                    }
                    MENU_SHOW_MAIN => {
                        let _ = tx_menu.send(DesktopEvent::ShowMainWindow);
                    }
                    DEVICES => {
                        let _ = tx_menu.send(DesktopEvent::ShowDevices);
                    }
                    SEND => {
                        let _ = tx_menu.send(DesktopEvent::SendFile);
                    }
                    PAUSE | RESUME => {
                        let _ = tx_menu.send(DesktopEvent::SetSharingPaused(id == PAUSE));
                    }
                    MENU_REFRESH => {
                        let _ = tx_menu.send(DesktopEvent::RefreshCatalog);
                    }
                    MENU_QUIT => {
                        let _ = tx_menu.send(DesktopEvent::Quit);
                    }
                    other => {
                        if let Some(app_key) = other.strip_prefix(MENU_APP_PREFIX) {
                            let _ = tx_menu.send(DesktopEvent::LaunchApp(app_key.to_owned()));
                        }
                    }
                }
            })));

            let tx_hk = event_tx;
            GlobalHotKeyEvent::set_event_handler(Some(move |ev: GlobalHotKeyEvent| {
                if ev.state == HotKeyState::Pressed {
                    let _ = tx_hk.send(DesktopEvent::ToggleQuickLauncher);
                }
            }));

            let _ = thread::Builder::new()
                .name("drydock-tray-hotkey".into())
                .spawn(move || {
                    // SAFETY: `GetCurrentThreadId` has no preconditions.
                    #[allow(unsafe_code)]
                    let tid = unsafe { GetCurrentThreadId() };
                    let _ = tid_tx.send(tid);
                    run_win32_tray_loop(hotkey_owned, icon_rgba_32, initial_recent, queue_bg);
                });

            let thread_id = tid_rx.recv().unwrap_or(0);
            Self { thread_id, queue }
        }

        fn send_cmd(&self, cmd: Command) {
            if let Ok(mut q) = self.queue.lock() {
                q.push(cmd);
            }
            if self.thread_id != 0 {
                // SAFETY: Posting custom `WM_APP` wake message to our dedicated tray thread.
                #[allow(unsafe_code)]
                unsafe {
                    let _ = PostThreadMessageW(
                        self.thread_id,
                        WM_DRYDOCK_CMD,
                        windows::Win32::Foundation::WPARAM(0),
                        windows::Win32::Foundation::LPARAM(0),
                    );
                }
            }
        }

        pub fn update_hotkey(&self, hotkey: String) {
            self.send_cmd(Command::UpdateHotkey(hotkey));
        }

        pub fn update_recent_apps(&self, recent: Vec<RecentAppMenuItem>) {
            self.send_cmd(Command::UpdateRecent(recent));
        }

        pub fn collaboration(&self, state: Option<(bool, usize, usize)>) {
            self.send_cmd(Command::Collaboration(state));
        }
        pub fn shutdown(&self) {
            self.send_cmd(Command::Shutdown);
        }
    }

    fn build_tray_menu(
        hotkey_label: &str,
        recent: &[RecentAppMenuItem],
        sharing: Option<(bool, usize, usize)>,
    ) -> Menu {
        let menu = Menu::new();
        let quick_label = if hotkey_label.trim().is_empty() {
            "快速启动".to_owned()
        } else {
            format!("快速启动 ({hotkey_label})")
        };
        let _ = menu.append(&MenuItem::with_id(MENU_QUICK_LAUNCH, quick_label, true, None));
        let _ = menu.append(&MenuItem::with_id(MENU_SHOW_MAIN, "打开主窗口", true, None));
        let _ = menu.append(&PredefinedMenuItem::separator());

        if !recent.is_empty() {
            for item in recent.iter().take(6) {
                let id = format!("{MENU_APP_PREFIX}{}", item.key);
                let _ = menu.append(&MenuItem::with_id(id, &item.label, true, None));
            }
            let _ = menu.append(&PredefinedMenuItem::separator());
        }

        let title = match sharing {
            Some((_, _, count)) if count > 0 => format!("我的设备 · {count} 个配对请求"),
            Some((true, ..)) => "我的设备 · 已暂停".into(),
            Some((false, count, _)) => format!("我的设备 · {count} 台已连接"),
            None => "跨设备协同…".into(),
        };
        let _ = menu.append(&MenuItem::with_id(DEVICES, title, true, None));
        if let Some((paused, count, _)) = sharing {
            let (action, label) = if paused {
                (RESUME, "恢复共享")
            } else {
                (PAUSE, "暂停共享")
            };
            let _ = menu.append(&MenuItem::with_id(action, label, true, None));
            let _ = menu.append(&MenuItem::with_id(SEND, "发送文件…", !paused && count > 0, None));
        }
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&MenuItem::with_id(MENU_REFRESH, "刷新分发源", true, None));
        let _ = menu.append(&MenuItem::with_id(MENU_QUIT, "退出 Drydock", true, None));
        menu
    }

    fn register_hotkey_str(manager: &GlobalHotKeyManager, spec: &str) -> Option<HotKey> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return None;
        }
        match trimmed.parse::<HotKey>() {
            Ok(hk) => match manager.register(hk) {
                Ok(()) => Some(hk),
                Err(err) => {
                    tracing::warn!("failed to register global hotkey `{trimmed}`: {err}");
                    None
                }
            },
            Err(err) => {
                tracing::warn!("invalid global hotkey `{trimmed}`: {err}");
                None
            }
        }
    }

    fn run_win32_tray_loop(
        mut current_hotkey_label: String,
        icon_rgba_32: &'static [u8],
        mut current_recent: Vec<RecentAppMenuItem>,
        queue: Arc<Mutex<Vec<Command>>>,
    ) {
        let hk_manager = GlobalHotKeyManager::new().ok();
        let mut active_hotkey = hk_manager
            .as_ref()
            .and_then(|mgr| register_hotkey_str(mgr, &current_hotkey_label));

        let mut sharing = None;
        let initial_menu = build_tray_menu(&current_hotkey_label, &current_recent, sharing);
        let tray_icon = Icon::from_rgba(icon_rgba_32.to_vec(), 32, 32)
            .ok()
            .and_then(|icon| {
                TrayIconBuilder::new()
                    .with_tooltip("Drydock Launcher")
                    .with_icon(icon)
                    .with_menu(Box::new(initial_menu))
                    .with_menu_on_left_click(false)
                    .build()
                    .ok()
            });

        let mut msg = MSG::default();
        loop {
            // SAFETY: Standard Win32 message loop for the hidden tray & hotkey windows owned by this thread.
            #[allow(unsafe_code)]
            let res = unsafe { GetMessageW(&mut msg, None, 0, 0) };
            if res.0 <= 0 {
                break;
            }
            if msg.message == WM_DRYDOCK_CMD {
                let cmds: Vec<Command> = queue
                    .lock()
                    .map(|mut q| std::mem::take(&mut *q))
                    .unwrap_or_default();
                for cmd in cmds {
                    match cmd {
                        Command::UpdateHotkey(new_spec) => {
                            if let Some(mgr) = &hk_manager {
                                if let Some(prev) = active_hotkey.take() {
                                    let _ = mgr.unregister(prev);
                                }
                                active_hotkey = register_hotkey_str(mgr, &new_spec);
                            }
                            current_hotkey_label = new_spec;
                            if let Some(tray) = &tray_icon {
                                let menu = build_tray_menu(&current_hotkey_label, &current_recent, sharing);
                                tray.set_menu(Some(Box::new(menu)));
                            }
                        }
                        Command::UpdateRecent(items) => {
                            current_recent = items;
                            if let Some(tray) = &tray_icon {
                                let menu = build_tray_menu(&current_hotkey_label, &current_recent, sharing);
                                tray.set_menu(Some(Box::new(menu)));
                            }
                        }
                        Command::Collaboration(state) => {
                            if sharing != state {
                                sharing = state;
                                if let Some(tray) = tray_icon.as_ref() {
                                    let menu =
                                        build_tray_menu(&current_hotkey_label, &current_recent, sharing);
                                    tray.set_menu(Some(Box::new(menu)));
                                }
                            }
                        }
                        Command::Shutdown => {
                            // SAFETY: Cleanly terminate this thread's Win32 message loop.
                            #[allow(unsafe_code)]
                            unsafe {
                                PostQuitMessage(0);
                            }
                        }
                    }
                }
                continue;
            }
            // SAFETY: Dispatch standard messages to hidden tray/hotkey window procedures.
            #[allow(unsafe_code)]
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        if let (Some(mgr), Some(hk)) = (&hk_manager, active_hotkey.take()) {
            let _ = mgr.unregister(hk);
        }
        drop(tray_icon);
    }
}

#[cfg(not(windows))]
mod imp {
    use tokio::sync::mpsc::UnboundedSender;

    use super::{DesktopEvent, RecentAppMenuItem};

    pub struct DesktopHandle;

    impl DesktopHandle {
        pub fn start(
            _initial_hotkey: &str,
            _icon_rgba_32: &'static [u8],
            _initial_recent: Vec<RecentAppMenuItem>,
            _event_tx: UnboundedSender<DesktopEvent>,
        ) -> Self {
            Self
        }

        pub fn update_hotkey(&self, _hotkey: String) {}
        pub fn update_recent_apps(&self, _recent: Vec<RecentAppMenuItem>) {}
        pub fn collaboration(&self, _state: Option<(bool, usize, usize)>) {}
        pub fn shutdown(&self) {}
    }
}

pub struct DesktopService {
    inner: imp::DesktopHandle,
}

impl DesktopService {
    pub fn start(
        initial_hotkey: &str,
        icon_rgba_32: &'static [u8],
        initial_recent: Vec<RecentAppMenuItem>,
    ) -> (
        Self,
        UnboundedReceiver<DesktopEvent>,
        UnboundedSender<DesktopEvent>,
    ) {
        let (tx, rx) = unbounded_channel();
        let inner = imp::DesktopHandle::start(initial_hotkey, icon_rgba_32, initial_recent, tx.clone());
        (Self { inner }, rx, tx)
    }

    pub fn update_hotkey(&self, hotkey: String) {
        self.inner.update_hotkey(hotkey);
    }

    pub fn update_recent_apps(&self, recent: Vec<RecentAppMenuItem>) {
        self.inner.update_recent_apps(recent);
    }

    pub fn collaboration(&self, state: Option<(bool, usize, usize)>) {
        self.inner.collaboration(state);
    }

    pub fn shutdown(&self) {
        self.inner.shutdown();
    }
}

impl Drop for DesktopService {
    fn drop(&mut self) {
        self.inner.shutdown();
    }
}
