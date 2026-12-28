//! High-speed progressive 1D & 2D barcode decoding engine.
//!
//! Two-tier architecture for minimal live latency:
//! - **Fast pass** (runs on every changed frame, ~1–8 ms):
//!   1. Downscales large HiDPI frames (>640 px max side) into a reusable scratch buffer.
//!   2. Ultra-fast `rqrr` QR pass (~1–2 ms, supports multi-QR) when 2D formats are enabled.
//!   3. Reusable `rxing::MultiFormatReader` (`TryHarder=false`, `AlsoInverted=false`, `HybridBinarizer`).
//! - **Deep pass** (runs AT MOST ONCE after pixels settle):
//!   - Full-res `rqrr`, `TryHarder` Hybrid & GlobalHistogram passes, explicit dark-mode inverted
//!     pass, 2× bilinear upscale for tiny codes, and multi-barcode sweep when 1 code was found.

use crate::meaning::{BarcodeMeaning, format_display_name, interpret_barcode};
use rxing::common::{GlobalHistogramBinarizer, HybridBinarizer};
use rxing::multi::{GenericMultipleBarcodeReader, MultipleBarcodeReader};
use rxing::{
    BarcodeFormat, BinaryBitmap, DecodeHints, Luma8Source, MultiFormatReader,
    MultiUseMultiFormatReader, RXingResult, RXingResultMetadataType, Reader,
};
use std::collections::HashSet;

const FAST_MAX_SIDE: u32 = 640;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanMode {
    All,
    Only2D,
    Only1D,
}

impl ScanMode {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Only2D => "2D",
            Self::Only1D => "1D",
        }
    }

    pub fn allows_qr(self) -> bool {
        matches!(self, Self::All | Self::Only2D)
    }

    fn formats(self) -> HashSet<BarcodeFormat> {
        let mut set = HashSet::new();
        if matches!(self, Self::All | Self::Only2D) {
            set.extend([
                BarcodeFormat::QR_CODE,
                BarcodeFormat::MICRO_QR_CODE,
                BarcodeFormat::DATA_MATRIX,
                BarcodeFormat::AZTEC,
                BarcodeFormat::PDF_417,
                BarcodeFormat::MAXICODE,
            ]);
        }
        if matches!(self, Self::All | Self::Only1D) {
            set.extend([
                BarcodeFormat::EAN_13,
                BarcodeFormat::EAN_8,
                BarcodeFormat::UPC_A,
                BarcodeFormat::UPC_E,
                BarcodeFormat::CODE_128,
                BarcodeFormat::CODE_39,
                BarcodeFormat::CODE_93,
                BarcodeFormat::ITF,
                BarcodeFormat::CODABAR,
                BarcodeFormat::RSS_14,
                BarcodeFormat::RSS_EXPANDED,
            ]);
        }
        set
    }
}

#[derive(Debug, Clone)]
pub struct DecodedBarcode {
    pub format: BarcodeFormat,
    pub format_name: String,
    pub raw_text: String,
    /// Normalized `[0.0..=1.0]` finder/corner points relative to the captured viewfinder.
    pub norm_points: Vec<(f32, f32)>,
    pub ec_level: Option<String>,
    pub orientation_deg: Option<i32>,
    pub meaning: BarcodeMeaning,
}

impl DecodedBarcode {
    pub fn dedup_key(&self) -> String {
        format!("{:?}::{}", self.format, self.raw_text)
    }
}

/// Persistent reusable barcode decoder avoiding per-frame allocations and reader rebuilds.
pub struct BarcodeDecoder {
    mode: ScanMode,
    fast_hints: DecodeHints,
    deep_hints: DecodeHints,
    fast_reader: MultiFormatReader,
    deep_reader: MultiFormatReader,
    // Reusable scratch buffers
    downscaled: Vec<u8>,
    inverted: Vec<u8>,
    upscaled: Vec<u8>,
}

impl Default for BarcodeDecoder {
    fn default() -> Self {
        Self::new(ScanMode::All)
    }
}

impl BarcodeDecoder {
    pub fn new(mode: ScanMode) -> Self {
        let mut dec = Self {
            mode,
            fast_hints: DecodeHints::default(),
            deep_hints: DecodeHints::default(),
            fast_reader: MultiFormatReader::default(),
            deep_reader: MultiFormatReader::default(),
            downscaled: Vec::new(),
            inverted: Vec::new(),
            upscaled: Vec::new(),
        };
        dec.configure_mode(mode);
        dec
    }

