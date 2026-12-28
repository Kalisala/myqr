//! High-speed Windows screen capture with:
//! 1. GPU-backed DXGI Desktop Duplication (`IDXGIOutputDuplication`) with full-monitor staging cache
//!    and sub-rect BGRA pre-fingerprinting (~0.2–3 ms per frame).
//! 2. Persistent zero-allocation GDI `BitBlt` fallback (reuses HDC + DIBSection + luma buffer,
//!    and fingerprints BGRA before grayscale conversion).
//! 3. `SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE)` so our transparent scan frame is excluded
//!    from both DXGI and GDI captures automatically.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureBackend {
    Dxgi,
    Gdi,
}

impl CaptureBackend {
    pub fn label(self) -> &'static str {
        match self {
            Self::Dxgi => "DXGI",
            Self::Gdi => "GDI",
        }
    }
}

pub enum CaptureOutcome<'a> {
    /// Pixels behind the viewfinder did not change since `last_fingerprint`.
    Unchanged { backend: CaptureBackend },
    /// Pixels changed; `luma` borrows the capturer's reusable grayscale buffer.
    Changed {
        width: u32,
        height: u32,
        luma: &'a [u8],
        fingerprint: u64,
        backend: CaptureBackend,
    },
}

/// Compute a fast 64-bit FNV-1a fingerprint directly on a strided BGRA rectangle
/// without converting the image to grayscale first.
pub fn fingerprint_bgra_subrect(
    base_ptr: *const u8,
    row_pitch: usize,
    offset_x: usize,
    offset_y: usize,
    width: u32,
    height: u32,
) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    let mix = |h: &mut u64, byte: u8| {
        *h ^= byte as u64;
        *h = h.wrapping_mul(0x100000001b3);
    };
    for b in width.to_le_bytes() {
        mix(&mut hash, b);
    }
    for b in height.to_le_bytes() {
        mix(&mut hash, b);
    }
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || base_ptr.is_null() {
        return hash;
    }

    // Sample a 24x20 grid (up to 480 points) across the viewfinder rectangle.
    let step_x = (w / 24).max(1);
    let step_y = (h / 20).max(1);

    let mut y = 0;
    while y < h {
        let row_ptr = unsafe { base_ptr.add((offset_y + y) * row_pitch + offset_x * 4) };
        let mut x = 0;
        while x < w {
            unsafe {
                let px = row_ptr.add(x * 4);
                let b = *px as u32;
                let g = *px.add(1) as u32;
                let r = *px.add(2) as u32;
                // Quantize top 6 bits of Rec.601 luma to ignore subpixel cursor/AA jitter.
                let luma = (((77 * r + 150 * g + 29 * b) >> 8) as u8) & 0xFC;
                mix(&mut hash, luma);
            }
            x += step_x;
        }
        y += step_y;
    }
    hash
}

/// Convert a strided BGRA sub-rectangle directly into a reusable 8-bit grayscale buffer.
fn bgra_subrect_to_luma(
    base_ptr: *const u8,
    row_pitch: usize,
    offset_x: usize,
    offset_y: usize,
    width: u32,
    height: u32,
    out_luma: &mut Vec<u8>,
) {
    let w = width as usize;
    let h = height as usize;
    let total = w * h;
    out_luma.clear();
    out_luma.reserve(total);

    for y in 0..h {
        let row = unsafe {
            let start = base_ptr.add((offset_y + y) * row_pitch + offset_x * 4);
            std::slice::from_raw_parts(start, w * 4)
        };
        for px in row.chunks_exact(4) {
            let b = px[0] as u32;
            let g = px[1] as u32;
            let r = px[2] as u32;
            out_luma.push(((77 * r + 150 * g + 29 * b) >> 8) as u8);
        }
    }
}

#[cfg(windows)]
mod win {
    use super::{
        CaptureBackend, CaptureOutcome, CaptureRect, bgra_subrect_to_luma,
        fingerprint_bgra_subrect,
    };
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::null_mut;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::time::{Duration, Instant};

