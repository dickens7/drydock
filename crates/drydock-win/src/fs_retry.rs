use std::io;
use std::path::Path;
use std::time::Duration;

/// Renames `from` to `to`, retrying briefly on Windows when antivirus real-time scanners
/// (e.g. Windows Defender) momentarily hold a handle on freshly written `.exe` / `.part` files
/// and cause `ERROR_ACCESS_DENIED` (5) or `ERROR_SHARING_VIOLATION` (32).
pub fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    const DELAYS_MS: &[u64] = &[50, 100, 150, 250, 400, 600, 800, 1000];

    let mut last_err = match std::fs::rename(from, to) {
        Ok(()) => return Ok(()),
        Err(e) => e,
    };

    if !is_transient_windows_lock(&last_err) {
        return Err(last_err);
    }

    for &delay_ms in DELAYS_MS {
        std::thread::sleep(Duration::from_millis(delay_ms));
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) => {
                if !is_transient_windows_lock(&e) {
                    return Err(e);
                }
                last_err = e;
            }
        }
    }

    Err(last_err)
}

fn is_transient_windows_lock(err: &io::Error) -> bool {
    if cfg!(windows) {
        matches!(err.raw_os_error(), Some(5 | 32 | 33)) || err.kind() == io::ErrorKind::PermissionDenied
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renames_file_successfully() {
        let dir = std::env::temp_dir().join(format!("drydock-rename-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let a = dir.join("a.part");
        let b = dir.join("b.bin");
        let _ = std::fs::remove_file(&b);
        std::fs::write(&a, b"hello").unwrap();
        rename_with_retry(&a, &b).unwrap();
        assert!(b.is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