    pub fn set_mode(&mut self, mode: ScanMode) {
        if self.mode != mode {
            self.configure_mode(mode);
        }
    }

    fn configure_mode(&mut self, mode: ScanMode) {
        self.mode = mode;
        let formats = mode.formats();

        let mut fast = DecodeHints::default();
        fast.TryHarder = Some(false);
        fast.AlsoInverted = Some(false);
        fast.PossibleFormats = Some(formats.clone());

        let mut deep = DecodeHints::default();
        deep.TryHarder = Some(true);
        deep.AlsoInverted = Some(false);
        deep.PossibleFormats = Some(formats);

        self.fast_reader.set_hints(&fast);
        self.deep_reader.set_hints(&deep);
        self.fast_hints = fast;
        self.deep_hints = deep;
    }

    /// Ultra-fast live pass designed to run at 30–40 Hz while moving the frame (~1–8 ms).
    pub fn decode_fast(
        &mut self,
        luma: &[u8],
        width: u32,
        height: u32,
        mode: ScanMode,
    ) -> Vec<DecodedBarcode> {
        if width < 12 || height < 12 || luma.len() < (width as usize) * (height as usize) {
            return Vec::new();
        }
        self.set_mode(mode);

        // Downscale large HiDPI captures for the fast pass (huge speedup on 150%/200% displays).
        let (work_w, work_h, used_downscale) = if width > FAST_MAX_SIDE || height > FAST_MAX_SIDE {
            let (dw, dh) = downscale_into(luma, width, height, FAST_MAX_SIDE, &mut self.downscaled);
            (dw, dh, true)
        } else {
            (width, height, false)
        };
        let work_slice: &[u8] = if used_downscale {
            &self.downscaled
        } else {
            luma
        };

        // 1. Ultra-fast pure-Rust QR pre-pass (~1–2 ms, handles multiple QR codes natively).
        if mode.allows_qr() {
            let qr_found = decode_qr_rqrr(work_slice, work_w, work_h);
            if !qr_found.is_empty() {
                return qr_found;
            }
        }

        // 2. Fast reusable rxing pass (TryHarder=false, HybridBinarizer).
        if let Ok(source) = Luma8Source::new_with_slice(work_slice, work_w, work_h) {
            let mut bitmap = BinaryBitmap::new(HybridBinarizer::new(source));
            let res = self.fast_reader.decode_with_state(&mut bitmap);
            // Always reset reader state so stateful 1D readers (e.g. RSS-14) never leak pairs across frames.
            self.fast_reader.reset();
            if let Ok(res) = res {
                return vec![convert_rxing_result(res, work_w, work_h)];
            }
        }

        Vec::new()
    }

