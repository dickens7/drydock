#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod app;
mod design;
mod diagnostics;
mod format;
mod github_view;
mod packager_view;
mod quick_launcher;
mod sync_bridge;
mod unity_projects_view;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};

use clap::Parser;
use drydock_core::{Engine, PathLayout, build_recent_menu_items};
use drydock_win::single_instance::InstanceRequest;
use drydock_win::{
    DesktopEvent, DesktopService, SingleInstanceGuard, cleanup_old_binaries, hide_window_hwnd,
    show_and_focus_hwnd,
};
use gpui_kit::TaskExt;
use gpui_kit::assets::Assets;
use gpui_kit::component::TitleBar;
use gpui_kit::{
    AnyWindowHandle, App, AppContext, Bounds, Entity, Point, Size, WindowBounds, WindowKind, WindowOptions,
    px,
};
use tokio::runtime::Handle as TokioHandle;
use tokio::sync::mpsc::unbounded_channel;

use crate::app::DrydockApp;
use crate::format::{TRAY_ICON_RGBA_32, UiIconCache, extract_window_hwnd};
use crate::quick_launcher::{QuickLauncherCallback, QuickLauncherView};

#[derive(Parser, Debug)]
#[command(
    name = "drydock",
    version,
    about = "Drydock Windows-first application & Unity launcher"
)]
struct Cli {
    /// Run in portable mode using the executable directory as root
    #[arg(long)]
    portable: bool,

    /// Explicit custom portable root directory (stores data, cache, and default apps together)
    #[arg(long)]
    root: Option<PathBuf>,

    /// Unlock the graphical Repository Packager & Publisher tab inside Drydock
    #[arg(long, alias = "packager", alias = "admin")]
    pack: bool,

    /// Start minimized to the Windows system tray
    #[arg(long, alias = "tray")]
    minimized: bool,

    /// Internal self-update flag: remove leftover `.old` binaries from previous version
    #[arg(long, hide = true)]
    cleanup_old: bool,

    /// Internal self-update flag: previous process PID to wait for before cleanup
    #[arg(long, hide = true)]
    wait_pid: Option<u32>,

    /// Developer-only isolated UI preview; requires a marked disposable root.
    #[arg(long, hide = true)]
    ui_preview: bool,
}

