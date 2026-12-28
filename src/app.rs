//! Resizable see-through egui scan frame and live barcode meaning inspector.

use crate::capture::{self, CaptureBackend, CaptureOutcome, CaptureRect, ScreenCapturer};
use crate::decoder::{BarcodeDecoder, DecodedBarcode, ScanMode};
use crate::frames::{FrameLibrary, FrameVisualState};
use crate::meaning::{MeaningCategory, QuickAction};
use crate::qrgen::{self, GeneratedQr, QrPreset, WifiSecurity};
use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, FontId, Frame, Layout, Margin, Pos2, Rect,
    ResizeDirection, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2,
    ViewportCommand, WindowLevel,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

const MAX_HISTORY: usize = 16;
const RESIZE_MARGIN: f32 = 5.0;
const ACTIVE_SCAN_INTERVAL_MS: u64 = 25; // ~40 Hz while actively moving/scanning
const IDLE_SCAN_INTERVAL_MS: u64 = 45; // ~22 Hz idle check (microseconds when unchanged)

// High-contrast opaque dark slate palette for chrome surrounding the transparent viewfinder.
const BG_CHROME: Color32 = Color32::from_rgb(16, 20, 30); // #10141E
const BG_CARD: Color32 = Color32::from_rgb(24, 32, 48); // #182030
const BG_SUBTLE: Color32 = Color32::from_rgb(35, 45, 65); // #232D41
const BG_INSET: Color32 = Color32::from_rgb(13, 18, 28); // #0D121C
const BORDER_SUBTLE: Color32 = Color32::from_rgb(48, 62, 88); // #303E58
const BORDER_STRONG: Color32 = Color32::from_rgb(68, 86, 118); // #445676
const TEXT_PRIMARY: Color32 = Color32::from_rgb(248, 250, 252); // #F8FAFC
const TEXT_SECONDARY: Color32 = Color32::from_rgb(203, 213, 225); // #CBD5E1
const TEXT_MUTED: Color32 = Color32::from_rgb(148, 163, 184); // #94A3B8
const TEXT_WARN: Color32 = Color32::from_rgb(253, 230, 138); // #FDE68A
const ACCENT_CYAN: Color32 = Color32::from_rgb(56, 189, 248); // #38BDF8
const ACCENT_EMERALD: Color32 = Color32::from_rgb(34, 197, 94); // #22C55E
const ACCENT_AMBER: Color32 = Color32::from_rgb(245, 158, 11); // #F59E0B
const ACCENT_ROSE: Color32 = Color32::from_rgb(251, 113, 133); // #FB7185
const ACCENT_VIOLET: Color32 = Color32::from_rgb(187, 154, 247); // #BB9AF7

const LOCK_PULSE_DURATION_SECS: f32 = 0.22;

struct ScanTarget {
    capture_rect: Option<CaptureRect>,
    mode: ScanMode,
    paused: bool,
    force_rescan: bool,
    generation: u64,
    shutdown: bool,
}

impl Default for ScanTarget {
    fn default() -> Self {
        Self {
            capture_rect: None,
            mode: ScanMode::All,
            paused: false,
            force_rescan: false,
            generation: 0,
            shutdown: false,
        }
    }
}

struct ScanEvent {
    barcodes: Vec<DecodedBarcode>,
    scan_ms: f32,
    backend: CaptureBackend,
    generation: u64,
    error: Option<String>,
}

pub struct MyQrApp {
    hwnd: isize,
    excluded_from_capture: bool,
    shared_target: Arc<Mutex<ScanTarget>>,
    scan_rx: mpsc::Receiver<ScanEvent>,

    // Live scan state
    paused: bool,
    always_on_top: bool,
    scan_mode: ScanMode,
    scan_generation: u64,
    last_capture_rect: Option<CaptureRect>,
    last_scan_ms: f32,
    capture_backend: CaptureBackend,
    capture_error: Option<String>,
    last_viewfinder_px: (u32, u32),

    // Currently live barcodes inside viewfinder (for overlay boxes)
    live_barcodes: Vec<DecodedBarcode>,
    // Displayed barcodes (persists last scan even after sliding frame away)
    displayed_barcodes: Vec<DecodedBarcode>,
    selected_idx: usize,
    is_live_match: bool,
    last_lock_at: Option<Instant>,

    // Session history
    history: VecDeque<DecodedBarcode>,
    show_history: bool,
    show_raw: bool,
    show_panel: bool,
    reveal_secrets: bool,

    // Decorative swappable viewfinder frames
    frame_lib: FrameLibrary,
    show_frame_picker: bool,
    frame_btn_rect: Option<Rect>,

    // Seamless floating chrome state
    panel_expanded: bool,
    saved_lens_size: Vec2,
    last_top_hover_at: Option<Instant>,
    controls_pinned: bool,
    last_window_size: Vec2,
    last_resize_at: Option<Instant>,

    // QR Code Generator state (reuses lens + detached bottom card with zero extra windows)
    show_generator: bool,
    gen_preset: QrPreset,
    gen_text: String,
    gen_wifi_ssid: String,
    gen_wifi_pass: String,
    gen_wifi_sec: WifiSecurity,
    gen_wifi_hidden: bool,
    gen_wifi_show_pass: bool,
    gen_last_payload: String,
    gen_qr: Option<GeneratedQr>,
    gen_qr_tex: Option<TextureHandle>,
    gen_error: Option<String>,

    // Brief UI feedback toast
    toast: Option<(String, Instant)>,
}