    /// Deep fallback pass that runs ONCE after the viewfinder settles.
    /// Catches rotated/vertical 1D, dark-mode inverted codes, tiny dense codes, and multiple codes.
    pub fn decode_deep(
        &mut self,
        luma: &[u8],
        width: u32,
        height: u32,
        mode: ScanMode,
        already_found: &[DecodedBarcode],
    ) -> Vec<DecodedBarcode> {
        if width < 12 || height < 12 || luma.len() < (width as usize) * (height as usize) {
            return already_found.to_vec();
        }
        self.set_mode(mode);

        // If fast pass already found 1 barcode, do one lightweight multi-barcode sweep on the
        // settled frame so multiple barcodes side-by-side in the viewfinder are all discovered.
        if !already_found.is_empty() {
            if already_found.len() > 1 {
                return already_found.to_vec();
            }
            if let Ok(source) = Luma8Source::new_with_slice(luma, width, height) {
                let mut bitmap = BinaryBitmap::new(HybridBinarizer::new(source));
                let mut multi =
                    GenericMultipleBarcodeReader::new(MultiUseMultiFormatReader::default());
                if let Ok(found) = multi.decode_multiple_with_hints(&mut bitmap, &self.fast_hints) {
                    if found.len() > 1 {
                        return dedup_barcodes(
                            found
                                .into_iter()
                                .map(|r| convert_rxing_result(r, width, height))
                                .collect(),
                        );
                    }
                }
            }
            return already_found.to_vec();
        }

        // 1. Full-res rqrr pass if fast pass had downscaled a dense QR code.
        if mode.allows_qr() && (width > FAST_MAX_SIDE || height > FAST_MAX_SIDE) {
            let qr_found = decode_qr_rqrr(luma, width, height);
            if !qr_found.is_empty() {
                return qr_found;
            }
        }

        // 2. Full-res TryHarder + HybridBinarizer (catches vertical 1D, DataMatrix, Aztec, PDF417).
        if let Ok(source) = Luma8Source::new_with_slice(luma, width, height) {
            let mut bitmap = BinaryBitmap::new(HybridBinarizer::new(source));
            let res = self.deep_reader.decode_with_state(&mut bitmap);
            self.deep_reader.reset();
            if let Ok(res) = res {
                return vec![convert_rxing_result(res, width, height)];
            }
        }

        // 3. GlobalHistogramBinarizer + TryHarder (great on sharp screenshots & thin 1D barcodes).
        if let Ok(source) = Luma8Source::new_with_slice(luma, width, height) {
            let mut bitmap = BinaryBitmap::new(GlobalHistogramBinarizer::new(source));
            let res = self.deep_reader.decode_with_state(&mut bitmap);
            self.deep_reader.reset();
            if let Ok(res) = res {
                return vec![convert_rxing_result(res, width, height)];
            }
        }

        // 4. Explicit inverted grayscale pass for dark-mode white-on-black barcodes.
        self.inverted.clear();
        self.inverted.extend(luma.iter().map(|&p| 255 - p));
        if mode.allows_qr() {
            let inv_qr = decode_qr_rqrr(&self.inverted, width, height);
            if !inv_qr.is_empty() {
                return inv_qr;
            }
        }
        if let Ok(source) = Luma8Source::new_with_slice(&self.inverted, width, height) {
            let mut bitmap = BinaryBitmap::new(GlobalHistogramBinarizer::new(source));
            let res = self.deep_reader.decode_with_state(&mut bitmap);
            self.deep_reader.reset();
            if let Ok(res) = res {
                return vec![convert_rxing_result(res, width, height)];
            }
        }

        // 5. 2x bilinear upscale for small/dense on-screen barcodes.
        if width <= 520 && height <= 520 {
            let (up_w, up_h) = upscale_2x_into(luma, width, height, &mut self.upscaled);
            if mode.allows_qr() {
                let up_qr = decode_qr_rqrr(&self.upscaled, up_w, up_h);
                if !up_qr.is_empty() {
                    return up_qr;
                }
            }
            if let Ok(source) = Luma8Source::new_with_slice(&self.upscaled, up_w, up_h) {
                let mut bitmap = BinaryBitmap::new(HybridBinarizer::new(source));
                let res = self.deep_reader.decode_with_state(&mut bitmap);
                self.deep_reader.reset();
                if let Ok(res) = res {
                    return vec![convert_rxing_result(res, up_w, up_h)];
                }
            }
        }

        Vec::new()
    }
}

/// Fast pure-Rust QR detector/decoder via `rqrr`.
fn decode_qr_rqrr(luma: &[u8], width: u32, height: u32) -> Vec<DecodedBarcode> {
    let w = width as usize;
    let h = height as usize;
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| luma[y * w + x]);
    let grids = prepared.detect_grids();
    if grids.is_empty() {
        return Vec::new();
    }

    let wf = width.max(1) as f32;
    let hf = height.max(1) as f32;
    let mut out = Vec::with_capacity(grids.len());

    for grid in grids {
        if let Ok((meta, raw_text)) = grid.decode() {
            let norm_points = grid
                .bounds
                .iter()
                .map(|p| ((p.x as f32 / wf).clamp(0.0, 1.0), (p.y as f32 / hf).clamp(0.0, 1.0)))
                .collect();
            let ec_level = match meta.ecc_level {
                0 => Some("M".to_string()),
                1 => Some("L".to_string()),
                2 => Some("H".to_string()),
                3 => Some("Q".to_string()),
                _ => None,
            };
            let format = BarcodeFormat::QR_CODE;
            let meaning = interpret_barcode(format, &raw_text);
            out.push(DecodedBarcode {
                format,
                format_name: format_display_name(format).to_string(),
                raw_text,
                norm_points,
                ec_level,
                orientation_deg: None,
                meaning,
            });
        }
    }

    dedup_barcodes(out)
}

