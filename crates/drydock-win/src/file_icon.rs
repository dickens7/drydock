use std::path::{Path, PathBuf};

/// Extracts the native Windows application/shortcut icon (`.exe`, `.lnk`, `.ico`, etc.)
/// via the Shell Icon Cache (`SHGetFileInfoW`) and encodes it as a 32-bit RGBA PNG.
///
/// Returns `None` on non-Windows platforms or if the file has no extractable icon.
pub fn extract_file_icon_png(path: &Path) -> Option<Vec<u8>> {
    #[cfg(windows)]
    {
        imp::extract_single(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

/// Asynchronously extracts native icons for a batch of `.exe` / `.lnk` paths on a dedicated
/// clean STA COM thread so GPUI's UI thread and Tokio workers never touch Shell COM or GDI.
pub async fn extract_file_icons_batch(paths: Vec<PathBuf>) -> Vec<(PathBuf, Option<Vec<u8>>)> {
    if paths.is_empty() {
        return Vec::new();
    }
    #[cfg(windows)]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let spawn_res = std::thread::Builder::new()
            .name("drydock-icon-extractor".to_owned())
            .spawn(move || {
                let out = imp::extract_batch_on_current_thread(paths);
                let _ = tx.send(out);
            });
        if spawn_res.is_err() {
            return Vec::new();
        }
        rx.await.unwrap_or_default()
    }
    #[cfg(not(windows))]
    {
        paths.into_iter().map(|p| (p, None)).collect()
    }
}

/// Converts top-down 32-bit GDI `BGRA` pixels (and an optional 1-bit-expanded `BGRA` AND-mask
/// for legacy icons whose color bitmap lacks an alpha channel) into straight `RGBA8` pixels.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn bgra_and_mask_to_rgba(color_bgra: &[u8], mask_bgra: Option<&[u8]>) -> Vec<u8> {
    let color_px = color_bgra.as_chunks::<4>().0;
    let has_alpha = color_px.iter().any(|px| px[3] != 0);
    let mut rgba = Vec::with_capacity(color_bgra.len());

    if has_alpha {
        for &[b, g, r, a] in color_px {
            rgba.extend_from_slice(&[r, g, b, a]);
        }
    } else {
        let mask_px = mask_bgra.map(|m| m.as_chunks::<4>().0);
        for (idx, &[b, g, r, _]) in color_px.iter().enumerate() {
            let transparent = mask_px
                .and_then(|m| m.get(idx))
                .is_some_and(|&[mb, mg, mr, _]| mb != 0 || mg != 0 || mr != 0);
            if transparent {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
            } else {
                rgba.extend_from_slice(&[r, g, b, 255]);
            }
        }
    }
    rgba
}

/// Encodes straight `RGBA8` pixels (`width * height * 4` bytes) into an in-memory PNG buffer.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn encode_rgba_to_png(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
    if width == 0 || height == 0 || rgba.len() != expected {
        return None;
    }

    let mut buf = Vec::with_capacity(expected / 2 + 128);
    {
        let mut encoder = png::Encoder::new(&mut buf, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(rgba).ok()?;
    }
    Some(buf)
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use std::mem::size_of;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, GetDIBits, GetObjectW, HBITMAP, HDC, HGDIOBJ,
    };
    use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_NORMAL;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO};
    use windows::core::PCWSTR;

    use super::{bgra_and_mask_to_rgba, encode_rgba_to_png};

    struct ComGuard {
        should_uninit: bool,
    }

    impl ComGuard {
        fn init_sta() -> Self {
            // SAFETY: Initializes STA COM on the current thread so Shell Link (`.lnk`) icon
            // handlers resolve shortcut icons reliably; `is_ok()` covers `S_OK` and `S_FALSE`
            // (both of which require a matching `CoUninitialize`), while `RPC_E_CHANGED_MODE`
            // leaves COM usable without uninitializing.
            let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            Self {
                should_uninit: hr.is_ok(),
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.should_uninit {
                // SAFETY: Paired with a successful `CoInitializeEx` on the same thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    struct IconGuard(HICON);

    impl Drop for IconGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` was returned by `SHGetFileInfoW(..., SHGFI_ICON)` and is owned by caller.
                let _ = unsafe { DestroyIcon(self.0) };
            }
        }
    }

    struct BitmapGuard(HBITMAP);

    impl Drop for BitmapGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `GetIconInfo` allocates fresh `HBITMAP` copies owned by caller.
                let _ = unsafe { DeleteObject(HGDIOBJ(self.0.0)) };
            }
        }
    }

    struct DcGuard(HDC);

    impl Drop for DcGuard {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                // SAFETY: `self.0` was created by `CreateCompatibleDC`.
                let _ = unsafe { DeleteDC(self.0) };
            }
        }
    }

    pub(super) fn extract_single(path: &Path) -> Option<Vec<u8>> {
        let _com = ComGuard::init_sta();
        extract_with_active_com(path)
    }

    pub(super) fn extract_batch_on_current_thread(paths: Vec<PathBuf>) -> Vec<(PathBuf, Option<Vec<u8>>)> {
        let _com = ComGuard::init_sta();
        paths
            .into_iter()
            .map(|p| {
                let png = extract_with_active_com(&p);
                (p, png)
            })
            .collect()
    }

    fn extract_with_active_com(path: &Path) -> Option<Vec<u8>> {
        if !path.exists() {
            return None;
        }

        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let mut shfi = SHFILEINFOW::default();

        // SAFETY: `wide` is null-terminated UTF-16 and `shfi` points to a valid `SHFILEINFOW`.
        let res = unsafe {
            SHGetFileInfoW(
                PCWSTR(wide.as_ptr()),
                FILE_ATTRIBUTE_NORMAL,
                Some(&mut shfi),
                size_of::<SHFILEINFOW>() as u32,
                SHGFI_ICON | SHGFI_LARGEICON,
            )
        };
        if res == 0 || shfi.hIcon.is_invalid() {
            return None;
        }
        let icon_guard = IconGuard(shfi.hIcon);

        let mut icon_info = ICONINFO::default();
        // SAFETY: `icon_guard.0` is a valid `HICON` and `icon_info` is writable.
        unsafe { GetIconInfo(icon_guard.0, &mut icon_info).ok()? };
        let color_guard = BitmapGuard(icon_info.hbmColor);
        let mask_guard = BitmapGuard(icon_info.hbmMask);

        if color_guard.0.is_invalid() {
            return None;
        }

        let mut bmp = BITMAP::default();
        // SAFETY: Reads `BITMAP` header metadata for `color_guard.0`.
        let got_obj = unsafe {
            GetObjectW(
                HGDIOBJ(color_guard.0.0),
                size_of::<BITMAP>() as i32,
                Some((&mut bmp as *mut BITMAP).cast()),
            )
        };
        if got_obj == 0 {
            return None;
        }

        let width = u32::try_from(bmp.bmWidth).ok()?;
        let height = bmp.bmHeight.unsigned_abs();
        if width == 0 || height == 0 || width > 512 || height > 512 {
            return None;
        }

        // SAFETY: Creates an in-memory compatible device context for `GetDIBits`.
        let dc_guard = DcGuard(unsafe { CreateCompatibleDC(None) });
        if dc_guard.0.is_invalid() {
            return None;
        }

        let color_bgra = read_top_down_bgra(dc_guard.0, color_guard.0, width, height)?;
        let has_alpha = color_bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 0);
        let mask_bgra = if !has_alpha && !mask_guard.0.is_invalid() {
            read_top_down_bgra(dc_guard.0, mask_guard.0, width, height)
        } else {
            None
        };

        let rgba = bgra_and_mask_to_rgba(&color_bgra, mask_bgra.as_deref());
        encode_rgba_to_png(width, height, &rgba)
    }

    fn read_top_down_bgra(hdc: HDC, hbmp: HBITMAP, width: u32, height: u32) -> Option<Vec<u8>> {
        let byte_len = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        let mut pixels = vec![0u8; byte_len];
        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                // Negative height requests top-down scanline order (row 0 = top).
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        // SAFETY: `pixels` has exact capacity `width * height * 4` for 32-bpp top-down RGB DIB output.
        let lines = unsafe {
            GetDIBits(
                hdc,
                hbmp,
                0,
                height,
                Some(pixels.as_mut_ptr().cast()),
                &mut bmi,
                DIB_RGB_COLORS,
            )
        };
        if lines == 0 {
            return None;
        }
        Some(pixels)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_32bit_argb_and_legacy_masked_bgra_to_rgba_png() {
        // Case 1: modern 32-bit BGRA icon with per-pixel alpha
        let bgra_alpha = [
            10u8, 20, 30, 128, // B=10, G=20, R=30, A=128
            40, 50, 60, 0, // transparent pixel
        ];
        let rgba1 = bgra_and_mask_to_rgba(&bgra_alpha, None);
        assert_eq!(rgba1, vec![30, 20, 10, 128, 60, 50, 40, 0]);

        // Case 2: legacy 24-bit icon (all alpha bytes 0) + 1-bit AND-mask expanded to BGRA
        let bgra_no_alpha = [
            100u8, 150, 200, 0, // opaque pixel (mask = 0)
            0, 0, 0, 0, // transparent pixel (mask = 255)
        ];
        let mask = [
            0u8, 0, 0, 0, // 0 = opaque
            255, 255, 255, 0, // non-zero = transparent
        ];
        let rgba2 = bgra_and_mask_to_rgba(&bgra_no_alpha, Some(&mask));
        assert_eq!(rgba2, vec![200, 150, 100, 255, 0, 0, 0, 0]);

        let png = encode_rgba_to_png(2, 1, &rgba2).unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
    }
}