impl MyQrApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        configure_visuals(&cc.egui_ctx);

        let hwnd = extract_win32_hwnd(cc);
        let excluded_from_capture = capture::exclude_window_from_capture(hwnd);
        capture::disable_window_shadow(hwnd);

        let shared_target = Arc::new(Mutex::new(ScanTarget::default()));
        let (scan_tx, scan_rx) = mpsc::channel::<ScanEvent>();

        let worker_target = Arc::clone(&shared_target);
        let worker_ctx = cc.egui_ctx.clone();

        thread::Builder::new()
            .name("myqr-scanner".to_string())
            .spawn(move || {
                scanner_worker_loop(worker_target, scan_tx, worker_ctx, excluded_from_capture);
            })
            .expect("failed to spawn scanner worker thread");

        Self {
            hwnd,
            excluded_from_capture,
            shared_target,
            scan_rx,
            paused: false,
            always_on_top: true,
            scan_mode: ScanMode::All,
            scan_generation: 0,
            last_capture_rect: None,
            last_scan_ms: 0.0,
            capture_backend: CaptureBackend::Dxgi,
            capture_error: None,
            last_viewfinder_px: (0, 0),
            live_barcodes: Vec::new(),
            displayed_barcodes: Vec::new(),
            selected_idx: 0,
            is_live_match: false,
            last_lock_at: None,
            history: VecDeque::with_capacity(MAX_HISTORY),
            show_history: false,
            show_raw: false,
            show_panel: true,
            reveal_secrets: false,
            frame_lib: FrameLibrary::new(),
            show_frame_picker: false,
            frame_btn_rect: None,
            panel_expanded: false,
            saved_lens_size: Vec2::new(380.0, 380.0),
            last_top_hover_at: None,
            controls_pinned: false,
            last_window_size: Vec2::new(380.0, 380.0),
            last_resize_at: None,
            show_generator: false,
            gen_preset: QrPreset::TextUrl,
            gen_text: String::new(),
            gen_wifi_ssid: String::new(),
            gen_wifi_pass: String::new(),
            gen_wifi_sec: WifiSecurity::Wpa,
            gen_wifi_hidden: false,
            gen_wifi_show_pass: false,
            gen_last_payload: String::new(),
            gen_qr: None,
            gen_qr_tex: None,
            gen_error: None,
            toast: None,
        }
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn bump_generation(&mut self) -> u64 {
        self.scan_generation = self.scan_generation.wrapping_add(1);
        self.scan_generation
    }

    fn clear_live_overlay(&mut self) {
        self.live_barcodes.clear();
        self.is_live_match = false;
    }

    fn cycle_scan_mode(&mut self) {
        let next = match self.scan_mode {
            ScanMode::All => ScanMode::Only2D,
            ScanMode::Only2D => ScanMode::Only1D,
            ScanMode::Only1D => ScanMode::All,
        };
        self.set_scan_mode(next);
        self.set_toast(format!("Mode: {}", next.label()));
    }

    fn set_scan_mode(&mut self, mode: ScanMode) {
        if self.scan_mode == mode {
            return;
        }
        self.scan_mode = mode;
        self.clear_live_overlay();
        let generation = self.bump_generation();
        if let Ok(mut target) = self.shared_target.lock() {
            target.mode = mode;
            target.generation = generation;
            target.force_rescan = true;
        }
    }

    fn sync_worker_pause(&mut self) {
        let effective_paused = self.paused || self.show_generator;
        let generation = self.bump_generation();
        if let Ok(mut target) = self.shared_target.lock() {
            target.paused = effective_paused;
            target.generation = generation;
            if !effective_paused {
                target.force_rescan = true;
            }
        }
    }

    fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        self.clear_live_overlay();
        self.sync_worker_pause();
    }

    fn set_generator_open(&mut self, open: bool) {
        if self.show_generator == open {
            return;
        }
        self.show_generator = open;
        if open {
            self.show_history = false;
            self.show_frame_picker = false;
            self.show_panel = true;
            self.clear_live_overlay();
        }
        // Implicitly pause scanner while generating, then restore prior pause state on exit.
        self.sync_worker_pause();
    }

    fn current_generator_payload(&self) -> String {
        match self.gen_preset {
            QrPreset::TextUrl => self.gen_text.trim().to_string(),
            QrPreset::Wifi => qrgen::format_wifi_payload(
                &self.gen_wifi_ssid,
                &self.gen_wifi_pass,
                self.gen_wifi_sec,
                self.gen_wifi_hidden,
            ),
        }
    }

    fn refresh_generated_qr(&mut self, ctx: &egui::Context) {
        let payload = self.current_generator_payload();
        if payload == self.gen_last_payload {
            return;
        }
        self.gen_last_payload = payload.clone();
        if payload.is_empty() {
            self.gen_qr = None;
            self.gen_qr_tex = None;
            self.gen_error = None;
            return;
        }
        match qrgen::encode_qr(&payload) {
            Ok(qr) => {
                let img = qr.to_preview_color_image();
                let tex = ctx.load_texture("myqr_generated_qr", img, TextureOptions::NEAREST);
                self.gen_qr = Some(qr);
                self.gen_qr_tex = Some(tex);
                self.gen_error = None;
            }
            Err(err) => {
                self.gen_qr = None;
                self.gen_qr_tex = None;
                self.gen_error = Some(err);
            }
        }
    }

    fn clear_generator_inputs(&mut self) {
        match self.gen_preset {
            QrPreset::TextUrl => self.gen_text.clear(),
            QrPreset::Wifi => {
                self.gen_wifi_ssid.clear();
                self.gen_wifi_pass.clear();
                self.gen_wifi_hidden = false;
            }
        }
        self.gen_last_payload.clear();
        self.gen_qr = None;
        self.gen_qr_tex = None;
        self.gen_error = None;
    }

    fn clear_displayed(&mut self) {
        self.displayed_barcodes.clear();
        self.show_history = false;
        self.clear_live_overlay();
        self.selected_idx = 0;
        self.reveal_secrets = false;
        let generation = self.bump_generation();
        if let Ok(mut target) = self.shared_target.lock() {
            target.generation = generation;
            target.force_rescan = true;
        }
    }

    fn push_history(&mut self, barcode: &DecodedBarcode) {
        let key = barcode.dedup_key();
        if let Some(pos) = self.history.iter().position(|b| b.dedup_key() == key) {
            self.history.remove(pos);
        }
        self.history.push_front(barcode.clone());
        while self.history.len() > MAX_HISTORY {
            self.history.pop_back();
        }
    }

    fn drain_scan_events(&mut self) {
        let mut latest: Option<ScanEvent> = None;
        while let Ok(ev) = self.scan_rx.try_recv() {
            // Drop any stale event computed before the latest window move/resize/mode change.
            if ev.generation == self.scan_generation {
                latest = Some(ev);
            }
        }

        let Some(ev) = latest else {
            return;
        };

        self.last_scan_ms = ev.scan_ms;
        self.capture_backend = ev.backend;
        self.capture_error = ev.error;

        if self.paused || self.show_generator {
            return;
        }

        self.live_barcodes = ev.barcodes.clone();

        if !ev.barcodes.is_empty() {
            let was_live = self.is_live_match;
            let prev_key = self
                .displayed_barcodes
                .get(self.selected_idx)
                .map(DecodedBarcode::dedup_key);

            for b in &ev.barcodes {
                self.push_history(b);
            }

            let changed = prev_key.as_deref() != Some(ev.barcodes[0].dedup_key().as_str());
            if changed {
                self.reveal_secrets = false;
            }
            if !was_live || changed {
                self.last_lock_at = Some(Instant::now());
            }

            self.displayed_barcodes = ev.barcodes;
            self.selected_idx = prev_key
                .and_then(|k| {
                    self.displayed_barcodes
                        .iter()
                        .position(|b| b.dedup_key() == k)
                })
                .unwrap_or(0);
            self.is_live_match = true;
        } else {
            self.is_live_match = false;
        }
    }

    fn update_capture_rect(&mut self, ctx: &egui::Context, capture_area_pt: Rect) {
        let ppp = ctx.pixels_per_point();
        let inner = capture_area_pt;
        if inner.width() < 16.0 || inner.height() < 16.0 {
            if self.last_capture_rect.is_some() {
                self.last_capture_rect = None;
                self.clear_live_overlay();
                let generation = self.bump_generation();
                if let Ok(mut t) = self.shared_target.lock() {
                    t.capture_rect = None;
                    t.generation = generation;
                }
            }
            return;
        }

        let origin = capture::client_origin_px(self.hwnd).or_else(|| {
            ctx.input(|i| i.viewport().inner_rect)
                .map(|r| ((r.min.x * ppp).round() as i32, (r.min.y * ppp).round() as i32))
        });

        if let Some((ox, oy)) = origin {
            let x = ox + (inner.min.x * ppp).round() as i32;
            let y = oy + (inner.min.y * ppp).round() as i32;
            let width = (inner.width() * ppp).round().max(0.0) as u32;
            let height = (inner.height() * ppp).round().max(0.0) as u32;
            self.last_viewfinder_px = (width, height);

            let new_rect = CaptureRect {
                x,
                y,
                width,
                height,
            };
            if self.last_capture_rect != Some(new_rect) {
                self.last_capture_rect = Some(new_rect);
                // Clear stale detection overlay immediately when the frame moves or resizes.
                self.clear_live_overlay();
                let generation = self.bump_generation();
                if let Ok(mut t) = self.shared_target.lock() {
                    t.capture_rect = Some(new_rect);
                    t.generation = generation;
                }
            }
        }
    }

    fn handle_global_shortcuts(&mut self, ctx: &egui::Context) {
        // Esc works even when a TextEdit has focus (exits generator/popovers cleanly).
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.show_frame_picker {
                self.show_frame_picker = false;
            } else if self.show_generator {
                self.set_generator_open(false);
            } else if self.controls_pinned {
                self.controls_pinned = false;
            } else {
                self.clear_displayed();
            }
            return;
        }

        // Gate single-key scanner hotkeys strictly when no TextEdit has focus.
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::G) && !i.modifiers.any()) {
            self.set_generator_open(!self.show_generator);
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Space)) {
            if !self.show_generator {
                self.toggle_pause();
            }
        }
        if ctx.input(|i| i.key_pressed(egui::Key::C) && !i.modifiers.any()) {
            if let Some(active) = self.displayed_barcodes.get(self.selected_idx) {
                ctx.copy_text(active.raw_text.clone());
                self.set_toast("Copied raw payload");
            }
        }
    }

    /// Detect 8-way resize edges/corners around the frameless transparent window.
    fn handle_window_resize_edges(&self, ctx: &egui::Context, screen_rect: Rect) -> bool {
        let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
        let Some(pos) = pointer_pos else {
            return false;
        };

        let near_left = pos.x <= screen_rect.min.x + RESIZE_MARGIN;
        let near_right = pos.x >= screen_rect.max.x - RESIZE_MARGIN;
        let near_top = pos.y <= screen_rect.min.y + RESIZE_MARGIN;
        let near_bottom = pos.y >= screen_rect.max.y - RESIZE_MARGIN;

        let dir = match (near_left, near_right, near_top, near_bottom) {
            (true, false, true, false) => Some((ResizeDirection::NorthWest, CursorIcon::ResizeNwSe)),
            (false, true, true, false) => Some((ResizeDirection::NorthEast, CursorIcon::ResizeNeSw)),
            (true, false, false, true) => Some((ResizeDirection::SouthWest, CursorIcon::ResizeNeSw)),
            (false, true, false, true) => Some((ResizeDirection::SouthEast, CursorIcon::ResizeNwSe)),
            (true, false, false, false) => Some((ResizeDirection::West, CursorIcon::ResizeHorizontal)),
            (false, true, false, false) => Some((ResizeDirection::East, CursorIcon::ResizeHorizontal)),
            (false, false, true, false) => Some((ResizeDirection::North, CursorIcon::ResizeVertical)),
            (false, false, false, true) => Some((ResizeDirection::South, CursorIcon::ResizeVertical)),
            _ => None,
        };

        if let Some((resize_dir, cursor)) = dir {
            ctx.set_cursor_icon(cursor);
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(resize_dir));
            }
            return true;
        }
        false
    }

    fn current_lock_pulse(&self, ctx: &egui::Context) -> f32 {
        let Some(at) = self.last_lock_at else {
            return 0.0;
        };
        let elapsed = at.elapsed().as_secs_f32();
        if elapsed < LOCK_PULSE_DURATION_SECS {
            ctx.request_repaint_after(Duration::from_millis(16));
            (1.0 - elapsed / LOCK_PULSE_DURATION_SECS).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    fn active_toast_text(&mut self, ctx: &egui::Context) -> Option<String> {
        let (msg, at) = self.toast.as_ref()?;
        if at.elapsed() < Duration::from_secs(2) {
            ctx.request_repaint_after(Duration::from_millis(200));
            Some(msg.clone())
        } else {
            self.toast = None;
            None
        }
    }

    fn wants_result_card(&self) -> bool {
        self.show_generator
            || (self.show_panel
                && (!self.displayed_barcodes.is_empty()
                    || (self.show_history && !self.history.is_empty())
                    || self.capture_error.is_some()))
    }

    /// Seamlessly unfold or tuck the window height when the floating result card appears/closes,
    /// keeping the magnifying glass locked at the exact same screen position.
    fn sync_seamless_window_size(&mut self, ctx: &egui::Context, screen_rect: Rect) {
        let cur_size = screen_rect.size();
        if cur_size.x < 100.0 || cur_size.y < 100.0 {
            return;
        }

        if (cur_size - self.last_window_size).length() > 1.5 {
            self.last_window_size = cur_size;
            self.last_resize_at = Some(Instant::now());
        }

        let wants_card = self.wants_result_card();
        const CARD_UNFOLD_H: f32 = 248.0;

        if wants_card && !self.panel_expanded {
            self.saved_lens_size = cur_size;
            self.panel_expanded = true;
            let expanded = Vec2::new(cur_size.x.max(420.0), cur_size.y + CARD_UNFOLD_H);
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(expanded));
            self.last_window_size = expanded;
        } else if !wants_card && self.panel_expanded {
            self.panel_expanded = false;
            let restored = Vec2::new(
                self.saved_lens_size.x.max(240.0),
                self.saved_lens_size.y.max(240.0),
            );
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(restored));
            self.last_window_size = restored;
        } else if !self.panel_expanded {
            // Remember user's preferred magnifier size whenever they resize while idle.
            self.saved_lens_size = cur_size;
        }
    }

    fn is_floating_toolbar_visible(&mut self, ctx: &egui::Context, screen_rect: Rect) -> bool {
        let hover_top = ctx
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|p| p.y <= screen_rect.min.y + 52.0 && screen_rect.contains(p));
        if hover_top {
            self.last_top_hover_at = Some(Instant::now());
        }
        let recent_hover = self
            .last_top_hover_at
            .is_some_and(|t| t.elapsed() < Duration::from_millis(420));
        if recent_hover && !hover_top {
            ctx.request_repaint_after(Duration::from_millis(60));
        }

        // Do NOT force-keep the hover pill open during show_generator so the QR's
        // top quiet zone stays 100% unobstructed unless the user hovers the top edge.
        hover_top || recent_hover || self.show_frame_picker || self.paused || self.controls_pinned
    }

    /// Auto-hiding floating glass pill toolbar along the top edge (invisible while aiming).
    fn render_floating_toolbar(
        &mut self,
        ctx: &egui::Context,
        screen_rect: Rect,
        visible: bool,
    ) {
        if !visible {
            return;
        }

        let compact = screen_rect.width() < 430.0;
        let area_resp = egui::Area::new(egui::Id::unique("myqr_floating_toolbar"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 8.0))
            .show(ctx, |ui| {
                Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(16, 20, 30, 242))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(8, 5))
                    .stroke(Stroke::new(1.0, BORDER_STRONG))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.set_min_height(24.0);
                            ui.spacing_mut().item_spacing.x = if compact { 4.0 } else { 5.0 };

                            let (dot_color, status_tip, pulse_dot) = if self.show_generator {
                                (ACCENT_VIOLET, "QR Generator active (Esc to scan)", false)
                            } else if self.paused {
                                (ACCENT_AMBER, "Scanning paused (Space)", false)
                            } else if self.is_live_match {
                                (ACCENT_EMERALD, "Barcode locked live", true)
                            } else {
                                (ACCENT_CYAN, "Actively scanning behind lens", true)
                            };
                            paint_status_dot(ui, ctx, dot_color, pulse_dot, status_tip);

                            let frame_tip = format!(
                                "Frame: {} — click to swap or load custom frames",
                                self.frame_lib.active().name()
                            );
                            let frame_resp =
                                frame_picker_button(ui, self.show_frame_picker, &frame_tip, compact);
                            self.frame_btn_rect = Some(frame_resp.rect);
                            if frame_resp.clicked() {
                                self.show_frame_picker = !self.show_frame_picker;
                            }

                            let mode_tip = match self.scan_mode {
                                ScanMode::All => "Mode: All 1D & 2D (click for 2D only)",
                                ScanMode::Only2D => "Mode: 2D only (click for 1D only)",
                                ScanMode::Only1D => "Mode: 1D only (click for All)",
                            };
                            if pill_toggle_button(
                                ui,
                                self.scan_mode.label(),
                                mode_tip,
                                self.scan_mode != ScanMode::All,
                                ACCENT_CYAN,
                                compact,
                            )
                            .clicked()
                            {
                                self.cycle_scan_mode();
                            }

                            if pill_toggle_button(
                                ui,
                                "Make",
                                "Generate a QR code (G)",
                                self.show_generator,
                                ACCENT_VIOLET,
                                compact,
                            )
                            .clicked()
                            {
                                self.set_generator_open(!self.show_generator);
                            }

                            let pause_lbl = pause_button_label(self.paused, compact);
                            if pill_toggle_button(
                                ui,
                                pause_lbl,
                                "Pause or resume scanning (Space)",
                                self.paused,
                                ACCENT_AMBER,
                                compact,
                            )
                            .clicked()
                            {
                                self.toggle_pause();
                            }

                            if pill_toggle_button(
                                ui,
                                "Pin",
                                "Toggle Always on Top",
                                self.always_on_top,
                                ACCENT_CYAN,
                                compact,
                            )
                            .clicked()
                            {
                                self.always_on_top = !self.always_on_top;
                                let level = if self.always_on_top {
                                    WindowLevel::AlwaysOnTop
                                } else {
                                    WindowLevel::Normal
                                };
                                ctx.send_viewport_cmd(ViewportCommand::WindowLevel(level));
                            }

                            if !self.history.is_empty() {
                                let hist_lbl = if compact { "Hist" } else { "History" };
                                if pill_toggle_button(
                                    ui,
                                    hist_lbl,
                                    "Show recent scans",
                                    self.show_history,
                                    ACCENT_CYAN,
                                    compact,
                                )
                                .clicked()
                                {
                                    self.set_generator_open(false);
                                    self.show_panel = true;
                                    self.show_history = !self.show_history;
                                }
                            }

                            paint_vertical_divider(ui, 14.0);

                            if window_icon_button(ui, WindowIcon::Minimize, "Minimize", None)
                                .clicked()
                            {
                                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
                            }

                            if window_icon_button(
                                ui,
                                WindowIcon::Close,
                                "Close MyQR",
                                Some(ACCENT_ROSE),
                            )
                            .clicked()
                            {
                                ctx.send_viewport_cmd(ViewportCommand::Close);
                            }
                        });
                    });
            });

        // Keep toolbar open while pointer hovers directly over the floating pill itself.
        if let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) {
            if area_resp.response.rect.expand(8.0).contains(pos) {
                self.last_top_hover_at = Some(Instant::now());
            }
        }
    }

    fn render_results_panel(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, screen_height: f32) {
        if !self.wants_result_card() {
            return;
        }

        // Detached floating rounded inspector card beneath the magnifying glass
        let panel_frame = Frame::new()
            .fill(BG_CHROME)
            .corner_radius(CornerRadius::same(12))
            .outer_margin(Margin {
                left: 4,
                right: 4,
                top: 6,
                bottom: 4,
            })
            .inner_margin(Margin::symmetric(12, 10))
            .stroke(Stroke::new(1.0, BORDER_STRONG));

        if self.show_generator {
            let max_panel_h = (screen_height * 0.58).max(200.0);
            let min_panel_h = 185.0_f32.min(max_panel_h);
            let default_panel_h = 240.0_f32.clamp(min_panel_h, max_panel_h);
            egui::Panel::bottom("myqr_results_active")
                .resizable(true)
                .default_size(default_panel_h)
                .min_size(min_panel_h)
                .max_size(max_panel_h)
                .frame(panel_frame)
                .show_separator_line(false)
                .show(ui, |ui| {
                    self.render_generator_card(ui, ctx);
                });
        } else if self.displayed_barcodes.is_empty() {
            let max_h = (screen_height * 0.55).max(160.0);
            let min_h = 140.0_f32.min(max_h);
            let default_h = 220.0_f32.clamp(min_h, max_h);
            egui::Panel::bottom("myqr_results_idle_history")
                .resizable(true)
                .default_size(default_h)
                .min_size(min_h)
                .max_size(max_h)
                .frame(panel_frame)
                .show_separator_line(false)
                .show(ui, |ui| {
                    if let Some(err) = &self.capture_error {
                        ui.colored_label(ACCENT_ROSE, format!("Capture notice: {err}"));
                    }
                    self.render_empty_results(ui, ctx);
                });
        } else {
            let max_panel_h = (screen_height * 0.58).max(200.0);
            let min_panel_h = 176.0_f32.min(max_panel_h);
            let default_panel_h = 240.0_f32.clamp(min_panel_h, max_panel_h);
            egui::Panel::bottom("myqr_results_active")
                .resizable(true)
                .default_size(default_panel_h)
                .min_size(min_panel_h)
                .max_size(max_panel_h)
                .frame(panel_frame)
                .show_separator_line(false)
                .show(ui, |ui| {
                    if let Some(err) = &self.capture_error {
                        ui.colored_label(ACCENT_ROSE, format!("Capture notice: {err}"));
                    }
                    self.render_decoded_results(ui, ctx);
                });
        }
    }

    fn render_generator_card(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let toast = self.active_toast_text(ctx);
        let has_qr = self.gen_qr.is_some();

        // 1. Pinned Footer Panel (reuses exact results-card footer anatomy)
        egui::Panel::bottom("myqr_results_footer")
            .frame(Frame::new().inner_margin(Margin {
                left: 0,
                right: 0,
                top: 6,
                bottom: 0,
            }))
            .show_separator_line(false)
            .show(ui, |ui| {
                let div_rect = ui.available_rect_before_wrap();
                ui.painter().line_segment(
                    [
                        Pos2::new(div_rect.min.x, div_rect.min.y - 4.0),
                        Pos2::new(div_rect.max.x, div_rect.min.y - 4.0),
                    ],
                    Stroke::new(1.0, BORDER_SUBTLE.gamma_multiply(0.75)),
                );

                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);

                    // Primary CTA: Copy crisp 512px QR bitmap to Windows clipboard
                    let copy_btn = egui::Button::new(
                        RichText::new("Copy Image")
                            .strong()
                            .size(12.0)
                            .color(if has_qr {
                                Color32::from_rgb(10, 14, 22)
                            } else {
                                TEXT_MUTED
                            }),
                    )
                    .fill(if has_qr { ACCENT_CYAN } else { BG_SUBTLE })
                    .corner_radius(CornerRadius::same(6))
                    .min_size(Vec2::new(0.0, 24.0));
                    if ui
                        .add_enabled(has_qr, copy_btn)
                        .on_hover_text("Copy crisp QR image to clipboard")
                        .clicked()
                    {
                        if let Some(qr) = &self.gen_qr {
                            match qrgen::copy_qr_image_to_clipboard(qr) {
                                Ok(()) => self.set_toast("Copied image!"),
                                Err(err) => self.set_toast(err),
                            }
                        }
                    }

                    // Secondary: Save high-resolution PNG via native Windows Save dialog
                    if ui
                        .add_enabled_ui(has_qr, |ui| {
                            footer_pill_button(ui, "Save PNG", false, None)
                                .on_hover_text("Export high-res PNG image")
                        })
                        .inner
                        .clicked()
                    {
                        if let Some(qr) = self.gen_qr.clone() {
                            match qrgen::save_qr_png_with_dialog(&qr, self.hwnd) {
                                Ok(Some(path)) => {
                                    let fname = path
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("PNG");
                                    self.set_toast(format!("Saved {fname}"));
                                }
                                Ok(None) => {}
                                Err(err) => self.set_toast(err),
                            }
                        }
                    }

                    if footer_pill_button(ui, "Clear", false, None).clicked() {
                        self.clear_generator_inputs();
                    }

                    if footer_pill_button(ui, "Scan (Esc)", false, Some(ACCENT_VIOLET))
                        .on_hover_text("Return to live screen scanning")
                        .clicked()
                    {
                        self.set_generator_open(false);
                    }
                });
            });

        // 2. Header + Preset Input Body
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    pill_badge(ui, "QR Generator", ACCENT_VIOLET);
                    if let Some(msg) = &toast {
                        pill_badge(ui, msg, ACCENT_EMERALD);
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for preset in [QrPreset::Wifi, QrPreset::TextUrl] {
                            let active = self.gen_preset == preset;
                            if footer_pill_button(
                                ui,
                                preset.label(),
                                active,
                                Some(ACCENT_VIOLET),
                            )
                            .clicked()
                            {
                                self.gen_preset = preset;
                            }
                        }
                    });
                });

                ui.add_space(7.0);

                egui::ScrollArea::vertical()
                    .id_salt("qrgen_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        Frame::new()
                            .fill(BG_CARD)
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(11, 9))
                            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                match self.gen_preset {
                                    QrPreset::TextUrl => self.render_gen_text_inputs(ui),
                                    QrPreset::Wifi => self.render_gen_wifi_inputs(ui),
                                }
                            });
                    });
            });
    }

    fn render_gen_text_inputs(&mut self, ui: &mut egui::Ui) {
        Frame::new()
            .fill(BG_INSET)
            .corner_radius(CornerRadius::same(6))
            .inner_margin(Margin::symmetric(8, 6))
            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.gen_text)
                        .hint_text("Type or paste text, URL, or code...")
                        .font(FontId::proportional(12.5))
                        .text_color(TEXT_PRIMARY)
                        .frame(Frame::NONE)
                        .desired_rows(3)
                        .desired_width(f32::INFINITY),
                );
            });

        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let bytes = self.gen_text.trim().len();
            let count_color = if bytes > 2331 { ACCENT_AMBER } else { TEXT_MUTED };
            let meta = if let Some(qr) = &self.gen_qr {
                format!("{bytes} bytes • {}×{} modules (EC M)", qr.matrix_size, qr.matrix_size)
            } else {
                format!("{bytes} / 2331 bytes")
            };
            ui.label(RichText::new(meta).size(11.0).color(count_color));

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if inline_row_button(ui, "Paste")
                    .on_hover_text("Paste text from clipboard")
                    .clicked()
                {
                    if let Some(clip) = qrgen::read_clipboard_text() {
                        if !clip.is_empty() {
                            self.gen_text = clip;
                            self.set_toast("Pasted!");
                        }
                    } else {
                        self.set_toast("Clipboard has no text");
                    }
                }
            });
        });
    }

    fn render_gen_wifi_inputs(&mut self, ui: &mut egui::Ui) {
        let label_w = 68.0;

        // Row 1: Network (SSID)
        ui.horizontal(|ui| {
            ui.add_sized(
                Vec2::new(label_w, 22.0),
                egui::Label::new(RichText::new("Network").size(12.0).color(TEXT_MUTED)),
            );
            Frame::new()
                .fill(BG_INSET)
                .corner_radius(CornerRadius::same(5))
                .inner_margin(Margin::symmetric(7, 3))
                .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                .show(ui, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.gen_wifi_ssid)
                            .hint_text("Wi-Fi SSID")
                            .font(FontId::proportional(12.0))
                            .text_color(TEXT_PRIMARY)
                            .frame(Frame::NONE)
                            .desired_width(f32::INFINITY),
                    );
                });
        });

        ui.add_space(5.0);

        // Row 2: Password (disabled when Open)
        ui.horizontal(|ui| {
            ui.add_sized(
                Vec2::new(label_w, 22.0),
                egui::Label::new(RichText::new("Password").size(12.0).color(TEXT_MUTED)),
            );
            let is_open = self.gen_wifi_sec == WifiSecurity::Open;
            let field_w = (ui.available_width() - 48.0).max(100.0);
            ui.add_enabled_ui(!is_open, |ui| {
                Frame::new()
                    .fill(BG_INSET)
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(Margin::symmetric(7, 3))
                    .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.gen_wifi_pass)
                                .hint_text(if is_open { "No password" } else { "Wi-Fi password" })
                                .password(!self.gen_wifi_show_pass)
                                .font(FontId::proportional(12.0))
                                .text_color(TEXT_PRIMARY)
                                .frame(Frame::NONE)
                                .desired_width(field_w),
                        );
                    });
            });
            let eye = if self.gen_wifi_show_pass { "Hide" } else { "Show" };
            if ui
                .add_enabled_ui(!is_open, |ui| inline_row_button(ui, eye))
                .inner
                .clicked()
            {
                self.gen_wifi_show_pass = !self.gen_wifi_show_pass;
            }
        });

        ui.add_space(6.0);

        // Row 3: Security cycle pill + Hidden toggle
        ui.horizontal(|ui| {
            ui.add_sized(
                Vec2::new(label_w, 22.0),
                egui::Label::new(RichText::new("Security").size(12.0).color(TEXT_MUTED)),
            );
            if inline_row_button(ui, self.gen_wifi_sec.label())
                .on_hover_text("Click to cycle WPA/WPA2, WEP, or Open")
                .clicked()
            {
                self.gen_wifi_sec = self.gen_wifi_sec.next();
            }
            ui.add_space(8.0);
            ui.checkbox(
                &mut self.gen_wifi_hidden,
                RichText::new("Hidden SSID").size(11.5).color(TEXT_SECONDARY),
            );
        });
    }

    /// Paint the generated QR code cleanly inside the magnifier's clear `capture_aperture`.
    fn paint_generated_qr_in_lens(&self, painter: &egui::Painter, aperture: Rect) {
        if aperture.width() < 48.0 || aperture.height() < 48.0 {
            return;
        }

        if let (Some(qr), Some(tex)) = (&self.gen_qr, &self.gen_qr_tex) {
            let pad = 10.0_f32;
            let avail = (aperture.width().min(aperture.height()) - pad * 2.0).max(40.0);
            let total_mods = qr.total_modules() as f32;
            // Snap to integer pixel-per-module size when it fills >= 65% of the lens for maximum crispness.
            let mod_px = (avail / total_mods).floor().max(1.0);
            let snapped = mod_px * total_mods;
            let qr_side = if snapped >= avail * 0.68 { snapped } else { avail };

            let card_side = (qr_side + 8.0).min(aperture.width().min(aperture.height()) - 8.0);
            let center = aperture.center();
            let card_rect = Rect::from_center_size(center, Vec2::splat(card_side));
            let qr_rect = Rect::from_center_size(center, Vec2::splat(qr_side.min(card_side - 6.0)));

            // Pure white rounded card ensures phone cameras see an unobstructed quiet zone.
            painter.rect_filled(card_rect, CornerRadius::same(10), Color32::WHITE);
            painter.rect_stroke(
                card_rect,
                CornerRadius::same(10),
                Stroke::new(1.0, BORDER_SUBTLE),
                StrokeKind::Inside,
            );
            painter.image(
                tex.id(),
                qr_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        } else if let Some(err) = &self.gen_error {
            let galley = painter.layout(
                err.clone(),
                FontId::proportional(12.0),
                TEXT_WARN,
                (aperture.width() - 36.0).max(120.0),
            );
            let pill_size = galley.size() + Vec2::new(22.0, 14.0);
            let pill_rect = Rect::from_center_size(aperture.center(), pill_size);
            painter.rect_filled(
                pill_rect,
                CornerRadius::same(8),
                Color32::from_rgba_unmultiplied(16, 20, 30, 236),
            );
            painter.rect_stroke(
                pill_rect,
                CornerRadius::same(8),
                Stroke::new(1.0, ACCENT_AMBER),
                StrokeKind::Inside,
            );
            painter.galley(pill_rect.min + Vec2::new(11.0, 7.0), galley, TEXT_WARN);
        } else {
            let hint = "Type or paste below to generate a QR".to_string();
            let galley = painter.layout_no_wrap(hint, FontId::proportional(12.0), TEXT_SECONDARY);
            let pill_size = galley.size() + Vec2::new(22.0, 12.0);
            let pill_rect = Rect::from_center_size(aperture.center(), pill_size);
            painter.rect_filled(
                pill_rect,
                CornerRadius::same(8),
                Color32::from_rgba_unmultiplied(16, 20, 30, 224),
            );
            painter.rect_stroke(
                pill_rect,
                CornerRadius::same(8),
                Stroke::new(1.0, BORDER_SUBTLE),
                StrokeKind::Inside,
            );
            painter.galley(pill_rect.min + Vec2::new(11.0, 6.0), galley, TEXT_SECONDARY);
        }
    }

    fn render_empty_results(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let toast = self.active_toast_text(ctx);

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Ready to scan")
                    .strong()
                    .size(13.5)
                    .color(TEXT_PRIMARY),
            );
            if let Some(msg) = &toast {
                pill_badge(ui, msg, ACCENT_EMERALD);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !self.history.is_empty() {
                    let lbl = if self.show_history {
                        format!("Hide History ({})", self.history.len())
                    } else {
                        format!("History ({})", self.history.len())
                    };
                    if footer_pill_button(ui, &lbl, self.show_history, Some(ACCENT_CYAN)).clicked()
                    {
                        self.show_history = !self.show_history;
                    }
                }
            });
        });

        if self.show_history && !self.history.is_empty() {
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .id_salt("idle_history_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    self.render_history_card(ui, false);
                });
        } else {
            ui.add_space(3.0);
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Drag the magnifying glass over any 1D or 2D barcode. Drag edges or corners to resize.",
                    )
                    .size(12.0)
                    .color(TEXT_SECONDARY),
                )
                .wrap(),
            );
        }
    }

    fn render_decoded_results(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(active) = self.displayed_barcodes.get(self.selected_idx).cloned() else {
            return;
        };
        let toast = self.active_toast_text(ctx);

        // 1. Pinned Footer Panel allocated FIRST so wrapped 1-row or 2-row action bars NEVER clip!
        egui::Panel::bottom("myqr_results_footer")
            .frame(Frame::new().inner_margin(Margin {
                left: 0,
                right: 0,
                top: 6,
                bottom: 0,
            }))
            .show_separator_line(false)
            .show(ui, |ui| {
                // Subtle top divider line separating scrollable meaning from pinned actions
                let div_rect = ui.available_rect_before_wrap();
                ui.painter().line_segment(
                    [
                        Pos2::new(div_rect.min.x, div_rect.min.y - 4.0),
                        Pos2::new(div_rect.max.x, div_rect.min.y - 4.0),
                    ],
                    Stroke::new(1.0, BORDER_SUBTLE.gamma_multiply(0.75)),
                );

                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 5.0);

                    let mut has_contextual_copy = false;
                    for action in &active.meaning.actions {
                        match action {
                            QuickAction::OpenUrl { label, url } => {
                                let btn = egui::Button::new(
                                    RichText::new(label)
                                        .strong()
                                        .size(12.0)
                                        .color(Color32::from_rgb(10, 14, 22)),
                                )
                                .fill(ACCENT_CYAN)
                                .corner_radius(CornerRadius::same(6))
                                .min_size(Vec2::new(0.0, 24.0));
                                if ui.add(btn).clicked() {
                                    if let Err(err) = open::that(url) {
                                        self.set_toast(format!("Open failed: {err}"));
                                    } else {
                                        self.set_toast("Opened link");
                                    }
                                }
                            }
                            QuickAction::CopyText { label, text } => {
                                if label != "Copy Text" && label != "Copy Code" {
                                    has_contextual_copy = true;
                                    if footer_pill_button(ui, label, false, None).clicked() {
                                        ctx.copy_text(text.clone());
                                        self.set_toast(format!("Copied ({label})"));
                                    }
                                }
                            }
                        }
                    }

                    let copy_raw_lbl = if has_contextual_copy {
                        "Copy Raw"
                    } else {
                        "Copy"
                    };
                    if footer_pill_button(ui, copy_raw_lbl, false, None)
                        .on_hover_text("Copy raw decoded payload (C)")
                        .clicked()
                    {
                        ctx.copy_text(active.raw_text.clone());
                        self.set_toast("Copied!");
                    }

                    let raw_lbl = if self.show_raw { "Hide Raw" } else { "Raw" };
                    if footer_pill_button(ui, raw_lbl, self.show_raw, Some(ACCENT_CYAN)).clicked()
                    {
                        self.show_raw = !self.show_raw;
                        if self.show_raw {
                            self.show_history = false;
                        }
                    }

                    if !self.history.is_empty() {
                        let hist_lbl = format!("History ({})", self.history.len());
                        if footer_pill_button(
                            ui,
                            &hist_lbl,
                            self.show_history,
                            Some(ACCENT_CYAN),
                        )
                        .clicked()
                        {
                            self.show_history = !self.show_history;
                        }
                    }

                    if footer_pill_button(ui, "Clear", false, Some(ACCENT_ROSE))
                        .on_hover_text("Clear result (Esc)")
                        .clicked()
                    {
                        self.clear_displayed();
                    }
                });
            });

        // 2. Main Header + Scrollable Meaning / History Body in exact remaining space above footer
        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ui, |ui| {
                // Multi-barcode selector strip when >1 barcode is visible
                if self.displayed_barcodes.len() > 1 {
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(5.0, 4.0);
                        ui.label(
                            RichText::new(format!("{} codes:", self.displayed_barcodes.len()))
                                .size(11.5)
                                .color(TEXT_MUTED),
                        );
                        for (i, b) in self.displayed_barcodes.iter().enumerate() {
                            let selected = i == self.selected_idx;
                            let text = format!("{}. {}", i + 1, b.format_name);
                            if ui.selectable_label(selected, text).clicked() {
                                self.selected_idx = i;
                                self.reveal_secrets = false;
                                self.show_history = false;
                            }
                        }
                    });
                    ui.add_space(4.0);
                }

                // Header badge strip + non-overlapping toast pill
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                    pill_badge(ui, &active.format_name, ACCENT_CYAN);
                    pill_badge(
                        ui,
                        active.meaning.category.label(),
                        category_color(active.meaning.category),
                    );
                    if self.is_live_match {
                        pill_badge(ui, "LIVE", ACCENT_EMERALD);
                    } else {
                        pill_badge(ui, "LAST SCAN", TEXT_MUTED);
                    }
                    if let Some(ec) = &active.ec_level {
                        ui.label(
                            RichText::new(format!("EC {ec}"))
                                .size(11.0)
                                .color(TEXT_MUTED),
                        );
                    }
                    if let Some(deg) = active.orientation_deg {
                        if deg != 0 {
                            ui.label(
                                RichText::new(format!("{deg}°"))
                                    .size(11.0)
                                    .color(TEXT_MUTED),
                            );
                        }
                    }
                    if let Some(msg) = &toast {
                        pill_badge(ui, msg, ACCENT_EMERALD);
                    }
                });

                ui.add_space(6.0);

                egui::ScrollArea::vertical()
                    .id_salt("meaning_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.show_history && !self.history.is_empty() {
                            // Clean view switch: History replaces the meaning card immediately
                            // in view (never buried off-screen or overlapping badges).
                            self.render_history_card(ui, true);
                        } else {
                            self.render_meaning_card(ui, ctx, &active);
                        }
                    });
            });
    }

    fn render_meaning_card(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        active: &DecodedBarcode,
    ) {
        Frame::new()
            .fill(BG_CARD)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(12, 10))
            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());

                // Headline (crisp 14.5pt primary white)
                ui.add(
                    egui::Label::new(
                        RichText::new(&active.meaning.headline)
                            .strong()
                            .size(14.5)
                            .color(TEXT_PRIMARY),
                    )
                    .wrap(),
                );

                // Hero Payload Box in BG_INSET for non-secret payloads when helpful
                if should_show_hero_payload(active) {
                    ui.add_space(6.0);
                    Frame::new()
                        .fill(BG_INSET)
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(9, 6))
                        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(
                                egui::Label::new(
                                    RichText::new(active.raw_text.trim())
                                        .monospace()
                                        .size(12.5)
                                        .color(TEXT_PRIMARY),
                                )
                                .wrap(),
                            );
                        });
                }

                // Structured Key/Value Field Rows (no 82pt truncation, no 18pt vertical clipping!)
                if !active.meaning.fields.is_empty() {
                    ui.add_space(7.0);
                    for (idx, field) in active.meaning.fields.iter().enumerate() {
                        if idx > 0 {
                            ui.add_space(4.0);
                        }
                        let row_w = ui.available_width();
                        let (key_w, val_w) = field_row_widths(row_w, field.secret);

                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;

                            // Proportional key column (wraps cleanly if long, never truncated!)
                            ui.allocate_ui_with_layout(
                                Vec2::new(key_w, 0.0),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&field.label)
                                                .size(12.0)
                                                .color(TEXT_MUTED),
                                        )
                                        .wrap(),
                                    );
                                },
                            );

                            // Flexible value column (unconstrained height, crisp TEXT_SECONDARY)
                            ui.allocate_ui_with_layout(
                                Vec2::new(val_w, 0.0),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    if field.secret && !self.reveal_secrets {
                                        ui.label(
                                            RichText::new("••••••••••••")
                                                .monospace()
                                                .size(12.5)
                                                .color(TEXT_PRIMARY),
                                        );
                                    } else {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&field.value)
                                                    .size(12.5)
                                                    .color(TEXT_SECONDARY),
                                            )
                                            .wrap(),
                                        );
                                    }
                                },
                            );

                            // Right-aligned compact action buttons
                            ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                if inline_row_button(ui, "Copy")
                                    .on_hover_text(format!("Copy {}", field.label))
                                    .clicked()
                                {
                                    ctx.copy_text(field.value.clone());
                                    self.set_toast(format!("Copied {}", field.label));
                                }
                                if field.secret {
                                    let eye = if self.reveal_secrets { "Hide" } else { "Show" };
                                    if inline_row_button(ui, eye).clicked() {
                                        self.reveal_secrets = !self.reveal_secrets;
                                    }
                                }
                            });
                        });
                    }
                }

                // Advisory & Security Warning Notes
                if !active.meaning.notes.is_empty() {
                    ui.add_space(7.0);
                    for note in &active.meaning.notes {
                        let is_warn = is_warning_note(note);
                        if is_warn {
                            render_warning_strip(ui, note);
                            ui.add_space(4.0);
                        } else {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!("• {note}"))
                                        .size(11.5)
                                        .color(TEXT_SECONDARY),
                                )
                                .wrap(),
                            );
                        }
                    }
                }
            });

        ui.add_space(6.0);
        ui.add(
            egui::Label::new(
                RichText::new(format!(
                    "{}: {}",
                    active.format_name, active.meaning.format_note
                ))
                .size(11.0)
                .color(TEXT_MUTED),
            )
            .wrap(),
        );

        if self.show_raw {
            ui.add_space(6.0);
            Frame::new()
                .fill(BG_INSET)
                .corner_radius(CornerRadius::same(6))
                .inner_margin(Margin::same(8))
                .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("Raw Decoded Payload")
                            .size(11.0)
                            .color(TEXT_MUTED),
                    );
                    ui.add_space(3.0);
                    let mut text_copy = active.raw_text.clone();
                    ui.add(
                        egui::TextEdit::multiline(&mut text_copy)
                            .font(FontId::monospace(11.5))
                            .text_color(TEXT_PRIMARY)
                            .desired_rows(2)
                            .desired_width(f32::INFINITY)
                            .interactive(true),
                    );
                });
        }
    }

    fn render_history_card(&mut self, ui: &mut egui::Ui, show_back_btn: bool) {
        Frame::new()
            .fill(BG_CARD)
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(12, 10))
            .stroke(Stroke::new(1.0, BORDER_SUBTLE))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Recent Scans ({})", self.history.len()))
                            .strong()
                            .size(12.5)
                            .color(TEXT_PRIMARY),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        if inline_row_button(ui, "Clear All").clicked() {
                            self.history.clear();
                            self.show_history = false;
                        }
                        if show_back_btn && inline_row_button(ui, "← Back to Result").clicked() {
                            self.show_history = false;
                        }
                    });
                });
                ui.add_space(6.0);

                let items: Vec<DecodedBarcode> = self.history.iter().cloned().collect();
                for item in items {
                    let summary = format!("[{}] {}", item.format_name, item.meaning.headline);
                    let resp = ui.add(
                        egui::Button::new(
                            RichText::new(summary).size(12.0).color(TEXT_SECONDARY),
                        )
                        .fill(BG_INSET)
                        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
                        .corner_radius(CornerRadius::same(6))
                        .min_size(Vec2::new(ui.available_width(), 24.0)),
                    );
                    if resp.clicked() {
                        self.displayed_barcodes = vec![item];
                        self.selected_idx = 0;
                        self.is_live_match = false;
                        self.reveal_secrets = false;
                        self.show_history = false;
                    }
                    ui.add_space(3.0);
                }
            });
    }

    fn render_frame_picker_overlay(&mut self, ctx: &egui::Context, viewfinder_rect: Rect) {
        if !self.show_frame_picker {
            return;
        }

        let popup_width = 248.0_f32.min((viewfinder_rect.width() - 16.0).max(180.0));
        let max_popup_h = (viewfinder_rect.height() - 16.0).max(160.0);

        // Anchor directly below the top-bar "Frame ▾" button, clamped inside viewfinder_rect
        let min_x = viewfinder_rect.min.x + 8.0;
        let max_x = (viewfinder_rect.max.x - popup_width - 8.0).max(min_x);
        let anchor_x = self
            .frame_btn_rect
            .map(|r| r.min.x)
            .unwrap_or(min_x)
            .clamp(min_x, max_x);
        let anchor_y = self
            .frame_btn_rect
            .map(|r| r.max.y + 6.0)
            .unwrap_or(viewfinder_rect.min.y + 42.0);

        let area_resp = egui::Area::new(egui::Id::unique("myqr_frame_picker"))
            .order(egui::Order::Foreground)
            .fixed_pos(Pos2::new(anchor_x, anchor_y))
            .show(ctx, |ui| {
                Frame::new()
                    .fill(BG_CHROME)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(10))
                    .stroke(Stroke::new(1.0, BORDER_STRONG))
                    .show(ui, |ui| {
                        ui.set_width(popup_width);
                        ui.set_max_height(max_popup_h);

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Scanner Frame")
                                    .strong()
                                    .size(13.0)
                                    .color(TEXT_PRIMARY),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if window_icon_button(
                                    ui,
                                    WindowIcon::Close,
                                    "Close frame picker",
                                    Some(ACCENT_ROSE),
                                )
                                .clicked()
                                {
                                    self.show_frame_picker = false;
                                }
                            });
                        });

                        ui.add_space(4.0);

                        let list_max_h = (max_popup_h - 82.0).max(76.0);
                        egui::ScrollArea::vertical()
                            .id_salt("frame_picker_body_scroll")
                            .max_height(list_max_h)
                            .show(ui, |ui| {
                                ui.label(RichText::new("Built-in").size(11.0).color(TEXT_MUTED));

                                let active_idx = self.frame_lib.active_idx();
                                let entries: Vec<(usize, String, bool)> = self
                                    .frame_lib
                                    .frames()
                                    .iter()
                                    .enumerate()
                                    .map(|(i, f)| (i, f.name().to_string(), f.is_builtin()))
                                    .collect();

                                for &(i, ref name, is_builtin) in &entries {
                                    if !is_builtin {
                                        continue;
                                    }
                                    let label = if i == 0 {
                                        format!("{name} (Default)")
                                    } else {
                                        name.clone()
                                    };
                                    if ui.selectable_label(i == active_idx, label).clicked() {
                                        self.frame_lib.select(i);
                                        self.show_frame_picker = false;
                                        self.set_toast(format!("Frame: {name}"));
                                    }
                                }

                                ui.add_space(6.0);
                                ui.label(
                                    RichText::new("Custom (frames/ folder)")
                                        .size(11.0)
                                        .color(TEXT_MUTED),
                                );

                                let has_custom = entries.iter().any(|(_, _, b)| !*b);
                                if !has_custom {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(
                                                "Drop any transparent-center .png or frame pack into frames/ and click Reload.",
                                            )
                                            .size(11.0)
                                            .color(TEXT_SECONDARY),
                                        )
                                        .wrap(),
                                    );
                                } else {
                                    for &(i, ref name, is_builtin) in &entries {
                                        if is_builtin {
                                            continue;
                                        }
                                        if ui.selectable_label(i == active_idx, name).clicked() {
                                            self.frame_lib.select(i);
                                            self.show_frame_picker = false;
                                            self.set_toast(format!("Frame: {name}"));
                                        }
                                    }
                                }

                                if let Some(notice) = self.frame_lib.last_load_notice() {
                                    ui.add_space(4.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(notice)
                                                .size(10.5)
                                                .color(ACCENT_AMBER),
                                        )
                                        .wrap(),
                                    );
                                }
                            });

                        ui.add_space(6.0);
                        ui.separator();
                        ui.add_space(4.0);

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if footer_pill_button(ui, "Reload", false, None)
                                .on_hover_text("Rescan frames/ folder for new or edited frames")
                                .clicked()
                            {
                                let count = self.frame_lib.reload();
                                self.set_toast(format!("Loaded {count} custom frame(s)"));
                            }
                            if footer_pill_button(ui, "Open Folder", false, None)
                                .on_hover_text(format!(
                                    "Open {}",
                                    self.frame_lib.primary_dir().display()
                                ))
                                .clicked()
                            {
                                match self.frame_lib.ensure_frames_dir() {
                                    Ok(dir) => {
                                        if let Err(err) = open::that(&dir) {
                                            self.set_toast(format!("Open failed: {err}"));
                                        } else {
                                            self.set_toast("Opened frames/ folder");
                                        }
                                    }
                                    Err(err) => self.set_toast(err),
                                }
                            }
                        });
                    });
            });

        // Click-outside-to-dismiss: close popover on any primary press outside the popover
        // and outside the "Frame ▾" trigger button.
        let popup_rect = area_resp.response.rect;
        if ctx.input(|i| i.pointer.primary_pressed()) {
            if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                let inside_popup = popup_rect.contains(pos);
                let inside_trigger = self.frame_btn_rect.is_some_and(|r| r.contains(pos));
                if !inside_popup && !inside_trigger {
                    self.show_frame_picker = false;
                }
            }
        }
    }

    fn render_transparent_viewfinder(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        on_resize_edge: bool,
        show_hud: bool,
    ) -> (Rect, Rect) {
        let mut viewfinder_rect = Rect::NOTHING;
        let mut capture_aperture = Rect::NOTHING;
        let lock_pulse = self.current_lock_pulse(ctx);

        egui::CentralPanel::default()
            .frame(Frame::NONE)
            .show(ui, |ui| {
                viewfinder_rect = ui.max_rect();
                capture_aperture = self.frame_lib.capture_aperture(viewfinder_rect);

                if !on_resize_edge && !self.show_frame_picker {
                    let drag_resp = ui.interact(
                        viewfinder_rect,
                        ui.scope_id().with("vf_drag"),
                        Sense::click_and_drag(),
                    );
                    if drag_resp.hovered() {
                        ctx.set_cursor_icon(CursorIcon::Grab);
                    }
                    if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
                    }
                    if drag_resp.secondary_clicked() {
                        self.controls_pinned = !self.controls_pinned;
                    }
                }

                let painter = ui.painter();

                if self.show_generator {
                    self.refresh_generated_qr(ctx);
                }

                let visual_state = if self.show_generator {
                    FrameVisualState::Generating
                } else if self.paused {
                    FrameVisualState::Paused
                } else if self.is_live_match {
                    FrameVisualState::Locked
                } else {
                    FrameVisualState::Scanning
                };

                // Paint active decorative frame (default: Pixel Magnifier, or swappable custom skin).
                self.frame_lib.paint_frame_with_pulse(
                    ctx,
                    painter,
                    viewfinder_rect,
                    visual_state,
                    lock_pulse,
                );

                if self.show_generator {
                    self.paint_generated_qr_in_lens(painter, capture_aperture);
                } else if !self.paused && !self.live_barcodes.is_empty() {
                    for (idx, b) in self.live_barcodes.iter().enumerate() {
                        paint_barcode_overlay(painter, capture_aperture, b, idx == self.selected_idx);
                    }
                }

                // Only show the subtle telemetry pill when toolbar is visible, paused, or actively resizing
                // so the magnifying glass floats 100% cleanly over the desktop while aiming.
                let recently_resized = self
                    .last_resize_at
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(900));
                if recently_resized {
                    ctx.request_repaint_after(Duration::from_millis(120));
                }

                if show_hud || recently_resized || self.paused {
                    let (pw, ph) = self.last_viewfinder_px;
                    let backend = self.capture_backend.label();
                    let hud_text = if self.show_generator {
                        match &self.gen_qr {
                            Some(qr) => format!(
                                "QR {}×{} • EC M • Drag lens to position",
                                qr.matrix_size, qr.matrix_size
                            ),
                            None => "QR Generator • Esc to scan".to_string(),
                        }
                    } else if self.paused {
                        "Paused • Space to resume".to_string()
                    } else if pw > 0 && ph > 0 {
                        format!("{backend} • {pw}×{ph} px • {:.1} ms", self.last_scan_ms)
                    } else {
                        "Drag to aim • Right-click for menu".to_string()
                    };

                    let galley =
                        painter.layout_no_wrap(hud_text, FontId::proportional(10.5), TEXT_PRIMARY);
                    let chip_size = galley.size() + Vec2::new(14.0, 6.0);
                    let exterior_bottom_space = viewfinder_rect.max.y - capture_aperture.max.y;
                    let chip_pos = if exterior_bottom_space >= chip_size.y + 8.0 {
                        Pos2::new(
                            viewfinder_rect.min.x + 8.0,
                            viewfinder_rect.max.y - chip_size.y - 6.0,
                        )
                    } else {
                        Pos2::new(
                            capture_aperture.min.x + 8.0,
                            (capture_aperture.max.y - chip_size.y - 6.0)
                                .max(capture_aperture.min.y + 6.0),
                        )
                    };
                    let chip_rect = Rect::from_min_size(chip_pos, chip_size);
                    painter.rect_filled(
                        chip_rect,
                        CornerRadius::same(6),
                        Color32::from_rgba_unmultiplied(16, 20, 30, 228),
                    );
                    painter.rect_stroke(
                        chip_rect,
                        CornerRadius::same(6),
                        Stroke::new(1.0, BORDER_SUBTLE),
                        StrokeKind::Inside,
                    );
                    painter.galley(chip_pos + Vec2::new(7.0, 3.0), galley, TEXT_PRIMARY);
                }

                if !self.excluded_from_capture {
                    let warn = painter.layout_no_wrap(
                        "Capture exclusion unavailable".to_string(),
                        FontId::proportional(10.5),
                        ACCENT_AMBER,
                    );
                    let wpos = Pos2::new(capture_aperture.min.x + 8.0, capture_aperture.min.y + 6.0);
                    let wrect = Rect::from_min_size(wpos, warn.size() + Vec2::new(12.0, 5.0));
                    painter.rect_filled(
                        wrect,
                        CornerRadius::same(5),
                        Color32::from_rgba_unmultiplied(16, 20, 30, 224),
                    );
                    painter.rect_stroke(
                        wrect,
                        CornerRadius::same(5),
                        Stroke::new(1.0, ACCENT_AMBER.gamma_multiply(0.6)),
                        StrokeKind::Inside,
                    );
                    painter.galley(wpos + Vec2::new(6.0, 2.5), warn, ACCENT_AMBER);
                }
            });

        (viewfinder_rect, capture_aperture)
    }
}

