//! Decorative viewfinder frames: built-in standalone frames (default: Pixel Magnifier)
//! plus hot-swappable custom PNG / folder-pack frames loaded from `frames/`.

use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, Pos2, Rect, Stroke, StrokeKind, TextureHandle,
    TextureOptions, Vec2,
};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

const ACCENT_CYAN: Color32 = Color32::from_rgb(56, 189, 248);
const ACCENT_EMERALD: Color32 = Color32::from_rgb(34, 197, 94);
const ACCENT_AMBER: Color32 = Color32::from_rgb(245, 158, 11);
const ACCENT_VIOLET: Color32 = Color32::from_rgb(187, 154, 247);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameVisualState {
    Scanning,
    Locked,
    Paused,
    Generating,
}

impl FrameVisualState {
    pub fn accent(self, custom_idle: Option<Color32>) -> Color32 {
        match self {
            Self::Scanning => custom_idle.unwrap_or(ACCENT_CYAN),
            Self::Locked => ACCENT_EMERALD,
            Self::Paused => ACCENT_AMBER,
            Self::Generating => ACCENT_VIOLET,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScaleMode {
    NineSlice,
    Stretch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropAnchor {
    BottomRight,
    BottomLeft,
    TopRight,
    TopLeft,
}

#[derive(Debug, Clone)]
pub struct CustomProp {
    pub image: RgbaSprite,
    pub anchor: PropAnchor,
    pub scale: f32,
    pub offset: [f32; 2],
    pub pixelated: bool,
}

#[derive(Debug, Clone)]
pub struct RgbaSprite {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

impl RgbaSprite {
    pub fn to_color_image(&self) -> ColorImage {
        ColorImage::from_rgba_unmultiplied([self.width, self.height], &self.rgba)
    }
}

#[derive(Debug, Clone)]
pub struct CustomFrameAsset {
    pub id: String,
    pub name: String,
    pub source_path: PathBuf,
    pub main_image: RgbaSprite,
    pub mode: ScaleMode,
    /// 9-slice border insets `[left, top, right, bottom]` in source pixels.
    pub slice_px: [u32; 4],
    /// Capture aperture inset `[left, top, right, bottom]` in logical points (optional override).
    pub aperture_pt: [f32; 4],
    pub pixelated: bool,
    pub pixel_scale: f32,
    pub accent: Option<Color32>,
    pub prop: Option<CustomProp>,
}

#[derive(Debug, Clone)]
pub enum FrameDefinition {
    BuiltinPixelMagnifier,
    BuiltinClassicReticle,
    Custom(CustomFrameAsset),
}

impl FrameDefinition {
    pub fn id(&self) -> &str {
        match self {
            Self::BuiltinPixelMagnifier => "builtin:pixel-magnifier",
            Self::BuiltinClassicReticle => "builtin:classic-reticle",
            Self::Custom(c) => &c.id,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::BuiltinPixelMagnifier => "Pixel Magnifier",
            Self::BuiltinClassicReticle => "Classic Reticle",
            Self::Custom(c) => &c.name,
        }
    }

    pub fn is_builtin(&self) -> bool {
        !matches!(self, Self::Custom(_))
    }
}

struct LoadedCustomTextures {
    frame_id: String,
    main_tex: TextureHandle,
    prop_tex: Option<TextureHandle>,
}

/// Manages built-in frames, discovered `frames/` skins, and cached GPU textures.
pub struct FrameLibrary {
    frames: Vec<FrameDefinition>,
    active_idx: usize,
    search_dirs: Vec<PathBuf>,
    primary_dir: PathBuf,
    magnifier_hand_tex: Option<TextureHandle>,
    custom_tex: Option<LoadedCustomTextures>,
    last_load_notice: Option<String>,
}

impl FrameLibrary {
    pub fn new() -> Self {
        let (primary_dir, search_dirs) = resolve_frame_dirs();
        let mut lib = Self {
            frames: Vec::new(),
            active_idx: 0,
            search_dirs,
            primary_dir,
            magnifier_hand_tex: None,
            custom_tex: None,
            last_load_notice: None,
        };
        lib.reload();
        lib
    }

    pub fn frames(&self) -> &[FrameDefinition] {
        &self.frames
    }

    pub fn active_idx(&self) -> usize {
        self.active_idx
    }

    pub fn active(&self) -> &FrameDefinition {
        self.frames
            .get(self.active_idx)
            .unwrap_or(&FrameDefinition::BuiltinPixelMagnifier)
    }

    pub fn primary_dir(&self) -> &Path {
        &self.primary_dir
    }

    pub fn last_load_notice(&self) -> Option<&str> {
        self.last_load_notice.as_deref()
    }

    pub fn select(&mut self, idx: usize) {
        if idx < self.frames.len() {
            self.active_idx = idx;
            self.custom_tex = None;
        }
    }

    /// Re-scan designated `frames/` folders while preserving the current selection if still present.
    pub fn reload(&mut self) -> usize {
        let prev_id = self.frames.get(self.active_idx).map(|f| f.id().to_string());
        self.custom_tex = None;
        self.last_load_notice = None;

        let mut list = vec![
            FrameDefinition::BuiltinPixelMagnifier,
            FrameDefinition::BuiltinClassicReticle,
        ];

        let mut loaded_custom = 0usize;
        let mut errors = Vec::new();
        let mut seen_ids = HashSet::new();

        for dir in &self.search_dirs {
            if !dir.is_dir() {
                continue;
            }
            let (found, errs) = scan_frames_in_dir(dir);
            for asset in found {
                if seen_ids.insert(asset.id.clone()) {
                    list.push(FrameDefinition::Custom(asset));
                    loaded_custom += 1;
                }
            }
            errors.extend(errs);
        }

        if !errors.is_empty() {
            self.last_load_notice = Some(format!(
                "Skipped {} invalid frame(s): {}",
                errors.len(),
                errors[0]
            ));
        }

        self.frames = list;
        self.active_idx = prev_id
            .and_then(|id| self.frames.iter().position(|f| f.id() == id))
            .unwrap_or(0);
        loaded_custom
    }

    /// Ensure the designated `frames/` folder exists (with a quick guide) and return its path.
    pub fn ensure_frames_dir(&self) -> Result<PathBuf, String> {
        fs::create_dir_all(&self.primary_dir)
            .map_err(|e| format!("Could not create {}: {e}", self.primary_dir.display()))?;
        let readme = self.primary_dir.join("README.txt");
        if !readme.exists() {
            let _ = fs::write(&readme, FRAMES_README_TEXT);
        }
        Ok(self.primary_dir.clone())
    }

    /// Compute the inner transparent capture rectangle inside `viewfinder_rect`
    /// so the barcode decoder focuses cleanly on the clear lens opening.
    pub fn capture_aperture(&self, viewfinder_rect: Rect) -> Rect {
        let inner = match self.active() {
            FrameDefinition::BuiltinPixelMagnifier => {
                // Use the exact snapped inner edge of the 5*px metallic/brass rim so
                // capture matches the rendered transparent glass opening with zero mismatch.
                match magnifier_layout(viewfinder_rect) {
                    Some(layout) => layout.inner_aperture,
                    None => viewfinder_rect.shrink(4.0),
                }
            }
            FrameDefinition::BuiltinClassicReticle => viewfinder_rect.shrink(4.0),
            FrameDefinition::Custom(c) => Rect::from_min_max(
                Pos2::new(
                    viewfinder_rect.min.x + c.aperture_pt[0],
                    viewfinder_rect.min.y + c.aperture_pt[1],
                ),
                Pos2::new(
                    viewfinder_rect.max.x - c.aperture_pt[2],
                    viewfinder_rect.max.y - c.aperture_pt[3],
                ),
            ),
        };

        if inner.width() >= 24.0 && inner.height() >= 24.0 {
            inner
        } else {
            viewfinder_rect.shrink(4.0)
        }
    }

    /// Paint the active decorative frame around the transparent viewfinder.
    pub fn paint_frame_with_pulse(
        &mut self,
        ctx: &egui::Context,
        painter: &egui::Painter,
        viewfinder_rect: Rect,
        state: FrameVisualState,
        lock_pulse: f32,
    ) {
        match self.active().clone() {
            FrameDefinition::BuiltinPixelMagnifier => {
                let hand_tex = self.magnifier_hand_tex.get_or_insert_with(|| {
                    let sprite = build_pixel_magnifier_hand_sprite();
                    ctx.load_texture(
                        "myqr_builtin_pixel_hand",
                        sprite.to_color_image(),
                        TextureOptions::NEAREST,
                    )
                });
                paint_pixel_magnifier_frame(painter, viewfinder_rect, state, lock_pulse, hand_tex);
            }
            FrameDefinition::BuiltinClassicReticle => {
                paint_classic_reticle_frame(painter, viewfinder_rect, state);
            }
            FrameDefinition::Custom(asset) => {
                self.ensure_custom_textures(ctx, &asset);
                if let Some(loaded) = &self.custom_tex {
                    paint_custom_frame(painter, viewfinder_rect, state, &asset, loaded);
                }
            }
        }
    }

    fn ensure_custom_textures(&mut self, ctx: &egui::Context, asset: &CustomFrameAsset) {
        if self
            .custom_tex
            .as_ref()
            .is_some_and(|t| t.frame_id == asset.id)
        {
            return;
        }
        let main_opts = if asset.pixelated {
            TextureOptions::NEAREST
        } else {
            TextureOptions::LINEAR
        };
        let main_tex = ctx.load_texture(
            format!("myqr_custom_frame_{}", asset.id),
            asset.main_image.to_color_image(),
            main_opts,
        );
        let prop_tex = asset.prop.as_ref().map(|p| {
            let popts = if p.pixelated {
                TextureOptions::NEAREST
            } else {
                TextureOptions::LINEAR
            };
            ctx.load_texture(
                format!("myqr_custom_prop_{}", asset.id),
                p.image.to_color_image(),
                popts,
            )
        });
        self.custom_tex = Some(LoadedCustomTextures {
            frame_id: asset.id.clone(),
            main_tex,
            prop_tex,
        });
    }
}

/// Resolve designated `frames/` folders:
/// - `<exe_dir>/frames` (portable alongside `myqr.exe`)
/// - `<cwd>/frames` (convenient when running via `cargo run` or from project folder)
fn resolve_frame_dirs() -> (PathBuf, Vec<PathBuf>) {
    let mut dirs = Vec::new();
    let exe_frames = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("frames")));
    let cwd_frames = std::env::current_dir().ok().map(|d| d.join("frames"));

    // Prefer `./frames` if it already exists in the working directory; otherwise `<exe_dir>/frames`.
    let primary = match (&cwd_frames, &exe_frames) {
        (Some(cwd), _) if cwd.is_dir() => cwd.clone(),
        (_, Some(exe)) => exe.clone(),
        (Some(cwd), None) => cwd.clone(),
        (None, None) => PathBuf::from("frames"),
    };

    if let Some(d) = exe_frames {
        dirs.push(d);
    }
    if let Some(d) = cwd_frames {
        if !dirs.iter().any(|existing| same_path(existing, &d)) {
            dirs.push(d);
        }
    }
    if dirs.is_empty() {
        dirs.push(primary.clone());
    }

    (primary, dirs)
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a == b,
    }
}

/// Scan one `frames/` directory for drop-in `.png` files and folder packs (`<name>/frame.png`).
pub fn scan_frames_in_dir(dir: &Path) -> (Vec<CustomFrameAsset>, Vec<String>) {
    let mut assets = Vec::new();
    let mut errors = Vec::new();

    let Ok(entries) = fs::read_dir(dir) else {
        return (assets, errors);
    };

    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();

    for path in paths {
        if path.is_file() && is_png(&path) {
            match load_single_png_frame(&path) {
                Ok(asset) => assets.push(asset),
                Err(e) => errors.push(format!("{}: {e}", file_label(&path))),
            }
        } else if path.is_dir() {
            if let Some(res) = load_folder_pack_frame(&path) {
                match res {
                    Ok(asset) => assets.push(asset),
                    Err(e) => errors.push(format!("{}: {e}", file_label(&path))),
                }
            }
        }
    }

    (assets, errors)
}

fn is_png(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
}

fn file_label(path: &Path) -> String {
    path.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("frame")
        .to_string()
}

fn prettify_stem(path: &Path) -> String {
    let raw = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Custom Frame");
    raw.split(['_', '-'])
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn load_rgba_png(path: &Path) -> Result<RgbaSprite, String> {
    let img = image::open(path).map_err(|e| format!("PNG decode failed: {e}"))?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w < 4 || h < 4 {
        return Err("image is smaller than 4x4 px".to_string());
    }
    Ok(RgbaSprite {
        width: w as usize,
        height: h as usize,
        rgba: rgba.into_raw(),
    })
}

fn load_single_png_frame(path: &Path) -> Result<CustomFrameAsset, String> {
    let sprite = load_rgba_png(path)?;
    let pixelated = sprite.width <= 256 && sprite.height <= 256;
    let pixel_scale = if sprite.width <= 96 && sprite.height <= 96 {
        3.0
    } else if pixelated {
        2.0
    } else {
        1.0
    };

    let auto_slice = detect_transparent_borders(&sprite);
    let (mode, slice_px, aperture_pt) = match auto_slice {
        Some(borders) => {
            let ap = [
                borders[0] as f32 * pixel_scale,
                borders[1] as f32 * pixel_scale,
                borders[2] as f32 * pixel_scale,
                borders[3] as f32 * pixel_scale,
            ];
            (ScaleMode::NineSlice, borders, ap)
        }
        None => (ScaleMode::Stretch, [0, 0, 0, 0], [4.0, 4.0, 4.0, 4.0]),
    };

    let name = prettify_stem(path);
    let id = format!("custom:file:{}", file_label(path).to_lowercase());

    Ok(CustomFrameAsset {
        id,
        name,
        source_path: path.to_path_buf(),
        main_image: sprite,
        mode,
        slice_px,
        aperture_pt,
        pixelated,
        pixel_scale,
        accent: None,
        prop: None,
    })
}

fn load_folder_pack_frame(dir: &Path) -> Option<Result<CustomFrameAsset, String>> {
    let manifest_path = dir.join("frame.json");
    let main_png = if dir.join("frame.png").is_file() {
        dir.join("frame.png")
    } else {
        // Fallback: first .png in the folder if `frame.png` wasn't named literally.
        let mut pngs: Vec<PathBuf> = fs::read_dir(dir)
            .ok()?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && is_png(p))
            .collect();
        pngs.sort();
        pngs.into_iter().next()?
    };

    Some(load_folder_pack_inner(dir, &main_png, &manifest_path))
}

fn load_folder_pack_inner(
    dir: &Path,
    main_png: &Path,
    manifest_path: &Path,
) -> Result<CustomFrameAsset, String> {
    let mut asset = load_single_png_frame(main_png)?;
    asset.name = prettify_stem(dir);
    asset.id = format!("custom:pack:{}", file_label(dir).to_lowercase());
    asset.source_path = dir.to_path_buf();

    if manifest_path.is_file() {
        let text =
            fs::read_to_string(manifest_path).map_err(|e| format!("read frame.json: {e}"))?;
        let cfg = parse_frame_manifest(&text)?;
        if let Some(name) = cfg.name {
            asset.name = name;
        }
        if let Some(pixelated) = cfg.pixelated {
            asset.pixelated = pixelated;
        }
        if let Some(scale) = cfg.pixel_scale {
            asset.pixel_scale = scale.clamp(0.25, 8.0);
        }
        if let Some(mode) = cfg.mode {
            asset.mode = mode;
        }
        if let Some(slice) = cfg.slice {
            asset.slice_px = slice;
            if cfg.aperture.is_none() {
                asset.aperture_pt = [
                    slice[0] as f32 * asset.pixel_scale,
                    slice[1] as f32 * asset.pixel_scale,
                    slice[2] as f32 * asset.pixel_scale,
                    slice[3] as f32 * asset.pixel_scale,
                ];
            }
        }
        if let Some(aperture) = cfg.aperture {
            asset.aperture_pt = aperture;
        }
        if let Some(accent) = cfg.accent {
            asset.accent = Some(accent);
        }
        if let Some(prop_file) = cfg.prop_file {
            let prop_path = dir.join(&prop_file);
            let prop_img = load_rgba_png(&prop_path)
                .map_err(|e| format!("prop '{prop_file}': {e}"))?;
            asset.prop = Some(CustomProp {
                image: prop_img,
                anchor: cfg.prop_anchor.unwrap_or(PropAnchor::BottomRight),
                scale: cfg.prop_scale.unwrap_or(asset.pixel_scale).clamp(0.25, 8.0),
                offset: cfg.prop_offset.unwrap_or([0.0, 0.0]),
                pixelated: asset.pixelated,
            });
        }
    }

    Ok(asset)
}

/// Inspect a frame PNG's alpha channel to automatically detect the central transparent
/// window opening and derive exact 9-slice border thicknesses `[left, top, right, bottom]`.
pub fn detect_transparent_borders(sprite: &RgbaSprite) -> Option<[u32; 4]> {
    let w = sprite.width;
    let h = sprite.height;
    let cx = w / 2;
    let cy = h / 2;

    let alpha = |x: usize, y: usize| -> u8 { sprite.rgba[(y * w + x) * 4 + 3] };

    // Center must be transparent (alpha < 16) to be a cutout frame.
    if alpha(cx, cy) >= 16 {
        return None;
    }

    // Cast rays outward from center to find the opaque frame walls.
    let mut left_wall = 0usize;
    for x in (0..cx).rev() {
        if alpha(x, cy) >= 16 {
            left_wall = x + 1;
            break;
        }
    }
    let mut right_wall = w;
    for x in cx..w {
        if alpha(x, cy) >= 16 {
            right_wall = x;
            break;
        }
    }
    let mut top_wall = 0usize;
    for y in (0..cy).rev() {
        if alpha(cx, y) >= 16 {
            top_wall = y + 1;
            break;
        }
    }
    let mut bottom_wall = h;
    for y in cy..h {
        if alpha(cx, y) >= 16 {
            bottom_wall = y;
            break;
        }
    }

    let left = left_wall as u32;
    let top = top_wall as u32;
    let right = (w.saturating_sub(right_wall)) as u32;
    let bottom = (h.saturating_sub(bottom_wall)) as u32;

    if left + right >= w as u32 || top + bottom >= h as u32 {
        return None;
    }
    if left == 0 && top == 0 && right == 0 && bottom == 0 {
        return None;
    }

    // Add 1px safety margin into corners if room exists so corner decorations don't stretch.
    Some([left, top, right, bottom])
}

#[derive(Default)]
struct FrameManifest {
    name: Option<String>,
    mode: Option<ScaleMode>,
    slice: Option<[u32; 4]>,
    aperture: Option<[f32; 4]>,
    pixelated: Option<bool>,
    pixel_scale: Option<f32>,
    accent: Option<Color32>,
    prop_file: Option<String>,
    prop_anchor: Option<PropAnchor>,
    prop_scale: Option<f32>,
    prop_offset: Option<[f32; 2]>,
}

/// Lightweight, dependency-free parser for flat `frame.json` manifests.
fn parse_frame_manifest(input: &str) -> Result<FrameManifest, String> {
    let mut m = FrameManifest::default();

    if let Some(s) = extract_json_string(input, "name") {
        m.name = Some(s);
    }
    if let Some(s) = extract_json_string(input, "mode") {
        m.mode = match s.to_ascii_lowercase().as_str() {
            "nine_slice" | "9slice" | "9-slice" => Some(ScaleMode::NineSlice),
            "stretch" => Some(ScaleMode::Stretch),
            _ => None,
        };
    }
    if let Some(b) = extract_json_bool(input, "pixelated") {
        m.pixelated = Some(b);
    }
    if let Some(n) = extract_json_f32(input, "pixel_scale") {
        m.pixel_scale = Some(n);
    }
    if let Some(arr) = extract_json_f32_array(input, "slice") {
        if arr.len() == 4 {
            m.slice = Some([
                arr[0].max(0.0) as u32,
                arr[1].max(0.0) as u32,
                arr[2].max(0.0) as u32,
                arr[3].max(0.0) as u32,
            ]);
        }
    }
    if let Some(arr) = extract_json_f32_array(input, "aperture") {
        if arr.len() == 4 {
            m.aperture = Some([
                arr[0].max(0.0),
                arr[1].max(0.0),
                arr[2].max(0.0),
                arr[3].max(0.0),
            ]);
        }
    }
    if let Some(hex) = extract_json_string(input, "accent") {
        if let Some(c) = parse_hex_color(&hex) {
            m.accent = Some(c);
        }
    }
    if let Some(file) = extract_json_string(input, "prop_file") {
        if !file.is_empty() {
            m.prop_file = Some(file);
        }
    }
    if let Some(anchor) = extract_json_string(input, "prop_anchor") {
        m.prop_anchor = match anchor.to_ascii_lowercase().as_str() {
            "bottom_right" | "br" => Some(PropAnchor::BottomRight),
            "bottom_left" | "bl" => Some(PropAnchor::BottomLeft),
            "top_right" | "tr" => Some(PropAnchor::TopRight),
            "top_left" | "tl" => Some(PropAnchor::TopLeft),
            _ => None,
        };
    }
    if let Some(scale) = extract_json_f32(input, "prop_scale") {
        m.prop_scale = Some(scale);
    }
    if let Some(arr) = extract_json_f32_array(input, "prop_offset") {
        if arr.len() == 2 {
            m.prop_offset = Some([arr[0], arr[1]]);
        }
    }

    Ok(m)
}

fn find_json_value<'a>(json: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let pos = json.find(&needle)?;
    let rest = &json[pos + needle.len()..];
    let colon = rest.find(':')?;
    Some(rest[colon + 1..].trim_start())
}

fn extract_json_string(json: &str, key: &str) -> Option<String> {
    let rest = find_json_value(json, key)?;
    let inner = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut escaped = false;
    for ch in inner.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

fn extract_json_bool(json: &str, key: &str) -> Option<bool> {
    let rest = find_json_value(json, key)?;
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

fn extract_json_f32(json: &str, key: &str) -> Option<f32> {
    let rest = find_json_value(json, key)?;
    let token: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.'))
        .collect();
    token.parse().ok()
}

fn extract_json_f32_array(json: &str, key: &str) -> Option<Vec<f32>> {
    let rest = find_json_value(json, key)?;
    let inner = rest.strip_prefix('[')?;
    let end = inner.find(']')?;
    let body = &inner[..end];
    let mut nums = Vec::new();
    for part in body.split(',') {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        nums.push(trimmed.parse::<f32>().ok()?);
    }
    Some(nums)
}

fn parse_hex_color(hex: &str) -> Option<Color32> {
    let s = hex.trim().trim_start_matches('#');
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some(Color32::from_rgb(r, g, b))
}

// ============================================================================
// Built-in Frame #1 (Default): Pixel-Art Hand Holding a Magnifying Glass!
// ============================================================================

const HAND_SPRITE_DIM: usize = 28;
const HAND_COLLAR_OVERLAP_PX: f32 = 8.0;
const RIM_THICKNESS_PX: f32 = 5.0;
const CORNER_ARC_PX: usize = 14;

// Detective's antique brass & steel pixel-art magnifier palette
const MAG_INK: Color32 = Color32::from_rgb(14, 17, 26); // #0E111A crisp dark ink
const MAG_BRASS_SPEC: Color32 = Color32::from_rgb(255, 227, 138); // #FFE38A top/left specular
const MAG_BRASS_HI: Color32 = Color32::from_rgb(243, 186, 75); // #F3BA4B bright gold
const MAG_BRASS_MID: Color32 = Color32::from_rgb(201, 132, 37); // #C98425 mid brass
const MAG_BRASS_DEEP: Color32 = Color32::from_rgb(132, 78, 20); // #844E14 deep bronze
const MAG_STEEL_HI: Color32 = Color32::from_rgb(220, 231, 246); // #DCE7F6 bright steel bevel
const MAG_STEEL_MID: Color32 = Color32::from_rgb(138, 157, 184); // #8A9DB8 mid steel
const MAG_STEEL_SH: Color32 = Color32::from_rgb(74, 89, 115); // #4A5973 shaded steel

/// 14x14 mathematically symmetric quarter-circle corner curve (5-px thick rim).
/// Joins the 5-px straight rims (`# A B S #`) seamlessly with zero jogs.
#[rustfmt::skip]
const MAG_CORNER_14: [&str; CORNER_ARC_PX] = [
    "..........####",
    "........##AAAA",
    "......##AAABBB",
    ".....#AABBBSSS",
    "....#AABSSS###",
    "...#AABSS##...",
    "..#AABS##.....",
    "..#ABS##......",
    ".#ABSS#.......",
    ".#ABS#........",
    "#AABS#........",
    "#ABS#.........",
    "#ABS#.........",
    "#ABS#.........",
];

/// Unified single-source-of-truth geometry for the Pixel Magnifier frame so the rim,
/// hand sprite, and capture aperture share one exact pixel grid (`px`) with zero mixels
/// and zero overflow past `viewfinder_rect`.
#[derive(Debug, Clone, Copy)]
pub struct MagnifierLayout {
    pub px: f32,
    pub lens_rect: Rect,
    pub inner_aperture: Rect,
    pub hand_rect: Rect,
}

/// Choose ONE integer pixel size (`px`) shared by both the procedural rim and the hand sprite.
pub fn pixel_magnifier_unit(viewfinder_rect: Rect) -> f32 {
    if viewfinder_rect.width() >= 280.0 && viewfinder_rect.height() >= 210.0 {
        3.0
    } else {
        2.0
    }
}

/// Compute exact pixel-grid-aligned lens, aperture, and hand sprite rectangles inside `viewfinder_rect`.
pub fn magnifier_layout(viewfinder_rect: Rect) -> Option<MagnifierLayout> {
    let preferred_px = pixel_magnifier_unit(viewfinder_rect);
    let candidates: &[f32] = if preferred_px > 2.5 {
        &[3.0, 2.0]
    } else {
        &[2.0]
    };

    let exterior_px = HAND_SPRITE_DIM as f32 - HAND_COLLAR_OVERLAP_PX;
    let min_lens_px = (CORNER_ARC_PX as f32 * 2.0).max(22.0);

    for &px in candidates {
        let exterior_pt = exterior_px * px;
        let x0 = ((viewfinder_rect.min.x + 6.0) / px).ceil() * px;
        let y0 = ((viewfinder_rect.min.y + 6.0) / px).ceil() * px;
        let max_x1 = viewfinder_rect.max.x - 2.0 - exterior_pt;
        let max_y1 = viewfinder_rect.max.y - 2.0 - exterior_pt;
        let x1 = (max_x1 / px).floor() * px;
        let y1 = (max_y1 / px).floor() * px;

        if x1 - x0 >= min_lens_px * px && y1 - y0 >= min_lens_px * px {
            let lens_rect = Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1));
            let rim = RIM_THICKNESS_PX * px;
            let inner_aperture = Rect::from_min_max(
                Pos2::new(x0 + rim, y0 + rim),
                Pos2::new(x1 - rim, y1 - rim),
            );
            let attach_min = Pos2::new(
                x1 - HAND_COLLAR_OVERLAP_PX * px,
                y1 - HAND_COLLAR_OVERLAP_PX * px,
            );
            let hand_size = Vec2::splat(HAND_SPRITE_DIM as f32 * px);
            let hand_rect = Rect::from_min_size(attach_min, hand_size);
            return Some(MagnifierLayout {
                px,
                lens_rect,
                inner_aperture,
                hand_rect,
            });
        }
    }

    None
}

/// Emit every procedural pixel-block rectangle of the Pixel Magnifier rim, corners, glass glint,
/// status jewel, and pixel-stepped inner reticles into `emit(min_x, min_y, max_x, max_y, color)`.
/// Shared by both the live egui painter and the offline preview PNG renderer.
fn emit_pixel_magnifier_blocks(
    layout: MagnifierLayout,
    state: FrameVisualState,
    lock_pulse: f32,
    mut emit: impl FnMut(f32, f32, f32, f32, Color32),
) {
    let px = layout.px;
    let accent = state.accent(None);
    let x0 = layout.lens_rect.min.x;
    let y0 = layout.lens_rect.min.y;
    let x1 = layout.lens_rect.max.x;
    let y1 = layout.lens_rect.max.y;
    let c = CORNER_ARC_PX as f32 * px;

    // 4 Straight Rim Segments connecting the 14x14 rounded pixel arcs (5-px thick)
    // TOP RIM (lit from top-left: specular gold -> bright gold -> bright steel)
    emit(x0 + c, y0, x1 - c, y0 + px, MAG_INK);
    emit(x0 + c, y0 + px, x1 - c, y0 + 2.0 * px, MAG_BRASS_SPEC);
    emit(x0 + c, y0 + 2.0 * px, x1 - c, y0 + 3.0 * px, MAG_BRASS_HI);
    emit(x0 + c, y0 + 3.0 * px, x1 - c, y0 + 4.0 * px, MAG_STEEL_HI);
    emit(x0 + c, y0 + 4.0 * px, x1 - c, y0 + 5.0 * px, MAG_INK);

    // BOTTOM RIM (shaded: deep bronze -> mid brass -> shaded steel)
    emit(x0 + c, y1 - px, x1 - c, y1, MAG_INK);
    emit(x0 + c, y1 - 2.0 * px, x1 - c, y1 - px, MAG_BRASS_DEEP);
    emit(x0 + c, y1 - 3.0 * px, x1 - c, y1 - 2.0 * px, MAG_BRASS_MID);
    emit(x0 + c, y1 - 4.0 * px, x1 - c, y1 - 3.0 * px, MAG_STEEL_SH);
    emit(x0 + c, y1 - 5.0 * px, x1 - c, y1 - 4.0 * px, MAG_INK);

    // LEFT RIM (lit: specular gold -> bright gold -> bright steel)
    emit(x0, y0 + c, x0 + px, y1 - c, MAG_INK);
    emit(x0 + px, y0 + c, x0 + 2.0 * px, y1 - c, MAG_BRASS_SPEC);
    emit(x0 + 2.0 * px, y0 + c, x0 + 3.0 * px, y1 - c, MAG_BRASS_HI);
    emit(x0 + 3.0 * px, y0 + c, x0 + 4.0 * px, y1 - c, MAG_STEEL_HI);
    emit(x0 + 4.0 * px, y0 + c, x0 + 5.0 * px, y1 - c, MAG_INK);

    // RIGHT RIM (shaded: deep bronze -> mid brass -> shaded steel)
    emit(x1 - px, y0 + c, x1, y1 - c, MAG_INK);
    emit(x1 - 2.0 * px, y0 + c, x1 - px, y1 - c, MAG_BRASS_DEEP);
    emit(x1 - 3.0 * px, y0 + c, x1 - 2.0 * px, y1 - c, MAG_BRASS_MID);
    emit(x1 - 4.0 * px, y0 + c, x1 - 3.0 * px, y1 - c, MAG_STEEL_SH);
    emit(x1 - 5.0 * px, y0 + c, x1 - 4.0 * px, y1 - c, MAG_INK);

    // 4 Rounded 14x14 Stepped Pixel-Art Corners with directional brass & steel lighting
    let mut paint_corner = |cx: f32,
                            cy: f32,
                            flip_x: bool,
                            flip_y: bool,
                            brass_a: Color32,
                            brass_b: Color32,
                            steel: Color32| {
        for (ry, row) in MAG_CORNER_14.iter().enumerate() {
            for (rx, ch) in row.bytes().enumerate() {
                let col = match ch {
                    b'#' => MAG_INK,
                    b'A' => brass_a,
                    b'B' => brass_b,
                    b'S' => steel,
                    _ => continue,
                };
                let gx = if flip_x { CORNER_ARC_PX - 1 - rx } else { rx } as f32;
                let gy = if flip_y { CORNER_ARC_PX - 1 - ry } else { ry } as f32;
                let bx = cx + gx * px;
                let by = cy + gy * px;
                emit(bx, by, bx + px, by + px, col);
            }
        }
    };

    // Top-Left (brightest catch-light)
    paint_corner(
        x0,
        y0,
        false,
        false,
        MAG_BRASS_SPEC,
        MAG_BRASS_HI,
        MAG_STEEL_HI,
    );
    // Top-Right (warm mid transition)
    paint_corner(
        x1 - c,
        y0,
        true,
        false,
        MAG_BRASS_HI,
        MAG_BRASS_MID,
        MAG_STEEL_MID,
    );
    // Bottom-Left (warm mid transition)
    paint_corner(
        x0,
        y1 - c,
        false,
        true,
        MAG_BRASS_HI,
        MAG_BRASS_MID,
        MAG_STEEL_MID,
    );
    // Bottom-Right (deepest bronze shadow behind collar)
    paint_corner(
        x1 - c,
        y1 - c,
        true,
        true,
        MAG_BRASS_DEEP,
        MAG_BRASS_MID,
        MAG_STEEL_SH,
    );

    // --- Delicate Curved Glass Specular Glint hugging Top-Left Interior Curve ---
    // Hidden in Generating mode so nothing touches the QR quiet zone.
    if state != FrameVisualState::Generating {
        let glint_hi = Color32::from_rgba_unmultiplied(255, 255, 255, 110);
        let glint_soft = Color32::from_rgba_unmultiplied(200, 240, 255, 55);
        for &(gx, gy, col) in &[
            (6.0, 12.0, glint_soft),
            (6.0, 11.0, glint_hi),
            (7.0, 10.0, glint_hi),
            (8.0, 9.0, glint_hi),
            (9.0, 8.0, glint_hi),
            (10.0, 7.0, glint_hi),
            (11.0, 6.0, glint_hi),
            (12.0, 6.0, glint_soft),
            (8.0, 11.0, glint_soft),
            (9.0, 10.0, glint_soft),
            (10.0, 9.0, glint_soft),
            (11.0, 8.0, glint_soft),
        ] {
            emit(
                x0 + gx * px,
                y0 + gy * px,
                x0 + (gx + 1.0) * px,
                y0 + (gy + 1.0) * px,
                col,
            );
        }
    }

    // --- Top-Center Status Jewel (10x5 px) inset smoothly into the top rim ---
    let mid_x = (((x0 + x1) * 0.5) / px).round() * px;
    // Outer dark housing
    emit(mid_x - 5.0 * px, y0, mid_x + 5.0 * px, y0 + 5.0 * px, MAG_INK);
    // Subtle steel side clasps
    emit(
        mid_x - 4.0 * px,
        y0 + px,
        mid_x - 3.0 * px,
        y0 + 4.0 * px,
        MAG_STEEL_MID,
    );
    emit(
        mid_x + 3.0 * px,
        y0 + px,
        mid_x + 4.0 * px,
        y0 + 4.0 * px,
        MAG_STEEL_MID,
    );
    // Vivid status gem core (6x3 px)
    emit(
        mid_x - 3.0 * px,
        y0 + px,
        mid_x + 3.0 * px,
        y0 + 4.0 * px,
        accent,
    );
    // Bright top bevel & 1-px white specular glint inside the gem
    emit(
        mid_x - 3.0 * px,
        y0 + px,
        mid_x + 3.0 * px,
        y0 + 2.0 * px,
        Color32::from_rgba_unmultiplied(255, 255, 255, 85),
    );
    emit(
        mid_x - 2.0 * px,
        y0 + px,
        mid_x - px,
        y0 + 2.0 * px,
        Color32::from_rgba_unmultiplied(255, 255, 255, 235),
    );

    // --- Pixel-Stepped Inner Corner Reticles (strictly on the `px` grid!) ---
    // Hidden in Generating mode so the QR code card has a clean quiet zone.
    if state == FrameVisualState::Generating {
        return;
    }

    // Subtle translucent cyan while scanning; vivid emerald + 220ms pulse when newly locked!
    let (ret_col, pulse_col) = match state {
        FrameVisualState::Scanning | FrameVisualState::Generating => (
            Color32::from_rgba_unmultiplied(56, 189, 248, 120),
            None,
        ),
        FrameVisualState::Paused => (
            Color32::from_rgba_unmultiplied(245, 158, 11, 145),
            None,
        ),
        FrameVisualState::Locked => {
            let p = lock_pulse.clamp(0.0, 1.0);
            let core = Color32::from_rgba_unmultiplied(34, 197, 94, (220.0 + 35.0 * p) as u8);
            let glow = if p > 0.01 {
                Some(Color32::from_rgba_unmultiplied(
                    134,
                    239,
                    172,
                    (145.0 * p) as u8,
                ))
            } else {
                None
            };
            (core, glow)
        }
    };

    // Place 4 crisp L-shaped pixel corner brackets inside the inner aperture, well clear of
    // both the 14x14 curved rim walls and the top-left glass specular glint.
    let ap = layout.inner_aperture;
    let inset = 7.0 * px;
    let arm = 4.0 * px;
    if ap.width() > (inset + arm) * 2.0 + 4.0 * px && ap.height() > (inset + arm) * 2.0 + 4.0 * px
    {
        let rx0 = ap.min.x + inset;
        let ry0 = ap.min.y + inset;
        let rx1 = ap.max.x - inset;
        let ry1 = ap.max.y - inset;

        let mut draw_bracket = |bx: f32, by: f32, dx: f32, dy: f32, color: Color32| {
            // Horizontal bar (arm x 1px)
            let hx0 = if dx > 0.0 { bx } else { bx - arm };
            let hx1 = if dx > 0.0 { bx + arm } else { bx };
            let hy0 = if dy > 0.0 { by } else { by - px };
            let hy1 = if dy > 0.0 { by + px } else { by };
            emit(hx0, hy0, hx1, hy1, color);

            // Vertical bar (1px x arm)
            let vx0 = if dx > 0.0 { bx } else { bx - px };
            let vx1 = if dx > 0.0 { bx + px } else { bx };
            let vy0 = if dy > 0.0 { by } else { by - arm };
            let vy1 = if dy > 0.0 { by + arm } else { by };
            emit(vx0, vy0, vx1, vy1, color);
        };

        if let Some(glow) = pulse_col {
            // Soft outer halo 1px outward during the 220ms lock flash
            draw_bracket(rx0 - px, ry0 - px, 1.0, 1.0, glow);
            draw_bracket(rx1 + px, ry0 - px, -1.0, 1.0, glow);
            draw_bracket(rx0 - px, ry1 + px, 1.0, -1.0, glow);
            draw_bracket(rx1 + px, ry1 + px, -1.0, -1.0, glow);
        }

        draw_bracket(rx0, ry0, 1.0, 1.0, ret_col);
        draw_bracket(rx1, ry0, -1.0, 1.0, ret_col);
        draw_bracket(rx0, ry1, 1.0, -1.0, ret_col);
        draw_bracket(rx1, ry1, -1.0, -1.0, ret_col);
    }
}

fn paint_pixel_magnifier_frame(
    painter: &egui::Painter,
    rect: Rect,
    state: FrameVisualState,
    lock_pulse: f32,
    hand_tex: &TextureHandle,
) {
    let Some(layout) = magnifier_layout(rect) else {
        paint_classic_reticle_frame(painter, rect, state);
        return;
    };

    emit_pixel_magnifier_blocks(layout, state, lock_pulse, |min_x, min_y, max_x, max_y, col| {
        if max_x > min_x && max_y > min_y {
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(min_x, min_y), Pos2::new(max_x, max_y)),
                CornerRadius::ZERO,
                col,
            );
        }
    });

    // Paint the 28x28 pixel-art hand gripping the magnifier handle at the EXACT same `px` scale!
    painter.image(
        hand_tex.id(),
        layout.hand_rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// Hand-crafted 28x28 pixel-art sprite anchored by its top-left brass collar `(0, 0)` onto the
/// bottom-right curve of the magnifier rim:
/// brass ferrule -> mahogany wood handle -> chunky 16-bit hand (thumb + 4 curled fingers) ->
/// wooden handle butt + brass end-cap peeking out under the pinky -> white cuff -> cobalt sleeve.
pub fn build_pixel_magnifier_hand_sprite() -> RgbaSprite {
    // 28 columns x 28 rows.
    //  '.' = transparent
    //  'K' = crisp dark ink (#0E111A)
    //  'H' = brass specular (#FFE38A)
    //  'G' = bright gold (#F3BA4B)
    //  'g' = mid brass (#C98425)
    //  'r' = deep bronze (#844E14)
    //  'W' = mahogany highlight (#C67247)
    //  'w' = mahogany mid (#8E482A)
    //  'd' = mahogany shadow (#562816)
    //  'S' = skin highlight (#FFE1C6)
    //  's' = skin mid (#F3B78A)
    //  't' = skin shade (#D4885B)
    //  'u' = finger crease / deep skin shade (#995332)
    //  'C' = crisp white shirt cuff (#F1F5FA)
    //  'c' = shaded white cuff (#CBD5E1)
    //  'B' = cobalt sleeve highlight (#3B82F6)
    //  'b' = cobalt sleeve mid (#2563EB)
    //  'n' = cobalt sleeve shadow (#1E3A8A)
    #[rustfmt::skip]
    const ART: [&str; HAND_SPRITE_DIM] = [
        "...KKK......................",
        "..KHHGKK....................",
        ".KHHGGgK....................",
        ".KHGggrWK...................",
        ".KgrWWwdK...................",
        "..KWWwwdK...................",
        "...KWWwwdK..KKKK............",
        "....KWWwwdKKSSssKK..........",
        ".....KwwdKKSSsssttK.........",
        "....KKKwdKSSssssttuK........",
        "...KSSssKKSSsssttttuK.......",
        "...KssstKsssttuKSSssK.......",
        "....KttuKsttuKKSSssstK......",
        "....KSSsuKKKKSSssstttK......",
        "....KsssttuKSSsssttttK......",
        ".....KttttuKSSsssttttKK.....",
        ".....KSSstuKSSssstttKCCK....",
        "......KsstuKsssttttKCCcBK...",
        ".......KttuKstttttKCCcBBbK..",
        "........KKwKttttKKCCcBBbbnK.",
        "........KWwwKttKKccBBbbnnnK.",
        ".........KwwdKKKccBBbbnnnnK.",
        "..........KwdGKccBBbbnnnnK..",
        "...........KGgrKBBbbnnnnK...",
        "............KrrKbbnnnnKK....",
        ".............KK.KnnnnK......",
        ".................KKKK.......",
        "............................",
    ];

    let h = ART.len();
    let w = ART[0].len();
    let mut rgba = vec![0u8; w * h * 4];

    for (y, row) in ART.iter().enumerate() {
        debug_assert_eq!(row.len(), w, "pixel art row {y} width mismatch");
        for (x, ch) in row.bytes().enumerate() {
            let color: [u8; 4] = match ch {
                b'K' => [14, 17, 26, 255],
                b'H' => [255, 227, 138, 255],
                b'G' => [243, 186, 75, 255],
                b'g' => [201, 132, 37, 255],
                b'r' => [132, 78, 20, 255],
                b'W' => [198, 114, 71, 255],
                b'w' => [142, 72, 42, 255],
                b'd' => [86, 40, 22, 255],
                b'S' => [255, 225, 198, 255],
                b's' => [243, 183, 138, 255],
                b't' => [212, 136, 91, 255],
                b'u' => [153, 83, 50, 255],
                b'C' => [241, 245, 250, 255],
                b'c' => [203, 213, 225, 255],
                b'B' => [59, 130, 246, 255],
                b'b' => [37, 99, 235, 255],
                b'n' => [30, 58, 138, 255],
                _ => [0, 0, 0, 0],
            };
            let idx = (y * w + x) * 4;
            rgba[idx..idx + 4].copy_from_slice(&color);
        }
    }

    RgbaSprite {
        width: w,
        height: h,
        rgba,
    }
}

// ============================================================================
// Built-in Frame #2: Classic Minimal Corner-Bracket Reticle
// ============================================================================

fn paint_classic_reticle_frame(
    painter: &egui::Painter,
    rect: Rect,
    state: FrameVisualState,
) {
    let accent = state.accent(None);
    painter.rect_stroke(
        rect.shrink(1.0),
        CornerRadius::ZERO,
        Stroke::new(2.0, accent.gamma_multiply(0.85)),
        StrokeKind::Inside,
    );

    let r = rect.shrink(5.0);
    let len = (r.width().min(r.height()) * 0.14).clamp(14.0, 28.0);
    let stroke = Stroke::new(3.0, accent);

    painter.line_segment([r.left_top(), r.left_top() + Vec2::new(len, 0.0)], stroke);
    painter.line_segment([r.left_top(), r.left_top() + Vec2::new(0.0, len)], stroke);
    painter.line_segment([r.right_top(), r.right_top() + Vec2::new(-len, 0.0)], stroke);
    painter.line_segment([r.right_top(), r.right_top() + Vec2::new(0.0, len)], stroke);
    painter.line_segment(
        [r.left_bottom(), r.left_bottom() + Vec2::new(len, 0.0)],
        stroke,
    );
    painter.line_segment(
        [r.left_bottom(), r.left_bottom() + Vec2::new(0.0, -len)],
        stroke,
    );
    painter.line_segment(
        [r.right_bottom(), r.right_bottom() + Vec2::new(-len, 0.0)],
        stroke,
    );
    painter.line_segment(
        [r.right_bottom(), r.right_bottom() + Vec2::new(0.0, -len)],
        stroke,
    );
}

// ============================================================================
// Swappable Custom PNG / Folder-Pack Frame Renderer (9-Slice + Anchored Props)
// ============================================================================

fn paint_custom_frame(
    painter: &egui::Painter,
    rect: Rect,
    state: FrameVisualState,
    asset: &CustomFrameAsset,
    loaded: &LoadedCustomTextures,
) {
    let tex_id = loaded.main_tex.id();
    let sw = asset.main_image.width as f32;
    let sh = asset.main_image.height as f32;

    match asset.mode {
        ScaleMode::Stretch => {
            painter.image(
                tex_id,
                rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        ScaleMode::NineSlice => {
            let [sl, st, sr, sb] = asset.slice_px;
            let scale = asset.pixel_scale;

            // Clamp display border thickness so slices never overlap when window is very small.
            let max_x = rect.width() * 0.45;
            let max_y = rect.height() * 0.45;
            let dl = (sl as f32 * scale).min(max_x);
            let dr = (sr as f32 * scale).min(max_x);
            let dt = (st as f32 * scale).min(max_y);
            let db = (sb as f32 * scale).min(max_y);

            let u0 = 0.0;
            let u1 = (sl as f32 / sw).clamp(0.0, 0.49);
            let u2 = (1.0 - sr as f32 / sw).clamp(0.51, 1.0);
            let u3 = 1.0;

            let v0 = 0.0;
            let v1 = (st as f32 / sh).clamp(0.0, 0.49);
            let v2 = (1.0 - sb as f32 / sh).clamp(0.51, 1.0);
            let v3 = 1.0;

            let xs = [rect.min.x, rect.min.x + dl, rect.max.x - dr, rect.max.x];
            let ys = [rect.min.y, rect.min.y + dt, rect.max.y - db, rect.max.y];
            let us = [u0, u1, u2, u3];
            let vs = [v0, v1, v2, v3];

            for row in 0..3 {
                for col in 0..3 {
                    // Keep center cell clear unless user explicitly painted semi-transparent glass.
                    let dst = Rect::from_min_max(
                        Pos2::new(xs[col], ys[row]),
                        Pos2::new(xs[col + 1], ys[row + 1]),
                    );
                    if dst.width() <= 0.1 || dst.height() <= 0.1 {
                        continue;
                    }
                    let uv = Rect::from_min_max(
                        Pos2::new(us[col], vs[row]),
                        Pos2::new(us[col + 1], vs[row + 1]),
                    );
                    painter.image(tex_id, dst, uv, Color32::WHITE);
                }
            }
        }
    }

    // Optional anchored prop sprite (e.g., hand, mascot paw, camera badge).
    if let (Some(prop), Some(prop_tex)) = (&asset.prop, &loaded.prop_tex) {
        let size = prop_tex.resolution_vec2() * prop.scale;
        let off = Vec2::new(prop.offset[0], prop.offset[1]);
        let pos = match prop.anchor {
            PropAnchor::BottomRight => Pos2::new(rect.max.x - size.x, rect.max.y - size.y) + off,
            PropAnchor::BottomLeft => Pos2::new(rect.min.x, rect.max.y - size.y) + off,
            PropAnchor::TopRight => Pos2::new(rect.max.x - size.x, rect.min.y) + off,
            PropAnchor::TopLeft => rect.min + off,
        };
        painter.image(
            prop_tex.id(),
            Rect::from_min_size(pos, size),
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }

    // Subtle status border pulse when locked or paused so custom frames still give clear feedback.
    if state != FrameVisualState::Scanning {
        let accent = state.accent(asset.accent);
        painter.rect_stroke(
            rect.shrink(1.0),
            CornerRadius::ZERO,
            Stroke::new(2.0, accent.gamma_multiply(0.85)),
            StrokeKind::Inside,
        );
    }
}

const FRAMES_README_TEXT: &str = r##"MyQR Swappable Frames Folder
============================

Drop custom viewfinder frames here and click "Reload" in MyQR's Frame menu!

Option 1: Quick Drop-In PNG
---------------------------
Put any transparent-center .png directly inside this folder, e.g.:
  frames/retro_tv.png

MyQR automatically detects the transparent center cutout, derives 9-slice
border margins so corners stay crisp while resizing, and enables pixel-art
nearest-neighbor scaling for images <= 256x256 px.

Option 2: Folder Pack (with optional frame.json & corner prop)
--------------------------------------------------------------
Create a subfolder like:
  frames/my_theme/
    frame.png        (border artwork with transparent center)
    prop.png         (optional anchored corner sprite, e.g., hand or mascot)
    frame.json       (optional settings)

Example frame.json:
{
  "name": "Retro Handheld",
  "mode": "nine_slice",
  "slice": [8, 8, 8, 8],
  "aperture": [16, 16, 16, 16],
  "pixelated": true,
  "pixel_scale": 2.0,
  "accent": "#38BDF8",
  "prop_file": "prop.png",
  "prop_anchor": "bottom_right",
  "prop_scale": 2.0,
  "prop_offset": [-4, -4]
}
"##;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_pixel_hand_sprite_is_valid() {
        let sprite = build_pixel_magnifier_hand_sprite();
        assert_eq!(sprite.width, HAND_SPRITE_DIM);
        assert_eq!(sprite.height, HAND_SPRITE_DIM);
        assert_eq!(sprite.rgba.len(), HAND_SPRITE_DIM * HAND_SPRITE_DIM * 4);

        let pixel = |x: usize, y: usize| -> [u8; 4] {
            let i = (y * sprite.width + x) * 4;
            [
                sprite.rgba[i],
                sprite.rgba[i + 1],
                sprite.rgba[i + 2],
                sprite.rgba[i + 3],
            ]
        };
        // Brass collar lug leaves (0,0)/(0,1)/(1,0) transparent so it never touches inner glass,
        // while bolting solidly onto the outer brass bevel with a dark outline and specular gold core.
        assert_eq!(pixel(0, 0)[3], 0, "inner-side corner must stay transparent");
        assert_eq!(pixel(3, 0)[3], 255, "collar outline should hug the outer rim");
        assert_eq!(pixel(3, 1), [255, 227, 138, 255], "brass specular ferrule lug");
        // Bottom row stays transparent so sprite never clips flush against bottom edge
        assert!(
            (0..HAND_SPRITE_DIM).all(|x| pixel(x, HAND_SPRITE_DIM - 1)[3] == 0),
            "bottom margin row should be transparent"
        );
        // Substantial opaque art & transparent backdrop
        let opaque = sprite.rgba.chunks_exact(4).filter(|p| p[3] == 255).count();
        let transparent = sprite.rgba.chunks_exact(4).filter(|p| p[3] == 0).count();
        assert!(opaque > 220, "expected substantial pixel art, got {opaque}");
        assert!(transparent > 220, "expected clear silhouette margin, got {transparent}");
    }

    #[test]
    fn pixel_magnifier_corner_arc_is_symmetric() {
        for y in 0..CORNER_ARC_PX {
            assert_eq!(MAG_CORNER_14[y].len(), CORNER_ARC_PX);
            for x in 0..CORNER_ARC_PX {
                assert_eq!(
                    MAG_CORNER_14[y].as_bytes()[x],
                    MAG_CORNER_14[x].as_bytes()[y],
                    "corner mismatch at ({x}, {y})"
                );
            }
        }
        // Straight-rim seam check on right edge (x = 13, y = 0..5)
        let seam: Vec<u8> = (0..5)
            .map(|y| MAG_CORNER_14[y].as_bytes()[CORNER_ARC_PX - 1])
            .collect();
        assert_eq!(seam.as_slice(), b"#ABS#");
    }

    #[test]
    fn pixel_magnifier_layout_zero_overflow_and_exact_aperture() {
        let lib = FrameLibrary::new();
        let cases = [
            (260.0_f32, 180.0_f32, 2.0_f32),
            (420.0, 154.0, 2.0),
            (420.0, 240.0, 3.0),
            (500.0, 332.0, 3.0),
            (960.0, 680.0, 3.0),
        ];

        for (w, h, expected_px) in cases {
            let vf = Rect::from_min_size(Pos2::new(0.0, 40.0), Vec2::new(w, h));
            let layout = magnifier_layout(vf).expect("magnifier layout should fit");
            assert_eq!(
                layout.px, expected_px,
                "unexpected px for viewfinder {w}x{h}"
            );
            // Zero mixels: hand sprite uses exact same `px` unit
            assert!((layout.hand_rect.width() - HAND_SPRITE_DIM as f32 * layout.px).abs() < 1e-4);
            assert!((layout.hand_rect.height() - HAND_SPRITE_DIM as f32 * layout.px).abs() < 1e-4);
            // Zero overflow: hand sprite fits strictly within viewfinder with >= 2pt margin
            assert!(
                layout.hand_rect.max.x <= vf.max.x - 1.99,
                "hand overflows right edge at {w}x{h}: {} > {}",
                layout.hand_rect.max.x,
                vf.max.x - 2.0
            );
            assert!(
                layout.hand_rect.max.y <= vf.max.y - 1.99,
                "hand overflows bottom edge at {w}x{h}: {} > {}",
                layout.hand_rect.max.y,
                vf.max.y - 2.0
            );
            // Exact aperture alignment: matches 5*px inner rim edge
            let expected_ap = layout.lens_rect.shrink(RIM_THICKNESS_PX * layout.px);
            assert_eq!(layout.inner_aperture, expected_ap);
            assert_eq!(lib.capture_aperture(vf), layout.inner_aperture);
        }
    }

    /// Generates an 880x600 (2x) visual self-check PNG of the Pixel Magnifier frame.
    /// Run explicitly via: `cargo test render_pixel_magnifier_preview_png -- --ignored`
    #[test]
    #[ignore]
    fn render_pixel_magnifier_preview_png() {
        let out_path = Path::new(
            r"C:\Users\Michael\AppData\Roaming\orca\chat-scratch\5811a1547339f65bec48c3ae6a5b5a63\myqr-pixel-magnifier-preview.png",
        );
        if let Some(parent) = out_path.parent() {
            fs::create_dir_all(parent).expect("create scratch dir");
        }

        let logical_w = 440usize;
        let logical_h = 300usize;
        let scale = 2usize;
        let img_w = (logical_w * scale) as u32;
        let img_h = (logical_h * scale) as u32;

        let mut img = image::RgbaImage::from_pixel(img_w, img_h, image::Rgba([15, 20, 30, 255]));

        let blend_rect =
            |img: &mut image::RgbaImage, x0: f32, y0: f32, x1: f32, y1: f32, c: Color32| {
                let ix0 = ((x0 * scale as f32).round() as i32).clamp(0, img_w as i32) as u32;
                let iy0 = ((y0 * scale as f32).round() as i32).clamp(0, img_h as i32) as u32;
                let ix1 = ((x1 * scale as f32).round() as i32).clamp(0, img_w as i32) as u32;
                let iy1 = ((y1 * scale as f32).round() as i32).clamp(0, img_h as i32) as u32;
                let sa = c.a() as u32;
                if sa == 0 {
                    return;
                }
                for y in iy0..iy1 {
                    for x in ix0..ix1 {
                        let dst = img.get_pixel_mut(x, y);
                        if sa == 255 {
                            *dst = image::Rgba([c.r(), c.g(), c.b(), 255]);
                        } else {
                            let inv = 255 - sa;
                            let r = ((c.r() as u32 * sa + dst[0] as u32 * inv) / 255) as u8;
                            let g = ((c.g() as u32 * sa + dst[1] as u32 * inv) / 255) as u8;
                            let b = ((c.b() as u32 * sa + dst[2] as u32 * inv) / 255) as u8;
                            *dst = image::Rgba([r, g, b, 255]);
                        }
                    }
                }
            };

        let vf = Rect::from_min_size(Pos2::ZERO, Vec2::new(logical_w as f32, logical_h as f32));
        let layout = magnifier_layout(vf).expect("preview layout");

        // Subtle dark grid pattern on canvas to emphasize the transparent lens opening
        for gx in (0..logical_w).step_by(20) {
            blend_rect(
                &mut img,
                gx as f32,
                0.0,
                gx as f32 + 0.5,
                logical_h as f32,
                Color32::from_rgba_unmultiplied(148, 163, 184, 18),
            );
        }
        for gy in (0..logical_h).step_by(20) {
            blend_rect(
                &mut img,
                0.0,
                gy as f32,
                logical_w as f32,
                gy as f32 + 0.5,
                Color32::from_rgba_unmultiplied(148, 163, 184, 18),
            );
        }

        // Draw a crisp mock white-card QR code centered inside the clear lens aperture
        let ap = layout.inner_aperture;
        let qr_modules = 15usize;
        let mod_pt = 6.0_f32;
        let qr_px = qr_modules as f32 * mod_pt;
        let card_pad = 12.0_f32;
        let cx = ap.center().x;
        let cy = ap.center().y;
        let qr_x0 = (cx - qr_px * 0.5).round();
        let qr_y0 = (cy - qr_px * 0.5).round();

        blend_rect(
            &mut img,
            qr_x0 - card_pad,
            qr_y0 - card_pad,
            qr_x0 + qr_px + card_pad,
            qr_y0 + qr_px + card_pad,
            Color32::from_rgb(248, 250, 252),
        );

        #[rustfmt::skip]
        const MOCK_QR: [&str; 15] = [
            "#######.#.#####",
            "#.....#..#....#",
            "#.###.#.#.###.#",
            "#.###.#...###.#",
            "#.###.#.##.##.#",
            "#.....#.#.....#",
            "#######.#.#.#.#",
            "........##..#..",
            "#.###.###.#.##.",
            "..#..#..#..#..#",
            "#######..###.#.",
            "#.....#.#..#...",
            "#.###.#.###.##.",
            "#.###.#.#.#..#.",
            "#######..#.##.#",
        ];
        for (my, row) in MOCK_QR.iter().enumerate() {
            for (mx, ch) in row.bytes().enumerate() {
                if ch == b'#' {
                    blend_rect(
                        &mut img,
                        qr_x0 + mx as f32 * mod_pt,
                        qr_y0 + my as f32 * mod_pt,
                        qr_x0 + (mx + 1) as f32 * mod_pt,
                        qr_y0 + (my + 1) as f32 * mod_pt,
                        Color32::from_rgb(15, 23, 42),
                    );
                }
            }
        }

        // Paint procedural Pixel Magnifier rim, corners, glint, jewel, and locked reticles
        emit_pixel_magnifier_blocks(layout, FrameVisualState::Locked, 0.35, |x0, y0, x1, y1, c| {
            blend_rect(&mut img, x0, y0, x1, y1, c);
        });

        // Paint the 28x28 hand/handle sprite at exact `layout.px`
        let sprite = build_pixel_magnifier_hand_sprite();
        for sy in 0..sprite.height {
            for sx in 0..sprite.width {
                let idx = (sy * sprite.width + sx) * 4;
                let a = sprite.rgba[idx + 3];
                if a > 0 {
                    let c = Color32::from_rgba_unmultiplied(
                        sprite.rgba[idx],
                        sprite.rgba[idx + 1],
                        sprite.rgba[idx + 2],
                        a,
                    );
                    let x0 = layout.hand_rect.min.x + sx as f32 * layout.px;
                    let y0 = layout.hand_rect.min.y + sy as f32 * layout.px;
                    blend_rect(&mut img, x0, y0, x0 + layout.px, y0 + layout.px, c);
                }
            }
        }

        img.save(out_path).expect("save preview PNG");
    }

    #[test]
    fn auto_detects_transparent_cutout_borders() {
        let w = 32usize;
        let h = 32usize;
        let mut rgba = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let is_border = x < 5 || x >= w - 6 || y < 4 || y >= h - 7;
                if is_border {
                    let i = (y * w + x) * 4;
                    rgba[i..i + 4].copy_from_slice(&[255, 200, 50, 255]);
                }
            }
        }
        let sprite = RgbaSprite { width: w, height: h, rgba };
        assert_eq!(detect_transparent_borders(&sprite), Some([5, 4, 6, 7]));
    }

    #[test]
    fn parses_frame_json_manifest() {
        let json = r##"{
            "name": "Pixel Cat Lens",
            "mode": "nine_slice",
            "slice": [6, 6, 6, 6],
            "aperture": [12, 12, 12, 12],
            "pixelated": true,
            "pixel_scale": 2.5,
            "accent": "#F472B6",
            "prop_file": "paw.png",
            "prop_anchor": "bottom_left",
            "prop_scale": 3.0,
            "prop_offset": [4, -4]
        }"##;
        let m = parse_frame_manifest(json).expect("parse manifest");
        assert_eq!(m.name.as_deref(), Some("Pixel Cat Lens"));
        assert_eq!(m.mode, Some(ScaleMode::NineSlice));
        assert_eq!(m.slice, Some([6, 6, 6, 6]));
        assert_eq!(m.aperture, Some([12.0, 12.0, 12.0, 12.0]));
        assert_eq!(m.pixelated, Some(true));
        assert_eq!(m.pixel_scale, Some(2.5));
        assert_eq!(m.accent, Some(Color32::from_rgb(0xF4, 0x72, 0xB6)));
        assert_eq!(m.prop_file.as_deref(), Some("paw.png"));
        assert_eq!(m.prop_anchor, Some(PropAnchor::BottomLeft));
        assert_eq!(m.prop_offset, Some([4.0, -4.0]));
    }

    #[test]
    fn loads_custom_png_from_temp_folder() {
        let dir = std::env::temp_dir().join("myqr_frame_loader_test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // Write a tiny 24x24 frame PNG with a transparent center hole.
        let mut img = image::RgbaImage::new(24, 24);
        for y in 0..24 {
            for x in 0..24 {
                if x < 4 || x >= 20 || y < 4 || y >= 20 {
                    img.put_pixel(x, y, image::Rgba([80, 220, 180, 255]));
                } else {
                    img.put_pixel(x, y, image::Rgba([0, 0, 0, 0]));
                }
            }
        }
        img.save(dir.join("neon_arcade.png")).unwrap();

        let (assets, errs) = scan_frames_in_dir(&dir);
        assert!(errs.is_empty(), "unexpected errors: {errs:?}");
        assert_eq!(assets.len(), 1);
        assert_eq!(assets[0].name, "Neon Arcade");
        assert_eq!(assets[0].mode, ScaleMode::NineSlice);
        assert_eq!(assets[0].slice_px, [4, 4, 4, 4]);
        assert!(assets[0].pixelated);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn loads_workspace_sample_frames() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("frames");
        if !dir.is_dir() {
            return;
        }
        let (assets, errs) = scan_frames_in_dir(&dir);
        assert!(errs.is_empty(), "errors loading workspace frames: {errs:?}");
        assert!(assets.iter().any(|a| a.name == "Retro Gameboy"));
        let cat = assets
            .iter()
            .find(|a| a.name == "Pixel Cat Paw")
            .expect("Pixel Cat Paw pack should load");
        assert!(cat.prop.is_some(), "Pixel Cat Paw should include paw.png prop");
    }
}