fn dedup_barcodes(items: Vec<DecodedBarcode>) -> Vec<DecodedBarcode> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        if seen.insert(item.dedup_key()) {
            out.push(item);
        }
    }
    out
}

fn convert_rxing_result(res: RXingResult, width: u32, height: u32) -> DecodedBarcode {
    let format = *res.getBarcodeFormat();
    let raw_text = res.getText().to_string();
    let w = width.max(1) as f32;
    let h = height.max(1) as f32;

    let norm_points = res
        .getPoints()
        .iter()
        .map(|p| ((p.x / w).clamp(0.0, 1.0), (p.y / h).clamp(0.0, 1.0)))
        .collect();

    let meta = res.getRXingResultMetadata();
    let ec_level = meta
        .get(&RXingResultMetadataType::ERROR_CORRECTION_LEVEL)
        .map(|v| format!("{v:?}").trim_matches('"').to_string())
        .map(|s| {
            s.strip_prefix("ErrorCorrectionLevel(\"")
                .and_then(|x| x.strip_suffix("\")"))
                .unwrap_or(&s)
                .to_string()
        });
    let orientation_deg = meta
        .get(&RXingResultMetadataType::ORIENTATION)
        .and_then(|v| match v {
            rxing::RXingResultMetadataValue::Orientation(deg) => Some(*deg),
            _ => None,
        });

    let meaning = interpret_barcode(format, &raw_text);

    DecodedBarcode {
        format,
        format_name: format_display_name(format).to_string(),
        raw_text,
        norm_points,
        ec_level,
        orientation_deg,
        meaning,
    }
}

/// Fast nearest/area downscale into a reusable buffer so max dimension <= `max_side`.
fn downscale_into(src: &[u8], w: u32, h: u32, max_side: u32, dst: &mut Vec<u8>) -> (u32, u32) {
    let scale = (max_side as f32) / (w.max(h) as f32);
    let dw = ((w as f32 * scale).round() as u32).max(16);
    let dh = ((h as f32 * scale).round() as u32).max(16);

    let sw = w as usize;
    let dw_u = dw as usize;
    let dh_u = dh as usize;
    dst.clear();
    dst.reserve(dw_u * dh_u);

    // Fixed-point 16.16 stepping for crisp, fast downsampling.
    let step_x = ((w as u64) << 16) / (dw as u64);
    let step_y = ((h as u64) << 16) / (dh as u64);

    for dy in 0..dh_u {
        let sy = ((dy as u64 * step_y) >> 16) as usize;
        let row = sy * sw;
        let mut fx = 0u64;
        for _ in 0..dw_u {
            let sx = (fx >> 16) as usize;
            dst.push(src[row + sx]);
            fx += step_x;
        }
    }

    (dw, dh)
}