impl eframe::App for MyQrApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.drain_scan_events();
        self.handle_global_shortcuts(&ctx);

        let screen_rect = ui.max_rect();
        self.sync_seamless_window_size(&ctx, screen_rect);
        let on_resize_edge = self.handle_window_resize_edges(&ctx, screen_rect);
        let toolbar_visible = self.is_floating_toolbar_visible(&ctx, screen_rect);

        self.render_results_panel(ui, &ctx, screen_rect.height());
        let (viewfinder_rect, capture_aperture) =
            self.render_transparent_viewfinder(ui, &ctx, on_resize_edge, toolbar_visible);
        self.render_floating_toolbar(&ctx, screen_rect, toolbar_visible);
        self.render_frame_picker_overlay(&ctx, viewfinder_rect);

        self.update_capture_rect(&ctx, capture_aperture);

        // Only show subtle resize ticks when hovered near the bottom-right corner.
        let near_br = ctx.input(|i| i.pointer.hover_pos()).is_some_and(|p| {
            p.x >= screen_rect.max.x - 24.0 && p.y >= screen_rect.max.y - 24.0
        });
        if near_br {
            let fg = ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::unique("resize_grip"),
            ));
            paint_resize_grip(&fg, screen_rect);
        }

        if !self.paused {
            ctx.request_repaint_after(Duration::from_millis(60));
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Ok(mut target) = self.shared_target.lock() {
            target.shutdown = true;
        }
    }
}

