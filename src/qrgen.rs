//! QR code encoding, Wi-Fi payload formatting, and native Windows image export
//! (clipboard CF_DIB bitmap copy, clipboard text paste, and native Save PNG dialog).

use eframe::egui::ColorImage;
use rxing::qrcode::QRCodeWriter;
use rxing::{BarcodeFormat, EncodeHints, Writer};

/// Standard ISO/IEC 18004 QR quiet zone (4 modules on every side).
pub const QUIET_ZONE_MODULES: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QrPreset {
    TextUrl,
    Wifi,
}

impl QrPreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::TextUrl => "Text / URL",
            Self::Wifi => "Wi-Fi",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WifiSecurity {
    Wpa,
    Wep,
    Open,
}

impl WifiSecurity {
    pub fn label(self) -> &'static str {
        match self {
            Self::Wpa => "WPA/WPA2",
            Self::Wep => "WEP",
            Self::Open => "Open",
        }
    }

    pub fn token(self) -> &'static str {
        match self {
            Self::Wpa => "WPA",
            Self::Wep => "WEP",
            Self::Open => "nopass",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Wpa => Self::Wep,
            Self::Wep => Self::Open,
            Self::Open => Self::Wpa,
        }
    }
}

/// Pure module-level QR representation (exact 1 bit per module, plus guaranteed quiet zone).
#[derive(Debug, Clone)]
pub struct GeneratedQr {
    /// Matrix width/height in raw QR modules (excluding quiet zone).
    pub matrix_size: usize,
    /// Row-major `matrix_size * matrix_size` booleans (`true` = dark module).
    pub modules: Vec<bool>,
}

impl GeneratedQr {
    /// Total side length in modules including the 4-module quiet zone on each side.
    pub fn total_modules(&self) -> usize {
        self.matrix_size + QUIET_ZONE_MODULES * 2
    }

    /// Render a crisp 1-pixel-per-module `ColorImage` (with 4-module white quiet zone)
    /// for integer nearest-neighbor display in `egui` (`TextureOptions::NEAREST`).
    pub fn to_preview_color_image(&self) -> ColorImage {
        let total = self.total_modules();
        let mut rgba = vec![255u8; total * total * 4];
        for my in 0..self.matrix_size {
            for mx in 0..self.matrix_size {
                if self.modules[my * self.matrix_size + mx] {
                    let x = mx + QUIET_ZONE_MODULES;
                    let y = my + QUIET_ZONE_MODULES;
                    let i = (y * total + x) * 4;
                    rgba[i] = 0;
                    rgba[i + 1] = 0;
                    rgba[i + 2] = 0;
                    rgba[i + 3] = 255;
                }
            }
        }
        ColorImage::from_rgba_unmultiplied([total, total], &rgba)
    }

    /// Render an integer-scaled high-resolution RGBA buffer (>= `min_size_px` on each side)
    /// with razor-sharp module edges and a pure `#FFFFFF` 4-module quiet zone.
    pub fn render_rgba(&self, min_size_px: u32) -> (u32, u32, Vec<u8>) {
        let total = self.total_modules();
        let scale = ((min_size_px as usize + total - 1) / total).max(1);
        let side = total * scale;
        let mut rgba = vec![255u8; side * side * 4];

        for my in 0..self.matrix_size {
            for mx in 0..self.matrix_size {
                if !self.modules[my * self.matrix_size + mx] {
                    continue;
                }
                let x0 = (mx + QUIET_ZONE_MODULES) * scale;
                let y0 = (my + QUIET_ZONE_MODULES) * scale;
                for dy in 0..scale {
                    let row_start = ((y0 + dy) * side + x0) * 4;
                    for dx in 0..scale {
                        let i = row_start + dx * 4;
                        rgba[i] = 0;
                        rgba[i + 1] = 0;
                        rgba[i + 2] = 0;
                        rgba[i + 3] = 255;
                    }
                }
            }
        }
        (side as u32, side as u32, rgba)
    }
}

/// Format a standards-compliant `WIFI:` QR payload with proper backslash escaping.
pub fn format_wifi_payload(
    ssid: &str,
    password: &str,
    security: WifiSecurity,
    hidden: bool,
) -> String {
    let ssid_trim = ssid.trim();
    if ssid_trim.is_empty() {
        return String::new();
    }
    let esc_ssid = escape_wifi_field(ssid_trim);
    let mut out = format!("WIFI:T:{};S:{};", security.token(), esc_ssid);
    if security != WifiSecurity::Open && !password.is_empty() {
        out.push_str(&format!("P:{};", escape_wifi_field(password)));
    }
    if hidden {
        out.push_str("H:true;");
    }
    out.push(';');
    out
}