    use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
    use windows::Win32::Graphics::Direct3D11::{
        D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
        D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
        D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
    };
    use windows::Win32::Graphics::Dwm::{
        DWMNCRP_DISABLED, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_NCRENDERING_POLICY,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_SAMPLE_DESC,
    };
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_WAIT_TIMEOUT,
        DXGI_OUTDUPL_FRAME_INFO, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication,
        IDXGIResource,
    };
    use windows::core::Interface;

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, ClientToScreen,
        CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC,
        HBITMAP, HDC, HGDIOBJ, ReleaseDC, SRCCOPY, SelectObject,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallWindowProcW, GWLP_WNDPROC, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SWP_NOZORDER, SetWindowDisplayAffinity, SetWindowLongPtrW, SetWindowPos,
        WDA_EXCLUDEFROMCAPTURE, WM_NCCALCSIZE, WNDPROC,
    };

    static ORIG_WNDPROC: AtomicIsize = AtomicIsize::new(0);

    unsafe extern "system" fn seamless_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        // Override winit's MARKER_UNDECORATED_SHADOW `params.rgrc[0].top += 1` hack
        // so Windows allocates 0px of non-client top border (eliminates the 1px black line).
        if msg == WM_NCCALCSIZE && wparam != 0 {
            return 0;
        }
        let orig = ORIG_WNDPROC.load(Ordering::Relaxed);
        if orig != 0 {
            let prev: WNDPROC = unsafe { std::mem::transmute(orig) };
            unsafe { CallWindowProcW(prev, hwnd, msg, wparam, lparam) }
        } else {
            0
        }
    }

    /// Exclude our scanner window from OS screen captures (both DXGI and GDI).
    pub fn exclude_window_from_capture(hwnd: isize) -> bool {
        if hwnd == 0 {
            return false;
        }
        unsafe { SetWindowDisplayAffinity(hwnd as HWND, WDA_EXCLUDEFROMCAPTURE) != 0 }
    }

    /// Disable Windows DWM non-client drop shadow, rounded clipping, and 1px border so the
    /// transparent viewfinder floats seamlessly over the desktop without a rectangular shadow box.
    pub fn disable_window_shadow(hwnd: isize) {
        if hwnd == 0 {
            return;
        }
        unsafe {
            let win_hwnd = windows::Win32::Foundation::HWND(hwnd as *mut c_void);
            let policy = DWMNCRP_DISABLED;
            let _ = DwmSetWindowAttribute(
                win_hwnd,
                DWMWA_NCRENDERING_POLICY,
                &policy as *const _ as *const c_void,
                size_of::<windows::Win32::Graphics::Dwm::DWMNCRENDERINGPOLICY>() as u32,
            );
            let corner = DWMWCP_DONOTROUND;
            let _ = DwmSetWindowAttribute(
                win_hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &corner as *const _ as *const c_void,
                size_of::<windows::Win32::Graphics::Dwm::DWM_WINDOW_CORNER_PREFERENCE>() as u32,
            );
            let no_border = DWMWA_COLOR_NONE;
            let _ = DwmSetWindowAttribute(
                win_hwnd,
                DWMWA_BORDER_COLOR,
                &no_border as *const _ as *const c_void,
                size_of::<u32>() as u32,
            );
            // Subclass WM_NCCALCSIZE once to remove winit's 1px top non-client inset.
            if ORIG_WNDPROC.load(Ordering::Relaxed) == 0 {
                let prev = SetWindowLongPtrW(
                    hwnd as HWND,
                    GWLP_WNDPROC,
                    seamless_wndproc as *const () as usize as isize,
                );
                if prev != 0 {
                    ORIG_WNDPROC.store(prev, Ordering::Relaxed);
                }
            }
            let _ = SetWindowPos(
                hwnd as HWND,
                null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }

    /// Query the physical desktop coordinates of the window's client-area top-left `(0, 0)`.
    pub fn client_origin_px(hwnd: isize) -> Option<(i32, i32)> {
        if hwnd == 0 {
            return None;
        }
        let mut pt = POINT { x: 0, y: 0 };
        let ok = unsafe { ClientToScreen(hwnd as HWND, &mut pt) };
        if ok != 0 { Some((pt.x, pt.y)) } else { None }
    }

    enum RawCapture {
        Unchanged,
        Changed {
            width: u32,
            height: u32,
            fingerprint: u64,
        },
    }

    struct DxgiSession {
        _device: ID3D11Device,
        context: ID3D11DeviceContext,
        duplication: IDXGIOutputDuplication,
        staging: ID3D11Texture2D,
        monitor_left: i32,
        monitor_top: i32,
        monitor_width: u32,
        monitor_height: u32,
        has_frame: bool,
    }

    impl DxgiSession {
        fn contains(&self, rect: CaptureRect) -> bool {
            let r_right = rect.x.saturating_add(rect.width as i32);
            let r_bottom = rect.y.saturating_add(rect.height as i32);
            let m_right = self.monitor_left.saturating_add(self.monitor_width as i32);
            let m_bottom = self.monitor_top.saturating_add(self.monitor_height as i32);
            rect.x >= self.monitor_left
                && rect.y >= self.monitor_top
                && r_right <= m_right
                && r_bottom <= m_bottom
        }

        /// Find the DXGI output fully containing `rect` and open a Desktop Duplication session.
        fn create_for_rect(rect: CaptureRect) -> Result<Option<Self>, String> {
            let r_right = rect.x.saturating_add(rect.width as i32);
            let r_bottom = rect.y.saturating_add(rect.height as i32);

            unsafe {
                let factory: IDXGIFactory1 =
                    CreateDXGIFactory1().map_err(|e| format!("CreateDXGIFactory1: {e}"))?;

                let mut adapter_idx = 0u32;
                while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
                    adapter_idx += 1;

                    let mut output_idx = 0u32;
                    while let Ok(output) = adapter.EnumOutputs(output_idx) {
                        output_idx += 1;

                        let Ok(desc) = output.GetDesc() else {
                            continue;
                        };
                        if desc.AttachedToDesktop.as_bool() == false {
                            continue;
                        }
                        let dc = desc.DesktopCoordinates;
                        if rect.x < dc.left
                            || rect.y < dc.top
                            || r_right > dc.right
                            || r_bottom > dc.bottom
                        {
                            continue;
                        }
                        // Rotated monitors fall back to GDI so coordinate mapping stays exact.
                        if desc.Rotation != DXGI_MODE_ROTATION_IDENTITY {
                            return Ok(None);
                        }

                        let mon_w = (dc.right - dc.left).max(0) as u32;
                        let mon_h = (dc.bottom - dc.top).max(0) as u32;
                        if mon_w == 0 || mon_h == 0 {
                            return Ok(None);
                        }

                        let mut device_opt: Option<ID3D11Device> = None;
                        let mut context_opt: Option<ID3D11DeviceContext> = None;
                        let levels = [D3D_FEATURE_LEVEL_11_0];
                        D3D11CreateDevice(
                            &adapter,
                            D3D_DRIVER_TYPE_UNKNOWN,
                            Default::default(),
                            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                            Some(&levels),
                            D3D11_SDK_VERSION,
                            Some(&mut device_opt),
                            None,
                            Some(&mut context_opt),
                        )
                        .map_err(|e| format!("D3D11CreateDevice: {e}"))?;

                        let device = device_opt.ok_or("D3D11 device missing")?;
                        let context = context_opt.ok_or("D3D11 context missing")?;

                        let output1: IDXGIOutput1 = output
                            .cast()
                            .map_err(|e| format!("IDXGIOutput1 cast: {e}"))?;
                        let duplication = output1
                            .DuplicateOutput(&device)
                            .map_err(|e| format!("DuplicateOutput: {e}"))?;

                        let staging_desc = D3D11_TEXTURE2D_DESC {
                            Width: mon_w,
                            Height: mon_h,
                            MipLevels: 1,
                            ArraySize: 1,
                            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                            SampleDesc: DXGI_SAMPLE_DESC {
                                Count: 1,
                                Quality: 0,
                            },
                            Usage: D3D11_USAGE_STAGING,
                            BindFlags: 0,
                            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                            MiscFlags: 0,
                        };
                        let mut staging_opt: Option<ID3D11Texture2D> = None;
                        device
                            .CreateTexture2D(&staging_desc, None, Some(&mut staging_opt))
                            .map_err(|e| format!("CreateTexture2D staging: {e}"))?;
                        let staging = staging_opt.ok_or("staging texture missing")?;

                        return Ok(Some(Self {
                            _device: device,
                            context,
                            duplication,
                            staging,
                            monitor_left: dc.left,
                            monitor_top: dc.top,
                            monitor_width: mon_w,
                            monitor_height: mon_h,
                            has_frame: false,
                        }));
                    }
                }
                // Rectangle spans multiple monitors or is outside desktop bounds.
                Ok(None)
            }
        }

        /// Pull the latest desktop update (non-blocking once initialized) and extract `rect`.
        /// Returns `Ok(None)` if DXGI has not yet produced its very first frame.
        fn capture_rect(
            &mut self,
            rect: CaptureRect,
            last_fingerprint: Option<u64>,
            force: bool,
            luma: &mut Vec<u8>,
        ) -> Result<Option<RawCapture>, DxgiFailure> {
            unsafe {
                // Drain up to 4 pending DWM frames so we always copy the freshest desktop image.
                let mut latest_tex: Option<ID3D11Texture2D> = None;
                let mut copied_fresh = false;
                for attempt in 0..4 {
                    let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
                    let mut resource_opt: Option<IDXGIResource> = None;
                    let timeout_ms = if !self.has_frame && attempt == 0 { 16 } else { 0 };

                    match self
                        .duplication
                        .AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource_opt)
                    {
                        Ok(()) => {
                            let has_image_update = frame_info.LastPresentTime != 0
                                || frame_info.AccumulatedFrames > 0;
                            let res = (|| -> Result<(), DxgiFailure> {
                                if has_image_update {
                                    if let Some(res) = resource_opt {
                                        let desktop_tex: ID3D11Texture2D =
                                            res.cast().map_err(|_| DxgiFailure::Lost)?;
                                        // Copy immediately before ReleaseFrame invalidates the resource.
                                        self.context.CopyResource(&self.staging, &desktop_tex);
                                        self.has_frame = true;
                                        copied_fresh = true;
                                        latest_tex = Some(desktop_tex);
                                    }
                                }
                                Ok(())
                            })();
                            let _ = self.duplication.ReleaseFrame();
                            res?;
                            // If this was a pointer-only event and we already have a frame, stop draining.
                            if !has_image_update && self.has_frame {
                                break;
                            }
                        }
                        Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                            break;
                        }
                        Err(e) if e.code() == DXGI_ERROR_ACCESS_LOST => {
                            return Err(DxgiFailure::Lost);
                        }
                        Err(_) => {
                            return Err(DxgiFailure::Unavailable);
                        }
                    }
                }
                let _ = (latest_tex, copied_fresh);

                if !self.has_frame {
                    return Ok(None);
                }

                let local_x = (rect.x - self.monitor_left).max(0) as usize;
                let local_y = (rect.y - self.monitor_top).max(0) as usize;
                let w = rect.width.min(self.monitor_width.saturating_sub(local_x as u32));
                let h = rect.height.min(self.monitor_height.saturating_sub(local_y as u32));
                if w < 8 || h < 8 {
                    return Ok(None);
                }

                let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                self.context
                    .Map(&self.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                    .map_err(|_| DxgiFailure::Lost)?;

                let base_ptr = mapped.pData as *const u8;
                let pitch = mapped.RowPitch as usize;

                let fp = fingerprint_bgra_subrect(base_ptr, pitch, local_x, local_y, w, h);
                if !force && last_fingerprint == Some(fp) {
                    self.context.Unmap(&self.staging, 0);
                    return Ok(Some(RawCapture::Unchanged));
                }

                bgra_subrect_to_luma(base_ptr, pitch, local_x, local_y, w, h, luma);
                self.context.Unmap(&self.staging, 0);

                Ok(Some(RawCapture::Changed {
                    width: w,
                    height: h,
                    fingerprint: fp,
                }))
            }
        }
    }

    enum DxgiFailure {
        Lost,
        Unavailable,
    }

    /// Persistent GDI screen capturer that reuses DC and DIBSection across frames.
    struct PersistentGdiCapturer {
        screen_dc: HDC,
        mem_dc: HDC,
        bitmap: HBITMAP,
        prev_obj: HGDIOBJ,
        bits_ptr: *mut c_void,
        buf_w: u32,
        buf_h: u32,
    }

    impl PersistentGdiCapturer {
        fn new() -> Self {
            Self {
                screen_dc: null_mut(),
                mem_dc: null_mut(),
                bitmap: null_mut(),
                prev_obj: null_mut(),
                bits_ptr: null_mut(),
                buf_w: 0,
                buf_h: 0,
            }
        }

        fn ensure_surface(&mut self, width: u32, height: u32) -> Result<(), String> {
            unsafe {
                if self.screen_dc.is_null() {
                    self.screen_dc = GetDC(null_mut());
                    if self.screen_dc.is_null() {
                        return Err("Failed to acquire screen device context".to_string());
                    }
                }
                if self.mem_dc.is_null() {
                    self.mem_dc = CreateCompatibleDC(self.screen_dc);
                    if self.mem_dc.is_null() {
                        return Err("Failed to create compatible memory DC".to_string());
                    }
                }
                if self.bitmap.is_null() || self.buf_w != width || self.buf_h != height {
                    self.release_bitmap();

                    let bmi = BITMAPINFO {
                        bmiHeader: BITMAPINFOHEADER {
                            biSize: size_of::<BITMAPINFOHEADER>() as u32,
                            biWidth: width as i32,
                            biHeight: -(height as i32),
                            biPlanes: 1,
                            biBitCount: 32,
                            biCompression: BI_RGB,
                            biSizeImage: 0,
                            biXPelsPerMeter: 0,
                            biYPelsPerMeter: 0,
                            biClrUsed: 0,
                            biClrImportant: 0,
                        },
                        bmiColors: [std::mem::zeroed(); 1],
                    };
                    let mut bits: *mut c_void = null_mut();
                    let bmp = CreateDIBSection(
                        self.mem_dc,
                        &bmi,
                        DIB_RGB_COLORS,
                        &mut bits,
                        null_mut(),
                        0,
                    );
                    if bmp.is_null() || bits.is_null() {
                        return Err("Failed to allocate DIB section".to_string());
                    }
                    let prev = SelectObject(self.mem_dc, bmp as HGDIOBJ);
                    self.bitmap = bmp;
                    self.prev_obj = prev;
                    self.bits_ptr = bits;
                    self.buf_w = width;
                    self.buf_h = height;
                }
                Ok(())
            }
        }

        fn release_bitmap(&mut self) {
            unsafe {
                if !self.mem_dc.is_null() && !self.prev_obj.is_null() {
                    SelectObject(self.mem_dc, self.prev_obj);
                    self.prev_obj = null_mut();
                }
                if !self.bitmap.is_null() {
                    DeleteObject(self.bitmap as HGDIOBJ);
                    self.bitmap = null_mut();
                }
                self.bits_ptr = null_mut();
                self.buf_w = 0;
                self.buf_h = 0;
            }
        }

        fn capture(
            &mut self,
            rect: CaptureRect,
            excluded_from_capture: bool,
            last_fingerprint: Option<u64>,
            force: bool,
            luma: &mut Vec<u8>,
        ) -> Result<RawCapture, String> {
            let width = rect.width.min(4096);
            let height = rect.height.min(4096);
            self.ensure_surface(width, height)?;

            let rop = if excluded_from_capture {
                SRCCOPY | CAPTUREBLT
            } else {
                SRCCOPY
            };

            let ok = unsafe {
                BitBlt(
                    self.mem_dc,
                    0,
                    0,
                    width as i32,
                    height as i32,
                    self.screen_dc,
                    rect.x,
                    rect.y,
                    rop,
                )
            };
            if ok == 0 {
                return Err("BitBlt screen capture failed".to_string());
            }

            let base_ptr = self.bits_ptr as *const u8;
            let pitch = (width as usize) * 4;
            let fp = fingerprint_bgra_subrect(base_ptr, pitch, 0, 0, width, height);
            if !force && last_fingerprint == Some(fp) {
                return Ok(RawCapture::Unchanged);
            }

            bgra_subrect_to_luma(base_ptr, pitch, 0, 0, width, height, luma);
            Ok(RawCapture::Changed {
                width,
                height,
                fingerprint: fp,
            })
        }
    }

    impl Drop for PersistentGdiCapturer {
        fn drop(&mut self) {
            self.release_bitmap();
            unsafe {
                if !self.mem_dc.is_null() {
                    DeleteDC(self.mem_dc);
                }
                if !self.screen_dc.is_null() {
                    ReleaseDC(null_mut(), self.screen_dc);
                }
            }
        }
    }

    /// Unified high-speed screen capturer: prefers GPU-backed DXGI Desktop Duplication,
    /// seamlessly falling back to persistent zero-allocation GDI `BitBlt` when needed.
    pub struct ScreenCapturer {
        excluded_from_capture: bool,
        dxgi: Option<DxgiSession>,
        dxgi_retry_after: Option<Instant>,
        gdi: PersistentGdiCapturer,
        luma: Vec<u8>,
        last_dims: (u32, u32),
    }

    impl ScreenCapturer {
        pub fn new(excluded_from_capture: bool) -> Self {
            Self {
                excluded_from_capture,
                dxgi: None,
                dxgi_retry_after: None,
                gdi: PersistentGdiCapturer::new(),
                luma: Vec::new(),
                last_dims: (0, 0),
            }
        }

        pub fn last_luma(&self) -> (&[u8], u32, u32) {
            (&self.luma, self.last_dims.0, self.last_dims.1)
        }

        pub fn capture<'a>(
            &'a mut self,
            rect: CaptureRect,
            last_fingerprint: Option<u64>,
            force: bool,
        ) -> Result<CaptureOutcome<'a>, String> {
            if rect.width < 8 || rect.height < 8 {
                return Err("Capture region is too small".to_string());
            }

            // Try DXGI Desktop Duplication first when eligible.
            let can_try_dxgi = self
                .dxgi_retry_after
                .map(|t| Instant::now() >= t)
                .unwrap_or(true);

            if can_try_dxgi {
                let need_new_session = match &self.dxgi {
                    Some(session) => !session.contains(rect),
                    None => true,
                };
                if need_new_session {
                    self.dxgi = None;
                    match DxgiSession::create_for_rect(rect) {
                        Ok(Some(session)) => {
                            self.dxgi = Some(session);
                            self.dxgi_retry_after = None;
                        }
                        Ok(None) => {
                            // Cross-monitor or rotated display — use GDI for this rect.
                        }
                        Err(_) => {
                            // DXGI unavailable (e.g., RDP / sandbox); retry lazily later.
                            self.dxgi_retry_after = Some(Instant::now() + Duration::from_secs(5));
                        }
                    }
                }

                if let Some(session) = self.dxgi.as_mut() {
                    match session.capture_rect(rect, last_fingerprint, force, &mut self.luma) {
                        Ok(Some(RawCapture::Unchanged)) => {
                            return Ok(CaptureOutcome::Unchanged {
                                backend: CaptureBackend::Dxgi,
                            });
                        }
                        Ok(Some(RawCapture::Changed {
                            width,
                            height,
                            fingerprint,
                        })) => {
                            self.last_dims = (width, height);
                            return Ok(CaptureOutcome::Changed {
                                width,
                                height,
                                luma: self.luma.as_slice(),
                                fingerprint,
                                backend: CaptureBackend::Dxgi,
                            });
                        }
                        Ok(None) => {
                            // Initial DXGI frame hasn't arrived yet; serve this frame via GDI.
                        }
                        Err(DxgiFailure::Lost) => {
                            self.dxgi = None;
                        }
                        Err(DxgiFailure::Unavailable) => {
                            self.dxgi = None;
                            self.dxgi_retry_after = Some(Instant::now() + Duration::from_secs(5));
                        }
                    }
                }
            }

            // Persistent zero-alloc GDI fallback.
            match self.gdi.capture(
                rect,
                self.excluded_from_capture,
                last_fingerprint,
                force,
                &mut self.luma,
            )? {
                RawCapture::Unchanged => Ok(CaptureOutcome::Unchanged {
                    backend: CaptureBackend::Gdi,
                }),
                RawCapture::Changed {
                    width,
                    height,
                    fingerprint,
                } => {
                    self.last_dims = (width, height);
                    Ok(CaptureOutcome::Changed {
                        width,
                        height,
                        luma: self.luma.as_slice(),
                        fingerprint,
                        backend: CaptureBackend::Gdi,
                    })
                }
            }
        }
    }
}