/// Adaptive 40 Hz capture + progressive fast/deep barcode decoding loop.
fn scanner_worker_loop(
    shared_target: Arc<Mutex<ScanTarget>>,
    tx: mpsc::Sender<ScanEvent>,
    ctx: egui::Context,
    excluded_from_capture: bool,
) {
    let mut capturer = ScreenCapturer::new(excluded_from_capture);
    let mut decoder = BarcodeDecoder::new(ScanMode::All);

    let mut last_fingerprint: Option<u64> = None;
    let mut last_rect: Option<CaptureRect> = None;
    let mut last_generation: Option<u64> = None;
    let mut settled_deep_done = true;
    let mut last_fast_results: Vec<DecodedBarcode> = Vec::new();
    let mut last_backend = CaptureBackend::Dxgi;

    loop {
        let loop_start = Instant::now();
        let (rect_opt, mode, paused, force_rescan, generation, shutdown) = {
            match shared_target.lock() {
                Ok(mut t) => {
                    let force = t.force_rescan;
                    t.force_rescan = false;
                    (
                        t.capture_rect,
                        t.mode,
                        t.paused,
                        force,
                        t.generation,
                        t.shutdown,
                    )
                }
                Err(_) => break,
            }
        };

        if shutdown {
            break;
        }

        if paused {
            last_fingerprint = None;
            settled_deep_done = true;
            thread::sleep(Duration::from_millis(IDLE_SCAN_INTERVAL_MS));
            continue;
        }

        let mut active_frame = false;

        if let Some(rect) = rect_opt {
            let moved = last_rect != Some(rect);
            let gen_changed = last_generation != Some(generation);
            last_rect = Some(rect);
            last_generation = Some(generation);

            let t0 = Instant::now();
            match capturer.capture(rect, last_fingerprint, force_rescan || moved || gen_changed) {
                Ok(CaptureOutcome::Changed {
                    width,
                    height,
                    luma,
                    fingerprint,
                    backend,
                }) => {
                    active_frame = true;
                    last_fingerprint = Some(fingerprint);
                    last_backend = backend;
                    settled_deep_done = false;

                    let barcodes = decoder.decode_fast(luma, width, height, mode);
                    let elapsed_ms = t0.elapsed().as_secs_f32() * 1000.0;
                    last_fast_results = barcodes.clone();

                    // Only send if the UI hasn't moved/changed generation while decoding.
                    let current_gen = shared_target
                        .lock()
                        .map(|t| t.generation)
                        .unwrap_or(generation);
                    if current_gen == generation {
                        let _ = tx.send(ScanEvent {
                            barcodes,
                            scan_ms: elapsed_ms,
                            backend,
                            generation,
                            error: None,
                        });
                        ctx.request_repaint();
                    }
                }
                Ok(CaptureOutcome::Unchanged { backend }) => {
                    last_backend = backend;
                    // Pixels have settled: run the deep fallback pass ONCE for this static frame.
                    if !settled_deep_done {
                        settled_deep_done = true;
                        let (luma, w, h) = capturer.last_luma();
                        if !luma.is_empty() && w >= 12 && h >= 12 {
                            let td = Instant::now();
                            let deep = decoder.decode_deep(luma, w, h, mode, &last_fast_results);
                            let improved = deep.len() > last_fast_results.len();
                            if improved {
                                let elapsed_ms = td.elapsed().as_secs_f32() * 1000.0;
                                last_fast_results = deep.clone();
                                let current_gen = shared_target
                                    .lock()
                                    .map(|t| t.generation)
                                    .unwrap_or(generation);
                                if current_gen == generation {
                                    let _ = tx.send(ScanEvent {
                                        barcodes: deep,
                                        scan_ms: elapsed_ms,
                                        backend,
                                        generation,
                                        error: None,
                                    });
                                    ctx.request_repaint();
                                }
                            }
                        }
                    }
                }
                Err(err) => {
                    let _ = tx.send(ScanEvent {
                        barcodes: Vec::new(),
                        scan_ms: 0.0,
                        backend: last_backend,
                        generation,
                        error: Some(err),
                    });
                    ctx.request_repaint();
                }
            }
        }

        let target_ms = if active_frame || !settled_deep_done {
            ACTIVE_SCAN_INTERVAL_MS
        } else {
            IDLE_SCAN_INTERVAL_MS
        };
        let elapsed = loop_start.elapsed();
        if let Some(remaining) = Duration::from_millis(target_ms).checked_sub(elapsed) {
            thread::sleep(remaining);
        }
    }
}

