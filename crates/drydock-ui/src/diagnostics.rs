//! Local, bounded session logs. No upload, environment dump, tokens or command lines.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

struct LogFile {
    file: File,
    bytes: u64,
}
#[derive(Clone)]
struct LogWriter(Arc<Mutex<LogFile>>);
impl Write for LogWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut state = self.0.lock().unwrap_or_else(|error| error.into_inner());
        if state.bytes < 16 * 1024 * 1024 {
            state.file.write_all(bytes)?;
            state.bytes += bytes.len() as u64;
            state.file.flush()?;
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .file
            .flush()
    }
}

pub fn init(data_dir: &Path) -> Option<PathBuf> {
    let directory = data_dir.join("logs");
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let path = directory.join(format!("drydock-{stamp}-{}.log", std::process::id()));
    let file = fs::create_dir_all(&directory)
        .and_then(|_| OpenOptions::new().create_new(true).write(true).open(&path));
    let filter = || {
        tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"))
    };
    let result = match file {
        Ok(file) => {
            let writer = LogWriter(Arc::new(Mutex::new(LogFile { file, bytes: 0 })));
            let _ = tracing_subscriber::fmt()
                .with_ansi(false)
                .with_thread_ids(true)
                .with_env_filter(filter())
                .with_writer(move || writer.clone())
                .try_init();
            // Only prune our own old session logs. Do not delete panic reports.
            let mut previous: Vec<_> = fs::read_dir(&directory)
                .into_iter()
                .flatten()
                .flatten()
                .map(|entry| entry.path())
                .filter(|item| {
                    item != &path
                        && item.file_name().is_some_and(|name| {
                            let name = name.to_string_lossy();
                            name.starts_with("drydock-") && name.ends_with(".log")
                        })
                })
                .collect();
            previous.sort();
            let remove_count = previous.len().saturating_sub(19);
            for old in previous.into_iter().take(remove_count) {
                let _ = fs::remove_file(old);
            }
            Some(path.clone())
        }
        Err(error) => {
            eprintln!("Cannot create diagnostic log {}: {error}", path.display());
            let _ = tracing_subscriber::fmt().with_env_filter(filter()).try_init();
            None
        }
    };
    if result.is_some() {
        let panic_path = directory.join(format!("panic-{stamp}-{}.log", std::process::id()));
        let previous_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // Separate handle avoids a poisoned/locked tracing writer during panic.
            if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&panic_path) {
                let _ = writeln!(
                    file,
                    "Drydock {} / {}\n{info}\n{}",
                    env!("CARGO_PKG_VERSION"),
                    crate::design::EDITION,
                    std::backtrace::Backtrace::force_capture()
                );
                let _ = file.sync_all();
            }
            previous_hook(info);
        }));
    }
    tracing::info!(version = env!("CARGO_PKG_VERSION"), edition = crate::design::EDITION,
        executable = ?std::env::current_exe().ok(), data = %data_dir.display(), log = ?result, "Drydock session started");
    result
}

pub fn fatal(context: &str, error: &dyn std::fmt::Display, log: Option<&Path>, preview: bool) {
    let message = format!(
        "{context}\n\n{error}\n\n日志：{}\n\n原配置与已安装应用没有被重置。",
        log.map_or_else(
            || "无法创建日志，请检查数据目录权限".into(),
            |p| p.display().to_string()
        )
    );
    tracing::error!(context, %error, "startup failed");
    eprintln!("{message}");
    if !preview {
        drydock_win::dialogs::show_error_dialog(&message);
    }
}
