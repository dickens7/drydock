use std::path::{Path, PathBuf};

use tokio::sync::oneshot;

/// Runs a native OS folder picker dialog on a freshly spawned dedicated OS thread so that
/// on Windows COM always initializes cleanly as STA and never runs a nested Win32 modal loop
/// inside GPUI's foreground UI thread (preventing re-entrant `WndProc` / `RefCell` panics).
pub fn pick_folder_async(
    title: impl Into<String>,
    initial_dir: Option<PathBuf>,
) -> oneshot::Receiver<Option<PathBuf>> {
    let title = title.into();
    let (tx, rx) = oneshot::channel();
    let _ = std::thread::Builder::new()
        .name("drydock-folder-dialog".into())
        .spawn(move || {
            let result = pick_folder_on_clean_thread(&title, initial_dir.as_deref());
            let _ = tx.send(result);
        });
    rx
}

/// Runs a native OS single-file picker dialog on a freshly spawned dedicated OS thread.
pub fn pick_file_async(
    title: impl Into<String>,
    filter_name: impl Into<String>,
    extensions: &'static [&'static str],
    initial_dir: Option<PathBuf>,
) -> oneshot::Receiver<Option<PathBuf>> {
    let title = title.into();
    let filter_name = filter_name.into();
    let (tx, rx) = oneshot::channel();
    let _ = std::thread::Builder::new()
        .name("drydock-file-dialog".into())
        .spawn(move || {
            let result = pick_file_on_clean_thread(&title, &filter_name, extensions, initial_dir.as_deref());
            let _ = tx.send(result);
        });
    rx
}

/// Blocking convenience wrapper (still executes inside a dedicated STA thread).
pub fn pick_folder(title: &str, initial_dir: Option<&Path>) -> Option<PathBuf> {
    let rx = pick_folder_async(title, initial_dir.map(Path::to_path_buf));
    rx.blocking_recv().ok().flatten()
}

/// Blocking convenience wrapper (still executes inside a dedicated STA thread).
pub fn pick_file(
    title: &str,
    filter_name: &str,
    extensions: &[&str],
    initial_dir: Option<&Path>,
) -> Option<PathBuf> {
    let title = title.to_owned();
    let filter_name = filter_name.to_owned();
    let exts: Vec<String> = extensions.iter().map(|s| (*s).to_owned()).collect();
    let initial = initial_dir.map(Path::to_path_buf);
    let (tx, rx) = oneshot::channel();
    let _ = std::thread::Builder::new()
        .name("drydock-file-dialog-sync".into())
        .spawn(move || {
            let ext_refs: Vec<&str> = exts.iter().map(String::as_str).collect();
            let result = pick_file_on_clean_thread(&title, &filter_name, &ext_refs, initial.as_deref());
            let _ = tx.send(result);
        });
    rx.blocking_recv().ok().flatten()
}

fn pick_folder_on_clean_thread(title: &str, initial_dir: Option<&Path>) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let mut dlg = rfd::FileDialog::new().set_title(title);
        if let Some(dir) = initial_dir
            && dir.is_dir()
        {
            dlg = dlg.set_directory(dir);
        }
        dlg.pick_folder()
    }
    #[cfg(not(windows))]
    {
        let _ = (title, initial_dir);
        None
    }
}

fn pick_file_on_clean_thread(
    title: &str,
    filter_name: &str,
    extensions: &[&str],
    initial_dir: Option<&Path>,
) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        let mut dlg = rfd::FileDialog::new().set_title(title);
        if !extensions.is_empty() {
            dlg = dlg.add_filter(filter_name, extensions);
        }
        if let Some(dir) = initial_dir
            && dir.is_dir()
        {
            dlg = dlg.set_directory(dir);
        }
        dlg.pick_file()
    }
    #[cfg(not(windows))]
    {
        let _ = (title, filter_name, extensions, initial_dir);
        None
    }
}

/// Native startup error notice even when the release executable has no console.
#[cfg(windows)]
pub fn show_error_dialog(message: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::{PCWSTR, w};
    let text: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
    // SAFETY: text is NUL-terminated and lives until the modal call returns.
    #[allow(unsafe_code)]
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            w!("Drydock - startup error"),
            MB_OK | MB_ICONERROR,
        );
    }
}
#[cfg(not(windows))]
pub fn show_error_dialog(message: &str) {
    eprintln!("{message}");
}