fn extract_win32_hwnd(cc: &eframe::CreationContext<'_>) -> isize {
    match cc.window_handle() {
        Ok(handle) => match handle.as_raw() {
            RawWindowHandle::Win32(win32) => win32.hwnd.get(),
            _ => 0,
        },
        Err(_) => 0,
    }
}

#[derive(Clone, Copy)]
enum WindowIcon {
    Close,
    Minimize,
}

fn pause_button_label(paused: bool, compact: bool) -> &'static str {
    if paused {
        if compact { "Play" } else { "Resume" }
    } else {
        "Pause"
    }
}

/// Conservative layout budget estimator for the top bar (left cluster, right cluster, free gap)
/// verified by unit tests at `min_inner_size.x = 420.0 pt`.
#[cfg(test)]
fn top_bar_layout_budget(window_width: f32, paused: bool) -> (f32, f32, f32) {
    let inner_w = window_width - 20.0; // Margin::symmetric(10, 7)
    let compact = window_width < 445.0;
    let gap = if compact { 5.0 } else { 6.0 };

    // Left: status dot (12) + "MyQR" (40) + "Frame ▾" (64/60) + "All" (34/30) + 3 gaps
    let frame_w = if compact { 60.0 } else { 64.0 };
    let mode_w = if compact { 30.0 } else { 34.0 };
    let left_w = 12.0 + 40.0 + frame_w + mode_w + gap * 3.0;

    // Right: 3 window controls (3 * 26) + divider (7) + "Pin" (34/30) + Pause/Resume/Play + 5 gaps (4pt)
    let pin_w = if compact { 30.0 } else { 34.0 };
    let pause_w = match pause_button_label(paused, compact) {
        "Resume" => 60.0,
        "Play" => 40.0,
        _ => if compact { 46.0 } else { 50.0 },
    };
    let right_w = (26.0 * 3.0) + 7.0 + pin_w + pause_w + (4.0 * 5.0);

    (left_w, right_w, inner_w - left_w - right_w)
}