fn escape_wifi_field(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '\\' | ';' | ',' | ':' | '"') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Encode UTF-8 text into a crisp module-level QR code (EC level M, 4-module quiet zone).
pub fn encode_qr(payload: &str) -> Result<GeneratedQr, String> {
    if payload.is_empty() {
        return Err("Enter text to generate a QR code".to_string());
    }
    // Version 40 at EC M holds at most 2,331 UTF-8 bytes.
    if payload.len() > 2331 {
        return Err(format!(
            "Text is too long for a QR code ({} / 2331 bytes max)",
            payload.len()
        ));
    }

    let mut hints = EncodeHints::default();
    hints.ErrorCorrection = Some("M".to_string());
    hints.CharacterSet = Some("UTF-8".to_string());
    hints.Margin = Some("0".to_string());

    let writer = QRCodeWriter;
    let matrix = writer
        .encode_with_hints(payload, &BarcodeFormat::QR_CODE, 0, 0, &hints)
        .map_err(|e| format!("QR encoding failed: {e}"))?;

    let w = matrix.getWidth() as usize;
    let h = matrix.getHeight() as usize;
    if w == 0 || h == 0 || w != h {
        return Err("Unexpected QR matrix dimensions".to_string());
    }

    let mut modules = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            modules[y * w + x] = matrix.get(x as u32, y as u32);
        }
    }

    Ok(GeneratedQr {
        matrix_size: w,
        modules,
    })
}

/// Save a high-resolution (>= 512 px) crisp PNG file to `path`.
pub fn save_qr_png(qr: &GeneratedQr, path: &std::path::Path) -> Result<(), String> {
    let (w, h, rgba) = qr.render_rgba(512);
    let img = image::RgbaImage::from_raw(w, h, rgba)
        .ok_or_else(|| "Failed to construct PNG buffer".to_string())?;
    img.save(path).map_err(|e| format!("Save failed: {e}"))
}

#[cfg(windows)]
mod win {
    use super::{GeneratedQr, save_qr_png};
    use std::ffi::OsString;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStringExt;
    use std::path::PathBuf;
    use std::ptr::{copy_nonoverlapping, null_mut};

    use windows_sys::Win32::Foundation::{GlobalFree, HWND};
    use windows_sys::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFOHEADER};
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock,
    };
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetSaveFileNameW, OFN_NOCHANGEDIR, OFN_OVERWRITEPROMPT, OFN_PATHMUSTEXIST, OPENFILENAMEW,
    };

    const CF_DIB: u32 = 8;
    const CF_UNICODETEXT: u32 = 13;

    /// Copy a crisp >= 512px QR bitmap (`CF_DIB`) directly to the Windows clipboard.
    pub fn copy_qr_image_to_clipboard(qr: &GeneratedQr) -> Result<(), String> {
        let (w, h, rgba) = qr.render_rgba(512);
        let width = w as usize;
        let height = h as usize;
        let header_size = size_of::<BITMAPINFOHEADER>();
        let pixel_bytes = width * height * 4;
        let total_bytes = header_size + pixel_bytes;

        let bmi = BITMAPINFOHEADER {
            biSize: header_size as u32,
            biWidth: w as i32,
            // Positive biHeight = bottom-up DIB (most universally compatible for CF_DIB paste).
            biHeight: h as i32,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: pixel_bytes as u32,
            biXPelsPerMeter: 3780,
            biYPelsPerMeter: 3780,
            biClrUsed: 0,
            biClrImportant: 0,
        };

        unsafe {
            let hmem = GlobalAlloc(GMEM_MOVEABLE, total_bytes);
            if hmem.is_null() {
                return Err("Clipboard allocation failed".to_string());
            }
            let ptr = GlobalLock(hmem) as *mut u8;
            if ptr.is_null() {
                GlobalFree(hmem);
                return Err("Clipboard memory lock failed".to_string());
            }

            copy_nonoverlapping(&bmi as *const BITMAPINFOHEADER as *const u8, ptr, header_size);

            // Convert top-down RGBA into bottom-up BGRA for CF_DIB.
            let dst_pixels = std::slice::from_raw_parts_mut(ptr.add(header_size), pixel_bytes);
            for y in 0..height {
                let src_row = (height - 1 - y) * width * 4;
                let dst_row = y * width * 4;
                for x in 0..width {
                    let s = src_row + x * 4;
                    let d = dst_row + x * 4;
                    dst_pixels[d] = rgba[s + 2]; // B
                    dst_pixels[d + 1] = rgba[s + 1]; // G
                    dst_pixels[d + 2] = rgba[s]; // R
                    dst_pixels[d + 3] = 255; // A
                }
            }
            GlobalUnlock(hmem);

            if OpenClipboard(null_mut()) == 0 {
                GlobalFree(hmem);
                return Err("Could not open Windows clipboard".to_string());
            }
            EmptyClipboard();
            let set_ok = SetClipboardData(CF_DIB, hmem);
            CloseClipboard();
            if set_ok.is_null() {
                GlobalFree(hmem);
                return Err("Could not write bitmap to clipboard".to_string());
            }
            Ok(())
        }
    }

    /// Read plain Unicode text (`CF_UNICODETEXT`) from the Windows clipboard for 1-click Paste.
    pub fn read_clipboard_text() -> Option<String> {
        unsafe {
            if OpenClipboard(null_mut()) == 0 {
                return None;
            }
            let handle = GetClipboardData(CF_UNICODETEXT);
            let result = if handle.is_null() {
                None
            } else {
                let ptr = GlobalLock(handle) as *const u16;
                if ptr.is_null() {
                    None
                } else {
                    let mut len = 0usize;
                    while *ptr.add(len) != 0 && len < 65_536 {
                        len += 1;
                    }
                    let slice = std::slice::from_raw_parts(ptr, len);
                    let text = String::from_utf16_lossy(slice);
                    GlobalUnlock(handle);
                    Some(text)
                }
            };
            CloseClipboard();
            result
        }
    }

    /// Show native Windows Save dialog and write a crisp high-res PNG.
    /// Returns `Ok(None)` if the user cancels the dialog.
    pub fn save_qr_png_with_dialog(
        qr: &GeneratedQr,
        owner_hwnd: isize,
    ) -> Result<Option<PathBuf>, String> {
        let mut file_buf = vec![0u16; 1024];
        let default_name: Vec<u16> = "myqr.png".encode_utf16().collect();
        file_buf[..default_name.len()].copy_from_slice(&default_name);

        let filter: Vec<u16> = "PNG Image (*.png)\0*.png\0All Files (*.*)\0*.*\0\0"
            .encode_utf16()
            .collect();
        let def_ext: Vec<u16> = "png\0".encode_utf16().collect();
        let title: Vec<u16> = "Save QR Code PNG\0".encode_utf16().collect();

        let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
        ofn.lStructSize = size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = owner_hwnd as HWND;
        ofn.lpstrFilter = filter.as_ptr();
        ofn.nFilterIndex = 1;
        ofn.lpstrFile = file_buf.as_mut_ptr();
        ofn.nMaxFile = file_buf.len() as u32;
        ofn.lpstrTitle = title.as_ptr();
        ofn.lpstrDefExt = def_ext.as_ptr();
        ofn.Flags = OFN_OVERWRITEPROMPT | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;

        let accepted = unsafe { GetSaveFileNameW(&mut ofn) != 0 };
        if !accepted {
            return Ok(None);
        }

        let end = file_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(file_buf.len());
        let path = PathBuf::from(OsString::from_wide(&file_buf[..end]));
        save_qr_png(qr, &path)?;
        Ok(Some(path))
    }
}