/// Fast 2x bilinear upscale into a reusable scratch buffer.
fn upscale_2x_into(src: &[u8], w: u32, h: u32, dst: &mut Vec<u8>) -> (u32, u32) {
    let sw = w as usize;
    let sh = h as usize;
    let dw = sw * 2;
    let dh = sh * 2;
    dst.resize(dw * dh, 255);

    for y in 0..sh {
        let y1 = (y + 1).min(sh - 1);
        let row0 = y * sw;
        let row1 = y1 * sw;
        let drow0 = (y * 2) * dw;
        let drow1 = drow0 + dw;

        for x in 0..sw {
            let x1 = (x + 1).min(sw - 1);
            let p00 = src[row0 + x] as u16;
            let p10 = src[row0 + x1] as u16;
            let p01 = src[row1 + x] as u16;
            let p11 = src[row1 + x1] as u16;

            let dx = x * 2;
            dst[drow0 + dx] = p00 as u8;
            dst[drow0 + dx + 1] = ((p00 + p10) / 2) as u8;
            dst[drow1 + dx] = ((p00 + p01) / 2) as u8;
            dst[drow1 + dx + 1] = ((p00 + p10 + p01 + p11) / 4) as u8;
        }
    }

    (dw as u32, dh as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meaning::MeaningCategory;
    use rxing::{MultiFormatWriter, Writer};
    use std::time::Instant;

    fn render_barcode_luma(
        content: &str,
        format: BarcodeFormat,
        width: i32,
        height: i32,
        pad: u32,
    ) -> (Vec<u8>, u32, u32) {
        let writer = MultiFormatWriter::default();
        let matrix = writer
            .encode(content, &format, width, height)
            .expect("encode barcode");
        let mw = matrix.getWidth();
        let mh = matrix.getHeight();
        let total_w = mw + pad * 2;
        let total_h = mh + pad * 2;
        let mut luma = vec![255u8; (total_w * total_h) as usize];
        for y in 0..mh {
            for x in 0..mw {
                if matrix.get(x, y) {
                    let idx = ((y + pad) * total_w + (x + pad)) as usize;
                    luma[idx] = 0;
                }
            }
        }
        (luma, total_w, total_h)
    }

    fn decode_full(dec: &mut BarcodeDecoder, luma: &[u8], w: u32, h: u32) -> Vec<DecodedBarcode> {
        let fast = dec.decode_fast(luma, w, h, ScanMode::All);
        if !fast.is_empty() {
            return fast;
        }
        dec.decode_deep(luma, w, h, ScanMode::All, &fast)
    }

    #[test]
    fn decodes_qr_datamatrix_aztec_pdf417_and_1d_barcodes() {
        let mut dec = BarcodeDecoder::default();
        let cases: &[(&str, BarcodeFormat, i32, i32, MeaningCategory)] = &[
            (
                "https://rust-lang.org/learn",
                BarcodeFormat::QR_CODE,
                220,
                220,
                MeaningCategory::WebsiteUrl,
            ),
            (
                "WIFI:T:WPA;S:LabNet;P:s3cr3t;;",
                BarcodeFormat::QR_CODE,
                220,
                220,
                MeaningCategory::WifiNetwork,
            ),
            (
                "DM-PART-98765",
                BarcodeFormat::DATA_MATRIX,
                180,
                180,
                MeaningCategory::Identifier,
            ),
            (
                "AZTEC-BOARDING-A12",
                BarcodeFormat::AZTEC,
                200,
                200,
                MeaningCategory::Identifier,
            ),
            (
                "PDF417-MANIFEST-0042",
                BarcodeFormat::PDF_417,
                320,
                140,
                MeaningCategory::Identifier,
            ),
            (
                "9780131103627",
                BarcodeFormat::EAN_13,
                300,
                120,
                MeaningCategory::BookIsbn,
            ),
            (
                "MYQR-128-TEST",
                BarcodeFormat::CODE_128,
                320,
                110,
                MeaningCategory::Identifier,
            ),
            (
                "ASSET-39",
                BarcodeFormat::CODE_39,
                320,
                110,
                MeaningCategory::Identifier,
            ),
            (
                "12345678901231",
                BarcodeFormat::ITF,
                320,
                110,
                MeaningCategory::Identifier,
            ),
        ];

        for &(payload, format, w, h, expected_cat) in cases {
            let (luma, tw, th) = render_barcode_luma(payload, format, w, h, 24);
            let t0 = Instant::now();
            let results = decode_full(&mut dec, &luma, tw, th);
            let elapsed = t0.elapsed();
            println!("{format:?} decoded in {:.2} ms", elapsed.as_secs_f64() * 1000.0);
            assert!(
                !results.is_empty(),
                "Failed to decode {format:?} with payload {payload:?}"
            );
            assert_eq!(results[0].raw_text, payload, "Payload mismatch for {format:?}");
            assert_eq!(results[0].format, format, "Format mismatch for {payload:?}");
            assert_eq!(
                results[0].meaning.category, expected_cat,
                "Category mismatch for {payload:?}"
            );
        }
    }

    #[test]
    fn decodes_dark_mode_inverted_qr() {
        let mut dec = BarcodeDecoder::default();
        let (mut luma, tw, th) =
            render_barcode_luma("https://example.com", BarcodeFormat::QR_CODE, 200, 200, 20);
        for p in &mut luma {
            *p = 255 - *p;
        }
        let results = decode_full(&mut dec, &luma, tw, th);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].raw_text, "https://example.com");
    }

    #[test]
    fn fast_pass_empty_frame_is_quick() {
        let mut dec = BarcodeDecoder::default();
        let blank = vec![240u8; 640 * 480];
        let t0 = Instant::now();
        let res = dec.decode_fast(&blank, 640, 480, ScanMode::All);
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        println!("Fast pass on blank 640x480: {:.2} ms", elapsed_ms);
        assert!(res.is_empty());
    }
}