fn field_row_widths(row_w: f32, secret: bool) -> (f32, f32) {
    let key_w = 104.0_f32.min((row_w * 0.30).max(88.0));
    let btn_w = if secret { 98.0 } else { 52.0 };
    let val_w = (row_w - key_w - btn_w - 16.0).max(90.0);
    (key_w, val_w)
}

fn should_show_hero_payload(active: &DecodedBarcode) -> bool {
    if matches!(
        active.meaning.category,
        MeaningCategory::WifiNetwork | MeaningCategory::TwoFactorAuth
    ) {
        return false;
    }
    let raw = active.raw_text.trim();
    if raw.is_empty() || raw.len() > 240 {
        return false;
    }
    raw != active.meaning.headline.trim()
        || matches!(
            active.meaning.category,
            MeaningCategory::Identifier | MeaningCategory::PlainText | MeaningCategory::WebsiteUrl
        )
}

fn is_warning_note(note: &str) -> bool {
    note.contains("Warning")
        || note.contains("Unencrypted")
        || note.contains("phishing")
        || note.contains("insecure")
        || note.contains("private")
        || note.contains("Invalid")
        || note.contains("did not match")
}

fn render_warning_strip(ui: &mut egui::Ui, note: &str) {
    let resp = Frame::new()
        .fill(ACCENT_AMBER.gamma_multiply(0.12))
        .corner_radius(CornerRadius::same(5))
        .inner_margin(Margin {
            left: 10,
            right: 8,
            top: 5,
            bottom: 5,
        })
        .show(ui, |ui| {
            ui.set_width((ui.available_width() - 4.0).max(80.0));
            ui.add(
                egui::Label::new(RichText::new(note).size(11.5).color(TEXT_WARN)).wrap(),
            );
        });
    let r = resp.response.rect;
    let bar = Rect::from_min_max(r.min, Pos2::new(r.min.x + 2.5, r.max.y));
    ui.painter()
        .rect_filled(bar, CornerRadius { nw: 5, sw: 5, ne: 0, se: 0 }, ACCENT_AMBER);
}