#[cfg(not(windows))]
mod win {
    use super::GeneratedQr;
    use std::path::PathBuf;

    pub fn copy_qr_image_to_clipboard(_qr: &GeneratedQr) -> Result<(), String> {
        Err("Clipboard image copy is currently implemented for Windows".to_string())
    }

    pub fn read_clipboard_text() -> Option<String> {
        None
    }

    pub fn save_qr_png_with_dialog(
        _qr: &GeneratedQr,
        _owner_hwnd: isize,
    ) -> Result<Option<PathBuf>, String> {
        Err("Save dialog is currently implemented for Windows".to_string())
    }
}

pub use win::{copy_qr_image_to_clipboard, read_clipboard_text, save_qr_png_with_dialog};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decoder::{BarcodeDecoder, ScanMode};
    use crate::meaning::{MeaningCategory, interpret_barcode};

    #[test]
    fn encodes_and_roundtrips_text_qr() {
        let payload = "https://github.com/Kalisala/myqr";
        let qr = encode_qr(payload).expect("encode QR");
        assert!(qr.matrix_size >= 21);

        // Render high-res RGBA -> grayscale luma and decode back with our own decoder!
        let (w, h, rgba) = qr.render_rgba(256);
        assert!(w >= 256 && w == h);
        let luma: Vec<u8> = rgba.chunks_exact(4).map(|p| p[0]).collect();

        let mut dec = BarcodeDecoder::new(ScanMode::Only2D);
        let decoded = dec.decode_fast(&luma, w, h, ScanMode::Only2D);
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].raw_text, payload);
        assert_eq!(decoded[0].meaning.category, MeaningCategory::WebsiteUrl);
    }

    #[test]
    fn formats_and_roundtrips_wifi_qr() {
        let wifi = format_wifi_payload("Coffee;Shop", "pass:123\\4", WifiSecurity::Wpa, true);
        assert_eq!(wifi, "WIFI:T:WPA;S:Coffee\\;Shop;P:pass\\:123\\\\4;H:true;;");

        let meaning = interpret_barcode(BarcodeFormat::QR_CODE, &wifi);
        assert_eq!(meaning.category, MeaningCategory::WifiNetwork);
        assert!(meaning.headline.contains("Coffee;Shop"));
        assert!(
            meaning
                .fields
                .iter()
                .any(|f| f.label == "Password" && f.value == "pass:123\\4")
        );

        let qr = encode_qr(&wifi).expect("encode Wi-Fi QR");
        let (w, h, rgba) = qr.render_rgba(256);
        let luma: Vec<u8> = rgba.chunks_exact(4).map(|p| p[0]).collect();
        let mut dec = BarcodeDecoder::new(ScanMode::Only2D);
        let decoded = dec.decode_fast(&luma, w, h, ScanMode::Only2D);
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].raw_text, wifi);
    }

    #[test]
    fn rejects_oversized_qr_gracefully() {
        let huge = "A".repeat(3000);
        let err = encode_qr(&huge).unwrap_err();
        assert!(err.contains("too long"));
    }
}