fn main() {
    let cli = Cli::parse();
    if cli.ui_preview
        && (!cfg!(debug_assertions)
            || cli
                .root
                .as_ref()
                .is_none_or(|root| !root.is_absolute() || !root.join(".drydock-ui-preview").is_file()))
    {
        eprintln!("UI preview requires a debug build and an explicit root containing .drydock-ui-preview");
        return;
    }

    if cli.cleanup_old {
        cleanup_old_binaries(cli.wait_pid);
    }

    // A preview may talk only to a fixture explicitly placed inside its disposable root.
    let sync_access = if !cli.ui_preview {
        sync_bridge::Access::Live
    } else if cli.root.as_ref().is_some_and(|root| {
        std::env::var_os("FREESYNC_RUNTIME_DIR")
            .map(PathBuf::from)
            .as_ref()
            == Some(root)
            && root.join("freesyncd.endpoint.json").is_file()
    }) {
        sync_bridge::Access::Fixture
    } else {
        sync_bridge::Access::Disabled
    };
    let layout = match PathLayout::detect(cli.portable, cli.root) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("failed to initialize Drydock path layout: {e}");
            return;
        }
    };

    let session_log = diagnostics::init(layout.data_dir());
    let startup_preview = cli.ui_preview;
    let instance_request = if cli.pack {
        InstanceRequest::ShowPackagerWindow
    } else {
        InstanceRequest::ShowMainWindow
    };
    let single_guard = if cli.ui_preview {
        Arc::new(Mutex::new(None))
    } else {
        match SingleInstanceGuard::acquire_with_request(instance_request) {
            Ok(Some(guard)) => Arc::new(Mutex::new(Some(guard))),
            Ok(None) => {
                tracing::info!("another Drydock instance is already running; signalled wakeup and exiting");
                return;
            }
            Err(e) => {
                tracing::error!("failed to acquire or contact the Drydock instance: {e}");
                return;
            }
        }
    };

    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            diagnostics::fatal("无法启动后台运行时", &e, session_log.as_deref(), startup_preview);
            return;
        }
    };

    let engine = {
        // SourceManager may construct reqwest transports. Keep that construction inside
        // the Tokio reactor context so transport resources are dropped safely as well.
        let _runtime_guard = runtime.enter();
        match Engine::open(layout) {
            Ok(eng) => eng,
            Err(e) => {
                diagnostics::fatal(
                    "无法读取应用配置或安装状态",
                    &e,
                    session_log.as_deref(),
                    startup_preview,
                );
                return;
            }
        }
    };

    let init_snap = engine.snapshot();
    let initial_recent = build_recent_menu_items(&init_snap, engine.layout());
    let (desktop_service, mut desktop_rx, desktop_tx) = DesktopService::start(
        if startup_preview {
            ""
        } else {
            &init_snap.config.ui.quick_launch_hotkey
        },
        TRAY_ICON_RGBA_32,
        initial_recent,
    );
    let desktop = Arc::new(desktop_service);

    // Forward subsequent launches to the requested page in this instance.
    let wake_tx = desktop_tx.clone();
    if !cli.ui_preview {
        SingleInstanceGuard::spawn_request_listener(move |request| {
            let event = match request {
                InstanceRequest::ShowMainWindow => DesktopEvent::ShowMainWindow,
                InstanceRequest::ShowPackagerWindow => DesktopEvent::ShowPackagerWindow,
            };
            let _ = wake_tx.send(event);
        });
    }

    // Keep tray "Recent Apps" submenu synced whenever engine snapshots change.
    {
        let mut snap_rx = engine.subscribe();
        let eng_sync = Arc::clone(&engine);
        let desk_sync = Arc::clone(&desktop);
        runtime.spawn(async move {
            while snap_rx.changed().await.is_ok() {
                let snap = snap_rx.borrow().clone();
                let recent = build_recent_menu_items(&snap, eng_sync.layout());
                desk_sync.update_recent_apps(recent);
            }
        });
    }

    let tokio_handle = runtime.handle().clone();
    let packager_enabled = cli.pack;
    let start_minimized = cli.minimized;

    gpui_kit::application().with_assets(Assets).run(move |cx| {
        gpui_kit::init(cx);

        let mut options = TitleBar::window_options();
        options.window_min_size = Some(Size {
            width: px(800.0),
            height: px(560.0),
        });
        options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
            None,
            Size {
                width: px(1360.0),
                height: px(840.0),
            },
            cx,
        )));

        let icon_cache = Arc::new(UiIconCache::default());
        let quitting = Arc::new(AtomicBool::new(false));
        let main_hwnd = Arc::new(AtomicIsize::new(0));
        let main_entity: Arc<Mutex<Option<Entity<DrydockApp>>>> = Arc::new(Mutex::new(None));
        let main_window_handle: Arc<Mutex<Option<AnyWindowHandle>>> = Arc::new(Mutex::new(None));
        let quick_window_handle: Arc<Mutex<Option<AnyWindowHandle>>> = Arc::new(Mutex::new(None));
        let (ql_cb_tx, mut ql_cb_rx) = unbounded_channel::<QuickLauncherCallback>();

        let eng_open = Arc::clone(&engine);
        let handle_open = tokio_handle.clone();
        let guard_open = Arc::clone(&single_guard);
        let desk_open = Arc::clone(&desktop);
        let desk_tx_open = desktop_tx.clone();
        let ql_cb_tx_open = ql_cb_tx.clone();
        let icons_open = Arc::clone(&icon_cache);
        let quitting_close = Arc::clone(&quitting);
        let main_hwnd_open = Arc::clone(&main_hwnd);
        let main_entity_open = Arc::clone(&main_entity);
        let main_win_open = Arc::clone(&main_window_handle);

        gpui_kit::open_window(options, cx, move |window, cx| {
            let hwnd = extract_window_hwnd(window);
            main_hwnd_open.store(hwnd, Ordering::SeqCst);

            if let Ok(mut slot) = main_win_open.lock() {
                *slot = Some(window.window_handle());
            }

            let eng_close = Arc::clone(&eng_open);
            let q_flag = Arc::clone(&quitting_close);
            window.on_window_should_close(cx, move |window, app| {
                if startup_preview {
                    app.quit();
                    return true;
                }
                if q_flag.load(Ordering::SeqCst) {
                    return true;
                }
                let close_to_tray = eng_close.snapshot().config.ui.close_to_tray;
                if close_to_tray && cfg!(windows) {
                    hide_window_hwnd(extract_window_hwnd(window));
                    return false;
                }
                true
            });

            if start_minimized && cfg!(windows) {
                hide_window_hwnd(hwnd);
            }

            let app_entity = cx.new(|cx| {
                DrydockApp::new(
                    eng_open,
                    handle_open,
                    guard_open,
                    desk_open,
                    desk_tx_open,
                    ql_cb_tx_open,
                    icons_open,
                    packager_enabled,
                    sync_access,
                    window,
                    cx,
                )
            });
            if let Ok(mut slot) = main_entity_open.lock() {
                *slot = Some(app_entity.clone());
            }
            app_entity
        })
        .detach_and_log_err(cx);

        // Dispatch tray, global hotkey, and single-instance wakeup events on the GPUI foreground thread.
        let eng_ev = Arc::clone(&engine);
        let tk_ev = tokio_handle.clone();
        let desk_ev = Arc::clone(&desktop);
        let icons_ev = Arc::clone(&icon_cache);
        let quitting_ev = Arc::clone(&quitting);
        let hwnd_ev = Arc::clone(&main_hwnd);
        let main_win_ev = Arc::clone(&main_window_handle);
        let main_ent_ev = Arc::clone(&main_entity);
        let ql_win_ev = Arc::clone(&quick_window_handle);
        let ql_cb_tx_ev = ql_cb_tx.clone();

        cx.spawn(async move |cx| {
            while let Some(ev) = desktop_rx.recv().await {
                match ev {
                    DesktopEvent::ShowMainWindow => {
                        let hwnd = hwnd_ev.load(Ordering::SeqCst);
                        show_and_focus_hwnd(hwnd);
                        let win_opt = main_win_ev.lock().ok().and_then(|g| *g);
                        if let Some(wh) = win_opt {
                            let _ = cx.update_window(wh, |_, window, _| {
                                window.activate_window();
                            });
                        }
                    }
                    DesktopEvent::ShowPackagerWindow
                    | DesktopEvent::ShowDevices
                    | DesktopEvent::SendFile
                    | DesktopEvent::SetSharingPaused(_) => {
                        let hwnd = hwnd_ev.load(Ordering::SeqCst);
                        show_and_focus_hwnd(hwnd);
                        let win_opt = main_win_ev.lock().ok().and_then(|g| *g);
                        let ent_opt = main_ent_ev.lock().ok().and_then(|g| g.clone());
                        if let (Some(wh), Some(ent)) = (win_opt, ent_opt) {
                            let _ = cx.update_window(wh, |_, window, cx| {
                                window.activate_window();
                                ent.update(cx, |app, cx| match ev {
                                    DesktopEvent::ShowPackagerWindow => app.open_packager(window, cx),
                                    DesktopEvent::SendFile => app.start_send(None, cx),
                                    DesktopEvent::SetSharingPaused(pause) => app.tray_share(pause, cx),
                                    _ => app.show_devices(cx),
                                });
                            });
                        }
                    }
                    DesktopEvent::ToggleQuickLauncher => {
                        let existing = ql_win_ev.lock().ok().and_then(|mut g| g.take());
                        if let Some(wh) = existing {
                            let closed = cx
                                .update_window(wh, |_, window, _| {
                                    window.remove_window();
                                })
                                .is_ok();
                            if closed {
                                continue;
                            }
                        }

                        let eng_ql = Arc::clone(&eng_ev);
                        let tk_ql = tk_ev.clone();
                        let cb_ql = ql_cb_tx_ev.clone();
                        let ic_ql = Arc::clone(&icons_ev);
                        let ql_slot = Arc::clone(&ql_win_ev);
                        cx.update(|cx| {
                            let devices = main_ent_ev
                                .lock()
                                .ok()
                                .and_then(|g| g.clone())
                                .map(|app| app.read(cx).device_shortcuts())
                                .unwrap_or_default();
                            open_quick_launcher_window(eng_ql, tk_ql, cb_ql, ic_ql, ql_slot, devices, cx);
                        });
                    }
                    DesktopEvent::RefreshCatalog => {
                        let eng_r = Arc::clone(&eng_ev);
                        tk_ev.spawn(async move {
                            let _ = eng_r.refresh_catalog().await;
                        });
                    }
                    DesktopEvent::LaunchApp(key) => {
                        let eng_l = Arc::clone(&eng_ev);
                        tk_ev.spawn(async move {
                            if let Err(e) = eng_l.launch_quick_key(&key).await {
                                eng_l.set_notice(Some(format!("托盘启动失败: {e}"))).await;
                            }
                        });
                    }
                    DesktopEvent::Quit => {
                        quitting_ev.store(true, Ordering::SeqCst);
                        desk_ev.shutdown();
                        cx.update(|cx| cx.quit());
                        break;
                    }
                }
            }
        })
        .detach();

        // Handle Quick Launcher callbacks (e.g. clicking an uninstalled Drydock app -> open install dialog in main window).
        let hwnd_cb = Arc::clone(&main_hwnd);
        let main_win_cb = Arc::clone(&main_window_handle);
        let main_ent_cb = Arc::clone(&main_entity);
        cx.spawn(async move |cx| {
            while let Some(cb) = ql_cb_rx.recv().await {
                let hwnd = hwnd_cb.load(Ordering::SeqCst);
                show_and_focus_hwnd(hwnd);
                let win_opt = main_win_cb.lock().ok().and_then(|g| *g);
                let ent_opt = main_ent_cb.lock().ok().and_then(|g| g.clone());
                if let (Some(wh), Some(ent)) = (win_opt, ent_opt) {
                    let _ = cx.update_window(wh, |_, window, cx| {
                        window.activate_window();
                        ent.update(cx, |app, cx| match cb {
                            QuickLauncherCallback::OpenInstallInMain(id) => {
                                app.open_install_for_app_id(&id, window, cx)
                            }
                            QuickLauncherCallback::SendToDevice(id) => app.start_send(Some(id), cx),
                        });
                    });
                }
            }
        })
        .detach();
    });
}