fn configure_visuals(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = BG_CHROME;
    visuals.panel_fill = BG_CHROME;
    visuals.extreme_bg_color = BG_INSET;
    visuals.widgets.noninteractive.bg_fill = BG_CARD;
    visuals.widgets.inactive.bg_fill = BG_SUBTLE;
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(46, 59, 84);
    visuals.widgets.active.bg_fill = Color32::from_rgb(58, 74, 104);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT_PRIMARY);
    ctx.set_visuals(visuals);
}

fn pill_badge(ui: &mut egui::Ui, label: &str, color: Color32) {
    Frame::new()
        .fill(color.gamma_multiply(0.18))
        .stroke(Stroke::new(1.0, color.gamma_multiply(0.55)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(7, 2))
        .show(ui, |ui| {
            ui.label(RichText::new(label).strong().size(11.0).color(color));
        });
}

fn paint_status_dot(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    color: Color32,
    animated: bool,
    tooltip: &str,
) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
    let center = rect.center();
    let glow_alpha = if animated {
        let t = ctx.input(|i| i.time) as f32;
        0.22 + 0.16 * (t * 2.6).sin().abs()
    } else {
        0.18
    };
    let p = ui.painter();
    p.circle_filled(center, 5.5, color.gamma_multiply(glow_alpha));
    p.circle_filled(center, 3.2, color);
    resp.on_hover_text(tooltip);
}

fn paint_vertical_divider(ui: &mut egui::Ui, height: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(5.0, height), Sense::hover());
    let x = rect.center().x.round() + 0.5;
    ui.painter().line_segment(
        [Pos2::new(x, rect.min.y), Pos2::new(x, rect.max.y)],
        Stroke::new(1.0, BORDER_SUBTLE),
    );
}

fn paint_chevron_down(painter: &egui::Painter, center: Pos2, color: Color32) {
    let cx = center.x.round() + 0.5;
    let cy = center.y.round() + 0.5;
    let stroke = Stroke::new(1.5, color);
    painter.line_segment([Pos2::new(cx - 3.5, cy - 1.5), Pos2::new(cx, cy + 2.0)], stroke);
    painter.line_segment([Pos2::new(cx, cy + 2.0), Pos2::new(cx + 3.5, cy - 1.5)], stroke);
}

