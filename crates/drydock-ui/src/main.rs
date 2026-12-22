#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod app;
mod format;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use clap::Parser;
use drydock_core::{Engine, PathLayout};
use drydock_win::{SingleInstanceGuard, cleanup_old_binaries};
use gpui_kit::TaskExt;
use gpui_kit::assets::Assets;
use gpui_kit::component::TitleBar;
use gpui_kit::{AppContext, Bounds, Size, WindowBounds, px};

use crate::app::DrydockApp;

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

    /// Internal self-update flag: remove leftover `.old` binaries from previous version
    #[arg(long, hide = true)]
    cleanup_old: bool,

    /// Internal self-update flag: previous process PID to wait for before cleanup
    #[arg(long, hide = true)]
    wait_pid: Option<u32>,
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let cli = Cli::parse();

    if cli.cleanup_old {
        cleanup_old_binaries(cli.wait_pid);
    }

    let single_guard = match SingleInstanceGuard::acquire() {
        Ok(Some(guard)) => Arc::new(Mutex::new(Some(guard))),
        Ok(None) => {
            tracing::info!("another Drydock instance is already running; exiting");
            return;
        }
        Err(e) => {
            tracing::warn!("single-instance guard unavailable: {e}");
            Arc::new(Mutex::new(None))
        }
    };

    let layout = match PathLayout::detect(cli.portable, cli.root) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("failed to initialize Drydock path layout: {e}");
            return;
        }
    };

    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("failed to start tokio runtime: {e}");
            return;
        }
    };

    let engine = match Engine::open(layout) {
        Ok(eng) => eng,
        Err(e) => {
            eprintln!("failed to initialize Drydock engine: {e}");
            return;
        }
    };

    let tokio_handle = runtime.handle().clone();

    gpui_kit::application().with_assets(Assets).run(move |cx| {
        gpui_kit::init(cx);

        let mut options = TitleBar::window_options();
        options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
            None,
            Size {
                width: px(1080.0),
                height: px(720.0),
            },
            cx,
        )));

        let eng = Arc::clone(&engine);
        let handle = tokio_handle.clone();
        let guard = Arc::clone(&single_guard);

        gpui_kit::open_window(options, cx, move |window, cx| {
            cx.new(|cx| DrydockApp::new(eng, handle, guard, window, cx))
        })
        .detach_and_log_err(cx);
    });

    drop(runtime);
}
