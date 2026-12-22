use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use crate::error::WinError;

/// RAII handle holding a downloaded installer/binary open with read-only sharing on Windows
/// (`FILE_SHARE_READ`), preventing modification, renaming, or deletion between SHA-256
/// verification and execution (eliminating TOCTOU tampering).
#[derive(Debug)]
pub struct HeldFile {
    path: PathBuf,
    sha256: String,
    _file: File,
}

impl HeldFile {
    /// Opens `path` with non-modifiable sharing (on Windows: `FILE_SHARE_READ`),
    /// hashes the entire file through the held handle, and verifies it matches `expected_sha256`.
    pub fn open_and_verify(path: &Path, expected_sha256: &str) -> Result<Self, WinError> {
        let mut opts = OpenOptions::new();
        opts.read(true);

        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_SHARE_READ = 0x0000_0001: allows installers (NSIS/msiexec/helper) to read
            // the file while forbidding write, rename, or delete from any other process.
            opts.share_mode(0x0000_0001);
        }

        let mut file = opts.open(path)?;
        file.seek(SeekFrom::Start(0))?;

        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let actual = hex::encode(hasher.finalize());
        if !actual.eq_ignore_ascii_case(expected_sha256.trim()) {
            return Err(WinError::HeldChecksumMismatch {
                path: path.display().to_string(),
                expected: expected_sha256.trim().to_ascii_lowercase(),
                actual,
            });
        }

        Ok(Self {
            path: path.to_path_buf(),
            sha256: actual,
            _file: file,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_and_verifies_file_sha256() {
        let dir = std::env::temp_dir().join(format!("drydock-held-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file_path = dir.join("installer.exe");
        std::fs::write(&file_path, b"unity-installer-payload").unwrap();

        let expected = hex::encode(Sha256::digest(b"unity-installer-payload"));
        let held = HeldFile::open_and_verify(&file_path, &expected).unwrap();
        assert_eq!(held.sha256(), expected);

        let err = HeldFile::open_and_verify(&file_path, &"0".repeat(64)).unwrap_err();
        assert!(matches!(err, WinError::HeldChecksumMismatch { .. }));

        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