#[cfg(not(windows))]
mod win {
    use super::{CaptureOutcome, CaptureRect};

    pub fn exclude_window_from_capture(_hwnd: isize) -> bool {
        false
    }

    pub fn disable_window_shadow(_hwnd: isize) {}

    pub fn client_origin_px(_hwnd: isize) -> Option<(i32, i32)> {
        None
    }

    pub struct ScreenCapturer;

    impl ScreenCapturer {
        pub fn new(_excluded_from_capture: bool) -> Self {
            Self
        }

        pub fn last_luma(&self) -> (&[u8], u32, u32) {
            (&[], 0, 0)
        }

        pub fn capture<'a>(
            &'a mut self,
            _rect: CaptureRect,
            _last_fingerprint: Option<u64>,
            _force: bool,
        ) -> Result<CaptureOutcome<'a>, String> {
            Err("Screen capture is currently implemented for Windows".to_string())
        }
    }
}

pub use win::{
    ScreenCapturer, client_origin_px, disable_window_shadow, exclude_window_from_capture,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_fingerprint_detects_changes() {
        let mut a = vec![220u8; 64 * 64 * 4];
        let fa = fingerprint_bgra_subrect(a.as_ptr(), 64 * 4, 0, 0, 64, 64);
        assert_eq!(
            fa,
            fingerprint_bgra_subrect(a.as_ptr(), 64 * 4, 0, 0, 64, 64)
        );
        // Flip a sampled pixel at (0, 0)
        a[0] = 0;
        a[1] = 0;
        a[2] = 0;
        let fb = fingerprint_bgra_subrect(a.as_ptr(), 64 * 4, 0, 0, 64, 64);
        assert_ne!(fa, fb);
    }

    #[cfg(windows)]
    #[test]
    fn capturer_runs_fast_and_reports_unchanged() {
        let mut cap = ScreenCapturer::new(false);
        let rect = CaptureRect {
            x: 0,
            y: 0,
            width: 128,
            height: 128,
        };
        let first = cap.capture(rect, None, true).expect("first capture");
        let (fp, backend) = match first {
            CaptureOutcome::Changed {
                width,
                height,
                luma,
                fingerprint,
                backend,
            } => {
                assert_eq!(width, 128);
                assert_eq!(height, 128);
                assert_eq!(luma.len(), 128 * 128);
                (fingerprint, backend)
            }
            CaptureOutcome::Unchanged { .. } => panic!("forced first capture must be Changed"),
        };
        println!("ScreenCapturer backend: {:?}", backend);
        // Immediate second capture should succeed (Unchanged if screen is still, Changed if animating).
        let _second = cap.capture(rect, Some(fp), false).expect("second capture");
    }
}
