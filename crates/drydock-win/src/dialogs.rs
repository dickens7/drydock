use std::path::{Path, PathBuf};

/// Opens a native OS folder picker dialog (Windows `IFileOpenDialog` via `rfd`).
pub fn pick_folder(title: &str, initial_dir: Option<&Path>) -> Option<PathBuf> {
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

/// Opens a native OS single-file picker dialog (Windows `IFileOpenDialog` via `rfd`).
pub fn pick_file(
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