fn paint_chevron_up(painter: &egui::Painter, center: Pos2, color: Color32) {
    let cx = center.x.round() + 0.5;
    let cy = center.y.round() + 0.5;
    let stroke = Stroke::new(1.5, color);
    painter.line_segment([Pos2::new(cx - 3.5, cy + 1.5), Pos2::new(cx, cy - 2.0)], stroke);
    painter.line_segment([Pos2::new(cx, cy - 2.0), Pos2::new(cx + 3.5, cy + 1.5)], stroke);
}

fn frame_picker_button(
    ui: &mut egui::Ui,
    active: bool,
    tooltip: &str,
    compact: bool,
) -> egui::Response {
    let text_color = if active { ACCENT_CYAN } else { TEXT_PRIMARY };
    let pad_x = if compact { 7.0 } else { 9.0 };
    let galley =
        ui.painter()
            .layout_no_wrap("Frame".to_string(), FontId::proportional(11.5), text_color);
    let desired = Vec2::new(galley.size().x + pad_x * 2.0 + 12.0, 24.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let fill = if active {
        ACCENT_CYAN.gamma_multiply(0.22)
    } else if resp.hovered() {
        Color32::from_rgb(46, 59, 84)
    } else {
        BG_SUBTLE
    };
    let stroke = if active {
        Stroke::new(1.0, ACCENT_CYAN.gamma_multiply(0.65))
    } else if resp.hovered() {
        Stroke::new(1.0, BORDER_STRONG)
    } else {
        Stroke::new(1.0, BORDER_SUBTLE)
    };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(6), fill);
    p.rect_stroke(rect, CornerRadius::same(6), stroke, StrokeKind::Inside);

    let text_pos = Pos2::new(rect.min.x + pad_x, rect.center().y - galley.size().y * 0.5);
    p.galley(text_pos, galley, text_color);

    let chev_center = Pos2::new(rect.max.x - pad_x - 3.0, rect.center().y);
    if active {
        paint_chevron_up(p, chev_center, text_color);
    } else {
        paint_chevron_down(p, chev_center, text_color);
    }

    resp.on_hover_text(tooltip)
}

fn pill_toggle_button(
    ui: &mut egui::Ui,
    text: &str,
    tooltip: &str,
    active: bool,
    accent: Color32,
    compact: bool,
) -> egui::Response {
    let text_color = if active { accent } else { TEXT_PRIMARY };
    let pad_x = if compact { 6.5 } else { 8.5 };
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_string(), FontId::proportional(11.5), text_color);
    let desired = Vec2::new((galley.size().x + pad_x * 2.0).max(28.0), 24.0);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());

    let fill = if active {
        accent.gamma_multiply(0.22)
    } else if resp.hovered() {
        Color32::from_rgb(46, 59, 84)
    } else {
        BG_SUBTLE
    };
    let stroke = if active {
        Stroke::new(1.0, accent.gamma_multiply(0.65))
    } else if resp.hovered() {
        Stroke::new(1.0, BORDER_STRONG)
    } else {
        Stroke::new(1.0, BORDER_SUBTLE)
    };

    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(6), fill);
    p.rect_stroke(rect, CornerRadius::same(6), stroke, StrokeKind::Inside);

    let text_pos = Pos2::new(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    p.galley(text_pos, galley, text_color);

    resp.on_hover_text(tooltip)
}

fn window_icon_button(
    ui: &mut egui::Ui,
    icon: WindowIcon,
    tooltip: &str,
    hover_accent: Option<Color32>,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(26.0, 24.0), Sense::click());
    let hovered = resp.hovered();

    let (fill, border, glyph_color) = match (hovered, hover_accent) {
        (true, Some(acc)) => (
            Color32::from_rgba_unmultiplied(244, 63, 94, 72),
            Stroke::new(1.0, acc),
            acc,
        ),
        (true, None) => (
            BG_SUBTLE,
            Stroke::new(1.0, BORDER_STRONG),
            TEXT_PRIMARY,
        ),
        (false, _) => (Color32::TRANSPARENT, Stroke::NONE, TEXT_SECONDARY),
    };

    let p = ui.painter();
    if fill != Color32::TRANSPARENT {
        p.rect_filled(rect, CornerRadius::same(6), fill);
    }
    if border != Stroke::NONE {
        p.rect_stroke(rect, CornerRadius::same(6), border, StrokeKind::Inside);
    }

    let c = rect.center();
    let cx = c.x.round() + 0.5;
    let cy = c.y.round() + 0.5;
    let stroke = Stroke::new(1.5, glyph_color);

    match icon {
        WindowIcon::Close => {
            p.line_segment([Pos2::new(cx - 4.0, cy - 4.0), Pos2::new(cx + 4.0, cy + 4.0)], stroke);
            p.line_segment([Pos2::new(cx + 4.0, cy - 4.0), Pos2::new(cx - 4.0, cy + 4.0)], stroke);
        }
        WindowIcon::Minimize => {
            p.line_segment([Pos2::new(cx - 4.5, cy), Pos2::new(cx + 4.5, cy)], stroke);
        }
    }

    resp.on_hover_text(tooltip)
}

fn footer_pill_button(
    ui: &mut egui::Ui,
    text: &str,
    active: bool,
    accent: Option<Color32>,
) -> egui::Response {
    let color = if active {
        accent.unwrap_or(ACCENT_CYAN)
    } else {
        TEXT_PRIMARY
    };
    let fill = if active {
        accent.unwrap_or(ACCENT_CYAN).gamma_multiply(0.22)
    } else {
        BG_SUBTLE
    };
    let stroke = if active {
        Stroke::new(1.0, accent.unwrap_or(ACCENT_CYAN).gamma_multiply(0.65))
    } else {
        Stroke::new(1.0, BORDER_SUBTLE)
    };
    let btn = egui::Button::new(RichText::new(text).size(11.5).color(color))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(6))
        .min_size(Vec2::new(0.0, 24.0));
    ui.add(btn)
}

fn inline_row_button(ui: &mut egui::Ui, text: &str) -> egui::Response {
    let btn = egui::Button::new(RichText::new(text).size(11.0).color(TEXT_PRIMARY))
        .fill(BG_SUBTLE)
        .stroke(Stroke::new(1.0, BORDER_SUBTLE))
        .corner_radius(CornerRadius::same(5))
        .min_size(Vec2::new(0.0, 20.0));
    ui.add(btn)
}

fn category_color(cat: MeaningCategory) -> Color32 {
    match cat {
        MeaningCategory::WebsiteUrl => Color32::from_rgb(96, 165, 250),
        MeaningCategory::WifiNetwork => Color32::from_rgb(52, 211, 153),
        MeaningCategory::ContactCard => Color32::from_rgb(167, 139, 250),
        MeaningCategory::TwoFactorAuth => Color32::from_rgb(251, 191, 36),
        MeaningCategory::BookIsbn | MeaningCategory::RetailProduct => {
            Color32::from_rgb(244, 114, 182)
        }
        MeaningCategory::Location => Color32::from_rgb(45, 212, 191),
        MeaningCategory::CalendarEvent => Color32::from_rgb(251, 146, 60),
        MeaningCategory::Email | MeaningCategory::PhoneNumber | MeaningCategory::SmsMessage => {
            Color32::from_rgb(129, 140, 248)
        }
        MeaningCategory::CryptoPayment => Color32::from_rgb(250, 204, 21),
        MeaningCategory::StructuredJson => Color32::from_rgb(56, 189, 248),
        MeaningCategory::Identifier | MeaningCategory::PlainText => TEXT_MUTED,
    }
}

fn paint_barcode_overlay(
    painter: &egui::Painter,
    capture_aperture: Rect,
    barcode: &DecodedBarcode,
    selected: bool,
) {
    if barcode.norm_points.is_empty() {
        return;
    }

    let inner = capture_aperture;
    let mapped: Vec<Pos2> = barcode
        .norm_points
        .iter()
        .map(|&(nx, ny)| {
            Pos2::new(
                inner.min.x + nx * inner.width(),
                inner.min.y + ny * inner.height(),
            )
        })
        .collect();

    let color = if selected {
        ACCENT_EMERALD
    } else {
        ACCENT_CYAN
    };

    if mapped.len() == 2 {
        painter.line_segment([mapped[0], mapped[1]], Stroke::new(3.0, color));
        for &pt in &mapped {
            painter.circle_filled(pt, 4.0, color);
        }
    } else {
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for &pt in &mapped {
            min_x = min_x.min(pt.x);
            min_y = min_y.min(pt.y);
            max_x = max_x.max(pt.x);
            max_y = max_y.max(pt.y);
        }
        let bbox = Rect::from_min_max(Pos2::new(min_x, min_y), Pos2::new(max_x, max_y))
            .expand(6.0)
            .intersect(inner);
        if bbox.width() <= 0.0 || bbox.height() <= 0.0 {
            return;
        }
        painter.rect_filled(bbox, CornerRadius::same(4), color.gamma_multiply(0.10));
        painter.rect_stroke(
            bbox,
            CornerRadius::same(4),
            Stroke::new(2.0, color),
            StrokeKind::Inside,
        );
        for &pt in &mapped {
            painter.circle_filled(pt, 3.5, color);
        }
    }
}

fn paint_resize_grip(painter: &egui::Painter, rect: Rect) {
    let color = TEXT_MUTED.gamma_multiply(0.65);
    let stroke = Stroke::new(1.5, color);
    let br = rect.right_bottom();
    for offset in [4.0, 8.0, 12.0] {
        painter.line_segment(
            [br + Vec2::new(-offset, -2.0), br + Vec2::new(-2.0, -offset)],
            stroke,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn top_bar_fits_with_margin_at_min_width_420() {
        for paused in [false, true] {
            let (left_w, right_w, free_gap) = top_bar_layout_budget(420.0, paused);
            assert!(
                free_gap >= 16.0,
                "top bar clusters risk colliding at 420pt (paused={paused}): left={left_w}, right={right_w}, gap={free_gap}"
            );
        }
        // Default 500pt window should have generous drag breathing room
        let (_, _, default_gap) = top_bar_layout_budget(500.0, true);
        assert!(
            default_gap >= 70.0,
            "expected generous top-bar drag area at 500pt, got {default_gap}"
        );
    }

    #[test]
    fn field_row_widths_accommodate_ascii_text_and_copy_at_420() {
        // At 420pt window: 420 - 24 (panel margin) - 24 (card margin) = 372pt card inner width
        let (key_w, val_w) = field_row_widths(372.0, false);
        assert!(key_w >= 96.0, "key column too narrow for 'Character Set': {key_w}");
        assert!(val_w >= 180.0, "value column too narrow for single-line 'ASCII text': {val_w}");

        let (secret_key_w, secret_val_w) = field_row_widths(372.0, true);
        assert!(secret_key_w >= 96.0);
        assert!(secret_val_w >= 140.0);
    }
}