fn open_quick_launcher_window(
    engine: Arc<Engine>,
    tokio: TokioHandle,
    callback_tx: tokio::sync::mpsc::UnboundedSender<QuickLauncherCallback>,
    icon_cache: Arc<UiIconCache>,
    ql_slot: Arc<Mutex<Option<AnyWindowHandle>>>,
    devices: Vec<drydock_core::QuickLaunchItem>,
    cx: &mut App,
) {
    let width = px(660.0);
    let height = px(440.0);

    let bounds = if let Some(display) = cx.primary_display() {
        let db = display.bounds();
        let x = db.origin.x + (db.size.width - width) * 0.5;
        let y = db.origin.y + (db.size.height * 0.18);
        Bounds {
            origin: Point { x, y },
            size: Size { width, height },
        }
    } else {
        Bounds::centered(None, Size { width, height }, cx)
    };

    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: true,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        ..WindowOptions::default()
    };

    gpui_kit::open_window(options, cx, move |window, cx| {
        if let Ok(mut slot) = ql_slot.lock() {
            *slot = Some(window.window_handle());
        }
        let hwnd = extract_window_hwnd(window);
        show_and_focus_hwnd(hwnd);
        window.activate_window();
        cx.new(|cx| QuickLauncherView::new(engine, tokio, callback_tx, icon_cache, devices, window, cx))
    })
    .detach_and_log_err(cx);
}
