// PT-BR: Módulo Zorya Retouch (Incremento 1): edição não destrutiva por foto, ajustes limitados,
// receita reversível, metadados antes/depois e gate opcional de sugestões de IA agnóstico a provedor.
// EN-GB: Zorya Retouch module (Increment 1): per-photo non-destructive editing, bounded adjustments,
// undoable recipe, before/after metadata, and optional provider-agnostic AI suggestion gate.
// AI-CTX: Single-photo only; no batching, no copied presets, no generative or face/eye/hand edits.

use crate::delivery::SELECTIONS_SCHEMA_VERSION;
use crate::eyes::sha256_hex;
use crate::focus::compute_grayscale_focus_score;
use crate::lightroom_ai::{compute_photometric_stats, PhotometricStats};
use crate::raw_meta::{extract_embedded_jpeg_preview, fnv1a_64, is_raw_extension};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use thiserror::Error;
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

static RETOUCH_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

// PT-BR: Versões determinísticas dos esquemas JSON de receita e relatório do Retouch.
// EN-GB: Deterministic JSON schema versions for Retouch recipe and report payloads.
// AI-CTX: Stable contracts aligned with zorya.selections.v1.
pub const RETOUCH_RECIPE_SCHEMA_VERSION: &str = "zorya.retouch.recipe.v1";
pub const RETOUCH_REPORT_SCHEMA_VERSION: &str = "zorya.retouch.report.v1";

// PT-BR: Limites conservadores para ajustes globais reversíveis de exposição, cor e nitidez.
// EN-GB: Conservative bounds for reversible global exposure, colour, and sharpening edits.
// AI-CTX: Every adjustment is clamped into these ranges before pixels are touched.
pub const MIN_EXPOSURE_EV: f64 = -1.0;
pub const MAX_EXPOSURE_EV: f64 = 1.0;
pub const MIN_TEMPERATURE_SHIFT: f64 = -1.0;
pub const MAX_TEMPERATURE_SHIFT: f64 = 1.0;
pub const MIN_TINT_SHIFT: f64 = -1.0;
pub const MAX_TINT_SHIFT: f64 = 1.0;
pub const MIN_SATURATION_DELTA: f64 = -0.25;
pub const MAX_SATURATION_DELTA: f64 = 0.25;
pub const MIN_SHARPEN_AMOUNT: f64 = 0.0;
pub const MAX_SHARPEN_AMOUNT: f64 = 0.50;

// PT-BR: Política explícita de segurança registrada em cada receita e relatório.
// EN-GB: Explicit safety policy recorded inside every Retouch recipe and report.
// AI-CTX: Documents non-negotiable invariants: single photo, no presets, no generative/biometric edits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetouchSafetyPolicy {
    pub single_photo_only: bool,
    pub batch_processing_allowed: bool,
    pub copied_presets_allowed: bool,
    pub generative_alterations_allowed: bool,
    pub face_eye_hand_alterations_allowed: bool,
    pub original_file_untouched: bool,
}

impl Default for RetouchSafetyPolicy {
    fn default() -> Self {
        Self {
            single_photo_only: true,
            batch_processing_allowed: false,
            copied_presets_allowed: false,
            generative_alterations_allowed: false,
            face_eye_hand_alterations_allowed: false,
            original_file_untouched: true,
        }
    }
}

// PT-BR: Erros estruturados do módulo Zorya Retouch.
// EN-GB: Structured errors returned by the Zorya Retouch module.
// AI-CTX: Uses thiserror to match the rest of zorya-photo.
#[derive(Debug, Error)]
pub enum RetouchError {
    #[error("retouch accepts a single photo file only (directories/batch disallowed): {0}")]
    NotASinglePhotoFile(PathBuf),

    #[error("unsupported or unreadable image format: {0}")]
    UnsupportedImageFormat(PathBuf),

    #[error("invalid retouch adjustment: {0}")]
    InvalidAdjustment(&'static str),

    #[error("output path must differ from source photo: {0}")]
    OutputMatchesSource(PathBuf),

    #[error("output file already exists (refusing overwrite): {0}")]
    OutputAlreadyExists(PathBuf),

    #[error("original file SHA-256 mismatch (expected {expected_sha256}, actual {actual_sha256})")]
    OriginalModified {
        expected_sha256: String,
        actual_sha256: String,
    },

    #[error("AI suggestion feature gate `retouch-ai-suggestions` is disabled at compile time")]
    AiFeatureGateDisabled,

    #[error("AI suggestion policy violation: {0}")]
    AiPolicyViolation(&'static str),

    #[error("invalid AI credential configuration: {0}")]
    InvalidCredentialConfig(String),

    #[error("missing AI credential: {0}")]
    MissingCredential(String),

    #[error("I/O error for {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

// PT-BR: Ajustes fotométricos globais e suaves; padrão é neutro (identidade).
// EN-GB: Gentle global photometric adjustments; default is neutral (identity).
// AI-CTX: No copied base presets; callers opt into each bounded delta explicitly.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RetouchAdjustments {
    pub exposure_ev: f64,
    pub temperature_shift: f64,
    pub tint_shift: f64,
    pub saturation_delta: f64,
    pub sharpen_amount: f64,
}

impl Default for RetouchAdjustments {
    fn default() -> Self {
        Self {
            exposure_ev: 0.0,
            temperature_shift: 0.0,
            tint_shift: 0.0,
            saturation_delta: 0.0,
            sharpen_amount: 0.0,
        }
    }
}

impl RetouchAdjustments {
    // PT-BR: Rejeita valores NaN ou infinitos antes de qualquer processamento de pixels.
    // EN-GB: Rejects NaN or infinite values before any pixel processing occurs.
    // AI-CTX: Boundary guard shared by CLI and library callers.
    pub fn validate_finite(&self) -> Result<(), RetouchError> {
        if !self.exposure_ev.is_finite() {
            return Err(RetouchError::InvalidAdjustment(
                "exposure_ev must be finite",
            ));
        }
        if !self.temperature_shift.is_finite() {
            return Err(RetouchError::InvalidAdjustment(
                "temperature_shift must be finite",
            ));
        }
        if !self.tint_shift.is_finite() {
            return Err(RetouchError::InvalidAdjustment("tint_shift must be finite"));
        }
        if !self.saturation_delta.is_finite() {
            return Err(RetouchError::InvalidAdjustment(
                "saturation_delta must be finite",
            ));
        }
        if !self.sharpen_amount.is_finite() {
            return Err(RetouchError::InvalidAdjustment(
                "sharpen_amount must be finite",
            ));
        }
        Ok(())
    }

    // PT-BR: Valida finitude e aplica clamping conservador, informando se houve corte.
    // EN-GB: Validates finiteness and applies conservative clamping, reporting whether clamping occurred.
    // AI-CTX: Guarantees both manual and AI-proposed edits stay inside gentle bounds.
    pub fn clamped(&self) -> Result<(Self, bool), RetouchError> {
        self.validate_finite()?;
        let clamped = Self {
            exposure_ev: self.exposure_ev.clamp(MIN_EXPOSURE_EV, MAX_EXPOSURE_EV),
            temperature_shift: self
                .temperature_shift
                .clamp(MIN_TEMPERATURE_SHIFT, MAX_TEMPERATURE_SHIFT),
            tint_shift: self.tint_shift.clamp(MIN_TINT_SHIFT, MAX_TINT_SHIFT),
            saturation_delta: self
                .saturation_delta
                .clamp(MIN_SATURATION_DELTA, MAX_SATURATION_DELTA),
            sharpen_amount: self
                .sharpen_amount
                .clamp(MIN_SHARPEN_AMOUNT, MAX_SHARPEN_AMOUNT),
        };
        let was_clamped = (clamped.exposure_ev - self.exposure_ev).abs() > f64::EPSILON
            || (clamped.temperature_shift - self.temperature_shift).abs() > f64::EPSILON
            || (clamped.tint_shift - self.tint_shift).abs() > f64::EPSILON
            || (clamped.saturation_delta - self.saturation_delta).abs() > f64::EPSILON
            || (clamped.sharpen_amount - self.sharpen_amount).abs() > f64::EPSILON;
        Ok((clamped, was_clamped))
    }

    // PT-BR: Indica se todos os ajustes estão em zero (sem alteração).
    // EN-GB: Returns true when all adjustments are zero (no-op).
    // AI-CTX: Used to verify neutral identity and reverted recipe state.
    #[must_use]
    pub fn is_neutral(&self) -> bool {
        self.exposure_ev.abs() < f64::EPSILON
            && self.temperature_shift.abs() < f64::EPSILON
            && self.tint_shift.abs() < f64::EPSILON
            && self.saturation_delta.abs() < f64::EPSILON
            && self.sharpen_amount.abs() < f64::EPSILON
    }
}

// PT-BR: Buffer RGB8 simples para edição em memória sem dependências extras.
// EN-GB: Minimal RGB8 image buffer for in-memory editing with zero extra dependencies.
// AI-CTX: Row-major interleaved RGB (width * height * 3 bytes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbImage {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

// PT-BR: Codifica RgbImage em BMP 24-bit BGR não compactado e determinístico.
// EN-GB: Encodes RgbImage as a deterministic uncompressed 24-bit BGR BMP.
// AI-CTX: Pure-Rust codec used for lossless output copies without adding image crates.
pub fn encode_bmp_24(img: &RgbImage) -> Result<Vec<u8>, RetouchError> {
    if img.width == 0 || img.height == 0 || img.pixels.len() != img.width * img.height * 3 {
        return Err(RetouchError::InvalidAdjustment(
            "invalid RGB image buffer dimensions",
        ));
    }
    let row_bytes = img.width * 3;
    let padding = (4 - (row_bytes % 4)) % 4;
    let padded_row = row_bytes + padding;
    let pixel_data_size = padded_row * img.height;
    let file_size = 54 + pixel_data_size;

    let mut out = Vec::with_capacity(file_size);
    // BITMAPFILEHEADER (14 bytes)
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(file_size as u32).to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&54_u32.to_le_bytes());
    // BITMAPINFOHEADER (40 bytes)
    out.extend_from_slice(&40_u32.to_le_bytes());
    out.extend_from_slice(&(img.width as i32).to_le_bytes());
    out.extend_from_slice(&(img.height as i32).to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&24_u16.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&(pixel_data_size as u32).to_le_bytes());
    out.extend_from_slice(&2835_i32.to_le_bytes());
    out.extend_from_slice(&2835_i32.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());
    out.extend_from_slice(&0_u32.to_le_bytes());

    for y in (0..img.height).rev() {
        let row_start = y * row_bytes;
        for x in 0..img.width {
            let idx = row_start + x * 3;
            let r = img.pixels[idx];
            let g = img.pixels[idx + 1];
            let b = img.pixels[idx + 2];
            out.push(b);
            out.push(g);
            out.push(r);
        }
        out.extend(std::iter::repeat_n(0, padding));
    }
    Ok(out)
}

// PT-BR: Decodifica um BMP 24-bit BGR não compactado em RgbImage.
// EN-GB: Decodes an uncompressed 24-bit BGR BMP byte slice into RgbImage.
// AI-CTX: Supports bottom-up (positive height) and top-down (negative height) BMP layouts.
pub fn decode_bmp_24(bytes: &[u8]) -> Result<RgbImage, RetouchError> {
    if bytes.len() < 54 || &bytes[0..2] != b"BM" {
        return Err(RetouchError::UnsupportedImageFormat(PathBuf::from("bmp")));
    }
    let data_offset = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]) as usize;
    let width_i32 = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);
    let height_i32 = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]);
    let bpp = u16::from_le_bytes([bytes[28], bytes[29]]);
    let compression = u32::from_le_bytes([bytes[30], bytes[31], bytes[32], bytes[33]]);

    if width_i32 <= 0 || height_i32 == 0 || bpp != 24 || compression != 0 {
        return Err(RetouchError::UnsupportedImageFormat(PathBuf::from("bmp")));
    }
    let width = width_i32 as usize;
    let top_down = height_i32 < 0;
    let height = height_i32.unsigned_abs() as usize;
    let row_bytes = width * 3;
    let padding = (4 - (row_bytes % 4)) % 4;
    let padded_row = row_bytes + padding;
    let needed = data_offset.saturating_add(padded_row.saturating_mul(height));
    if bytes.len() < needed {
        return Err(RetouchError::UnsupportedImageFormat(PathBuf::from("bmp")));
    }

    let mut pixels = vec![0_u8; width * height * 3];
    for file_row in 0..height {
        let dst_y = if top_down {
            file_row
        } else {
            height - 1 - file_row
        };
        let src_row_start = data_offset + file_row * padded_row;
        let dst_row_start = dst_y * row_bytes;
        for x in 0..width {
            let s = src_row_start + x * 3;
            let d = dst_row_start + x * 3;
            pixels[d] = bytes[s + 2];
            pixels[d + 1] = bytes[s + 1];
            pixels[d + 2] = bytes[s];
        }
    }
    Ok(RgbImage {
        width,
        height,
        pixels,
    })
}

fn decode_jpeg_to_rgb(bytes: &[u8], path: &Path) -> Result<RgbImage, RetouchError> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = JpegDecoder::new_with_options(std::io::Cursor::new(bytes), options);
    let decoded = decoder
        .decode()
        .map_err(|_| RetouchError::UnsupportedImageFormat(path.to_path_buf()))?;
    let info = decoder
        .info()
        .ok_or_else(|| RetouchError::UnsupportedImageFormat(path.to_path_buf()))?;
    let width = usize::from(info.width);
    let height = usize::from(info.height);
    if decoded.len() == width * height * 3 {
        Ok(RgbImage {
            width,
            height,
            pixels: decoded,
        })
    } else if decoded.len() == width * height {
        let mut rgb = Vec::with_capacity(width * height * 3);
        for v in decoded {
            rgb.push(v);
            rgb.push(v);
            rgb.push(v);
        }
        Ok(RgbImage {
            width,
            height,
            pixels: rgb,
        })
    } else {
        Err(RetouchError::UnsupportedImageFormat(path.to_path_buf()))
    }
}

// PT-BR: Carrega uma única foto (BMP, JPEG ou preview JPEG embutido em RAW) e calcula SHA-256.
// EN-GB: Loads a single photo (BMP, JPEG, or RAW embedded JPEG preview) and computes SHA-256.
// AI-CTX: Strictly refuses directories to enforce single-photo non-batch operation.
pub fn load_single_photo_rgb(path: &Path) -> Result<(RgbImage, String), RetouchError> {
    let meta = fs::metadata(path).map_err(|source| RetouchError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    if !meta.is_file() {
        return Err(RetouchError::NotASinglePhotoFile(path.to_path_buf()));
    }
    let bytes = fs::read(path).map_err(|source| RetouchError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let source_sha256 = sha256_hex(&bytes);

    let img = if bytes.len() >= 2 && &bytes[0..2] == b"BM" {
        decode_bmp_24(&bytes)
            .map_err(|_| RetouchError::UnsupportedImageFormat(path.to_path_buf()))?
    } else if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        decode_jpeg_to_rgb(&bytes, path)?
    } else if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(is_raw_extension)
    {
        let preview = extract_embedded_jpeg_preview(&bytes)
            .ok_or_else(|| RetouchError::UnsupportedImageFormat(path.to_path_buf()))?;
        decode_jpeg_to_rgb(&preview.bytes, path)?
    } else {
        return Err(RetouchError::UnsupportedImageFormat(path.to_path_buf()));
    };

    Ok((img, source_sha256))
}

fn srgb_to_linear(v: u8) -> f64 {
    (f64::from(v) / 255.0).powf(2.2)
}

fn linear_to_srgb_f64(v: f64) -> f64 {
    v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0
}

// PT-BR: Aplica apenas ajustes fotométricos globais suaves (exposição, cor e nitidez leve).
// EN-GB: Applies only gentle global photometric edits (exposure, colour, and mild sharpening).
// AI-CTX: Zero face/eye/hand targeting and zero synthetic or generative alterations.
#[must_use]
pub fn apply_retouch_to_rgb(img: &RgbImage, adjustments: &RetouchAdjustments) -> RgbImage {
    let (adj, _) = adjustments
        .clamped()
        .unwrap_or((RetouchAdjustments::default(), false));
    if adj.is_neutral() {
        return img.clone();
    }

    let exposure_gain = 2.0_f64.powf(adj.exposure_ev);
    let r_gain = 1.0 + 0.10 * adj.temperature_shift;
    let b_gain = 1.0 - 0.10 * adj.temperature_shift;
    let g_gain = 1.0 - 0.08 * adj.tint_shift;
    let sat_mult = 1.0 + adj.saturation_delta;

    let mut stage = Vec::with_capacity(img.pixels.len());
    for chunk in img.pixels.as_chunks::<3>().0 {
        let mut r = linear_to_srgb_f64(srgb_to_linear(chunk[0]) * exposure_gain) * r_gain;
        let mut g = linear_to_srgb_f64(srgb_to_linear(chunk[1]) * exposure_gain) * g_gain;
        let mut b = linear_to_srgb_f64(srgb_to_linear(chunk[2]) * exposure_gain) * b_gain;

        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        r = luma + (r - luma) * sat_mult;
        g = luma + (g - luma) * sat_mult;
        b = luma + (b - luma) * sat_mult;

        stage.push(r.clamp(0.0, 255.0));
        stage.push(g.clamp(0.0, 255.0));
        stage.push(b.clamp(0.0, 255.0));
    }

    let mut out = Vec::with_capacity(img.pixels.len());
    if adj.sharpen_amount > 0.0 && img.width >= 3 && img.height >= 3 {
        let w = img.width;
        let h = img.height;
        for y in 0..h {
            for x in 0..w {
                let idx = (y * w + x) * 3;
                if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
                    out.push(stage[idx].round().clamp(0.0, 255.0) as u8);
                    out.push(stage[idx + 1].round().clamp(0.0, 255.0) as u8);
                    out.push(stage[idx + 2].round().clamp(0.0, 255.0) as u8);
                    continue;
                }
                for c in 0..3 {
                    let mut sum = 0.0;
                    for dy in -1_isize..=1 {
                        for dx in -1_isize..=1 {
                            let ny = (y as isize + dy) as usize;
                            let nx = (x as isize + dx) as usize;
                            sum += stage[(ny * w + nx) * 3 + c];
                        }
                    }
                    let blur = sum / 9.0;
                    let cur = stage[idx + c];
                    let sharpened = cur + adj.sharpen_amount * (cur - blur);
                    out.push(sharpened.round().clamp(0.0, 255.0) as u8);
                }
            }
        }
    } else {
        for v in stage {
            out.push(v.round().clamp(0.0, 255.0) as u8);
        }
    }

    RgbImage {
        width: img.width,
        height: img.height,
        pixels: out,
    }
}

// PT-BR: Resumo numérico de luminância, recorte, médias RGB e foco de uma imagem.
// EN-GB: Numeric snapshot of luminance, clipping, RGB means, and focus score for an image.
// AI-CTX: Reuses compute_photometric_stats and compute_grayscale_focus_score.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhotoMetricsSnapshot {
    pub width: usize,
    pub height: usize,
    pub sha256: String,
    pub mean_luma: f64,
    pub median_luma: f64,
    pub p02_luma: u8,
    pub p98_luma: u8,
    pub shadow_clip_ratio: f64,
    pub highlight_clip_ratio: f64,
    pub mean_r: f64,
    pub mean_g: f64,
    pub mean_b: f64,
    pub focus_score: Option<f64>,
}

// PT-BR: Variação entre os metadados antes e depois da edição não destrutiva.
// EN-GB: Delta between before and after metadata for a non-destructive retouch.
// AI-CTX: Enables concise auditable reporting without inspecting pixel buffers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MetricsDelta {
    pub mean_luma_delta: f64,
    pub median_luma_delta: f64,
    pub shadow_clip_ratio_delta: f64,
    pub highlight_clip_ratio_delta: f64,
    pub focus_score_delta: Option<f64>,
}

// PT-BR: Par completo de metadados antes/depois e seus deltas.
// EN-GB: Complete before/after metadata pair with computed deltas.
// AI-CTX: Embedded in RetouchReport JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BeforeAfterMetadata {
    pub before: PhotoMetricsSnapshot,
    pub after: PhotoMetricsSnapshot,
    pub delta: MetricsDelta,
}

// PT-BR: Calcula métricas fotométricas e de foco para um RgbImage.
// EN-GB: Computes photometric and focus metrics for an RgbImage.
// AI-CTX: Returns None for focus_score on images smaller than 3x3.
#[must_use]
pub fn compute_photo_metrics(img: &RgbImage, sha256: String) -> PhotoMetricsSnapshot {
    let stats = compute_photometric_stats(&img.pixels, img.width, img.height);
    let mut luma = Vec::with_capacity(img.width * img.height);
    for chunk in img.pixels.as_chunks::<3>().0 {
        let y = 0.2126 * f64::from(chunk[0])
            + 0.7152 * f64::from(chunk[1])
            + 0.0722 * f64::from(chunk[2]);
        luma.push(y.round().clamp(0.0, 255.0) as u8);
    }
    let focus_score = compute_grayscale_focus_score(&luma, img.width, img.height).map(|s| s.score);

    match stats {
        Some(s) => PhotoMetricsSnapshot {
            width: s.width,
            height: s.height,
            sha256,
            mean_luma: s.mean_luma,
            median_luma: s.median_luma,
            p02_luma: s.p02_luma,
            p98_luma: s.p98_luma,
            shadow_clip_ratio: s.shadow_clip_ratio,
            highlight_clip_ratio: s.highlight_clip_ratio,
            mean_r: s.mean_r,
            mean_g: s.mean_g,
            mean_b: s.mean_b,
            focus_score,
        },
        None => PhotoMetricsSnapshot {
            width: img.width,
            height: img.height,
            sha256,
            mean_luma: 0.0,
            median_luma: 0.0,
            p02_luma: 0,
            p98_luma: 0,
            shadow_clip_ratio: 0.0,
            highlight_clip_ratio: 0.0,
            mean_r: 0.0,
            mean_g: 0.0,
            mean_b: 0.0,
            focus_score,
        },
    }
}

// PT-BR: Passo individual na pilha reversível (undo) de uma receita Retouch.
// EN-GB: Single entry in the reversible undo stack of a Retouch recipe.
// AI-CTX: Stores previous and applied adjustments so edits can be cleanly rolled back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetouchUndoStep {
    pub step_index: usize,
    pub previous_adjustments: RetouchAdjustments,
    pub applied_adjustments: RetouchAdjustments,
    pub rationale: String,
}

// PT-BR: Receita reversível não destrutiva vinculada ao SHA-256 do arquivo original.
// EN-GB: Reversible non-destructive recipe bound to the original file's SHA-256.
// AI-CTX: Links optionally to selections.json via selection_id and SELECTIONS_SCHEMA_VERSION.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetouchRecipe {
    pub schema_version: String,
    pub recipe_id: String,
    pub source_filename: String,
    pub source_sha256: String,
    pub output_copy_filename: Option<String>,
    pub selection_id: Option<String>,
    pub selections_schema_version: Option<String>,
    pub requested_adjustments: RetouchAdjustments,
    pub applied_adjustments: RetouchAdjustments,
    pub was_clamped: bool,
    pub reverted: bool,
    pub undo_stack: Vec<RetouchUndoStep>,
    pub policy: RetouchSafetyPolicy,
}

impl RetouchRecipe {
    // PT-BR: Reverte o último passo registrado na pilha de undo da receita.
    // EN-GB: Reverts the last recorded step in the recipe's undo stack.
    // AI-CTX: Restores applied_adjustments to previous_adjustments; marks reverted when stack empties.
    pub fn undo_last_step(&mut self) -> bool {
        if let Some(step) = self.undo_stack.pop() {
            self.applied_adjustments = step.previous_adjustments;
            self.reverted = self.undo_stack.is_empty();
            true
        } else {
            self.reverted = true;
            false
        }
    }
}

// PT-BR: Relatório retornado ao desfazer uma cópia gerada por uma receita Retouch.
// EN-GB: Report returned when undoing a copy generated by a Retouch recipe.
// AI-CTX: Confirms the original source file remained untouched and matched its SHA-256.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetouchUndoReport {
    pub recipe_id: String,
    pub source_filename: String,
    pub original_file_untouched: bool,
    pub copy_removed: bool,
    pub reverted: bool,
}

// PT-BR: Reverte uma saída Retouch removendo apenas a cópia gerada após validar o SHA-256 do original.
// EN-GB: Reverts a Retouch output by removing only the generated copy after verifying original SHA-256.
// AI-CTX: Refuses to delete or touch the original photo file under all circumstances.
pub fn undo_retouch_output(
    recipe_path: &Path,
    source_photo_path: &Path,
) -> Result<RetouchUndoReport, RetouchError> {
    let recipe_bytes = fs::read(recipe_path).map_err(|source| RetouchError::Io {
        path: recipe_path.to_path_buf(),
        source,
    })?;
    let mut recipe: RetouchRecipe = serde_json::from_slice(&recipe_bytes)?;

    let src_meta = fs::metadata(source_photo_path).map_err(|source| RetouchError::Io {
        path: source_photo_path.to_path_buf(),
        source,
    })?;
    if !src_meta.is_file() {
        return Err(RetouchError::NotASinglePhotoFile(
            source_photo_path.to_path_buf(),
        ));
    }
    let src_bytes = fs::read(source_photo_path).map_err(|source| RetouchError::Io {
        path: source_photo_path.to_path_buf(),
        source,
    })?;
    let actual_sha256 = sha256_hex(&src_bytes);
    if actual_sha256 != recipe.source_sha256 {
        return Err(RetouchError::OriginalModified {
            expected_sha256: recipe.source_sha256,
            actual_sha256,
        });
    }

    let mut copy_removed = false;
    if let Some(copy_name) = recipe.output_copy_filename.as_deref() {
        let parent = recipe_path.parent().unwrap_or_else(|| Path::new("."));
        let copy_path = parent.join(copy_name);
        if copy_path == source_photo_path {
            return Err(RetouchError::OutputMatchesSource(copy_path));
        }
        if let (Ok(canon_copy), Ok(canon_src)) = (
            fs::canonicalize(&copy_path),
            fs::canonicalize(source_photo_path),
        ) {
            if canon_copy == canon_src {
                return Err(RetouchError::OutputMatchesSource(copy_path));
            }
        }
        if copy_path.exists() {
            fs::remove_file(&copy_path).map_err(|source| RetouchError::Io {
                path: copy_path,
                source,
            })?;
            copy_removed = true;
        }
    }

    recipe.undo_last_step();

    Ok(RetouchUndoReport {
        recipe_id: recipe.recipe_id,
        source_filename: recipe.source_filename,
        original_file_untouched: true,
        copy_removed,
        reverted: true,
    })
}

// PT-BR: Tipo de provedor opcional de sugestões de IA (agnóstico, sem lock-in).
// EN-GB: Optional AI suggestion provider kind (provider-agnostic, no vendor lock-in).
// AI-CTX: Supports local loopback endpoints or any user-supplied API provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AiProviderKind {
    #[default]
    Disabled,
    LocalEndpoint,
    OpenAiCompatible,
    AnthropicCompatible,
    GeminiCompatible,
    Custom(String),
}

// PT-BR: Origem permitida para credenciais do usuário (nunca chave inline em chat ou Git).
// EN-GB: Allowed source for user-supplied credentials (never inline keys in chat or Git).
// AI-CTX: Intentionally omits any inline raw secret variant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CredentialSource {
    #[default]
    None,
    EnvVar(String),
    LocalVaultPath(PathBuf),
}

impl CredentialSource {
    #[must_use]
    pub fn kind_label(&self) -> &'static str {
        match self {
            Self::None => "none",
            Self::EnvVar(_) => "env_var",
            Self::LocalVaultPath(_) => "local_vault",
        }
    }
}

// PT-BR: Configuração do gate de sugestões de IA (desabilitado por padrão).
// EN-GB: Configuration for the AI suggestion gate (disabled by default).
// AI-CTX: allow_photo_upload must stay false so client photos never leave the machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct AiSuggestionGateConfig {
    pub enabled: bool,
    pub provider: AiProviderKind,
    pub endpoint_url: Option<String>,
    pub credential_source: CredentialSource,
    pub allow_photo_upload: bool,
}

// PT-BR: Estado avaliado do gate de sugestões de IA para relatórios transparentes.
// EN-GB: Evaluated status of the AI suggestion gate for transparent reporting.
// AI-CTX: Never includes any credential value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiSuggestionGateStatus {
    DisabledByDefault,
    CompiledFeatureDisabled,
    ReadyLocal,
    ReadyUserCredential,
    BlockedInvalidConfig,
    BlockedMissingCredential,
    BlockedPhotoUploadForbidden,
}

// PT-BR: Resumo serializável do gate de sugestões de IA (sem segredos).
// EN-GB: Serialisable summary of the AI suggestion gate (secret-free).
// AI-CTX: Safe to embed in RetouchReport JSON and CLI output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiSuggestionGateSummary {
    pub enabled: bool,
    pub feature_compiled: bool,
    pub status: AiSuggestionGateStatus,
    pub provider: AiProviderKind,
    pub credential_source_kind: String,
    pub allow_photo_upload: bool,
}

// PT-BR: Requisição de sugestão contendo apenas estatísticas numéricas (nunca pixels brutos).
// EN-GB: Suggestion request containing only numeric stats (never raw client photo bytes).
// AI-CTX: Enforces privacy-by-construction across all providers.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RetouchSuggestionRequest {
    pub source_filename: String,
    pub photometric_stats: PhotometricStats,
}

// PT-BR: Sugestão retornada por um provedor de IA, sempre consultiva e limitada.
// EN-GB: Suggestion returned by an AI provider, always advisory and clamped.
// AI-CTX: advisory_only is forced true by request_ai_suggestion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetouchSuggestion {
    pub provider_id: String,
    pub proposed_adjustments: RetouchAdjustments,
    pub was_clamped: bool,
    pub advisory_only: bool,
    pub rationale: String,
}

// PT-BR: Trait agnóstica para provedores locais ou externos de sugestão de Retouch.
// EN-GB: Provider-agnostic trait for local or external Retouch suggestion providers.
// AI-CTX: Prevents single-vendor lock-in and simplifies mock-based acceptance tests.
pub trait RetouchSuggestionProvider {
    fn provider_id(&self) -> &str;
    fn suggest(
        &self,
        request: &RetouchSuggestionRequest,
    ) -> Result<RetouchSuggestion, RetouchError>;
}

// PT-BR: Valida que o nome da variável de ambiente não é uma chave secreta colada diretamente.
// EN-GB: Validates that an environment variable name is valid and not a pasted raw secret key.
// AI-CTX: Delegates to ai_provider::validate_env_var_name so rejected raw secrets are never echoed.
pub fn validate_env_var_name(name: &str) -> Result<(), RetouchError> {
    crate::ai_provider::validate_env_var_name(name)
        .map_err(|err| RetouchError::InvalidCredentialConfig(err.to_string()))
}

// PT-BR: Permite apenas endpoints de loopback local para IA local (sem saída de rede nem spoofing de prefixo).
// EN-GB: Allows only loopback endpoints for local AI (no external network egress or prefix spoofing).
// AI-CTX: Uses ai_provider::validate_endpoint_url in LocalLoopback mode to reject host spoofing (e.g. 127.0.0.1.evil.invalid) and embedded credentials.
pub fn validate_local_endpoint_url(url: &str) -> Result<(), RetouchError> {
    if !url.starts_with("http://") {
        return Err(RetouchError::InvalidCredentialConfig(String::from(
            "local AI endpoint must use loopback http://127.0.0.1, http://localhost, or http://[::1]",
        )));
    }
    crate::ai_provider::validate_endpoint_url(crate::ai_provider::ProviderMode::LocalLoopback, url)
        .map_err(|err| RetouchError::InvalidCredentialConfig(err.to_string()))
}

// PT-BR: Valida que o caminho do cofre local é absoluto e não aponta para `.git` ou traversal `..`.
// EN-GB: Validates that a local vault path is absolute and avoids `.git` or `..` traversal.
// AI-CTX: Prevents accidental reading of repository-tracked secrets.
pub fn validate_vault_path(path: &Path) -> Result<(), RetouchError> {
    if !path.is_absolute() {
        return Err(RetouchError::InvalidCredentialConfig(String::from(
            "local vault path must be absolute",
        )));
    }
    for comp in path.components() {
        match comp {
            Component::ParentDir => {
                return Err(RetouchError::InvalidCredentialConfig(String::from(
                    "local vault path must not contain '..'",
                )));
            }
            Component::Normal(seg) if seg == ".git" => {
                return Err(RetouchError::InvalidCredentialConfig(String::from(
                    "local vault path must not point inside .git",
                )));
            }
            _ => {}
        }
    }
    Ok(())
}

// PT-BR: Avalia o status do gate de sugestões de IA sem expor nenhum segredo.
// EN-GB: Evaluates the AI suggestion gate status without exposing any secret.
// AI-CTX: Uses injected env_lookup so tests remain hermetic and side-effect-free.
pub fn evaluate_ai_suggestion_gate<F>(
    config: &AiSuggestionGateConfig,
    env_lookup: F,
) -> AiSuggestionGateSummary
where
    F: Fn(&str) -> Option<String>,
{
    let feature_compiled = cfg!(feature = "retouch-ai-suggestions");
    let credential_source_kind = String::from(config.credential_source.kind_label());

    if !config.enabled {
        return AiSuggestionGateSummary {
            enabled: false,
            feature_compiled,
            status: AiSuggestionGateStatus::DisabledByDefault,
            provider: config.provider.clone(),
            credential_source_kind,
            allow_photo_upload: config.allow_photo_upload,
        };
    }

    if config.allow_photo_upload {
        return AiSuggestionGateSummary {
            enabled: true,
            feature_compiled,
            status: AiSuggestionGateStatus::BlockedPhotoUploadForbidden,
            provider: config.provider.clone(),
            credential_source_kind,
            allow_photo_upload: true,
        };
    }

    if !feature_compiled {
        return AiSuggestionGateSummary {
            enabled: true,
            feature_compiled: false,
            status: AiSuggestionGateStatus::CompiledFeatureDisabled,
            provider: config.provider.clone(),
            credential_source_kind,
            allow_photo_upload: false,
        };
    }

    let status = match config.provider {
        AiProviderKind::Disabled => AiSuggestionGateStatus::BlockedInvalidConfig,
        AiProviderKind::LocalEndpoint => match config.endpoint_url.as_deref() {
            Some(url) if validate_local_endpoint_url(url).is_ok() => {
                AiSuggestionGateStatus::ReadyLocal
            }
            _ => AiSuggestionGateStatus::BlockedInvalidConfig,
        },
        AiProviderKind::OpenAiCompatible
        | AiProviderKind::AnthropicCompatible
        | AiProviderKind::GeminiCompatible
        | AiProviderKind::Custom(_) => match &config.credential_source {
            CredentialSource::None => AiSuggestionGateStatus::BlockedMissingCredential,
            CredentialSource::EnvVar(var_name) => {
                if validate_env_var_name(var_name).is_err() {
                    AiSuggestionGateStatus::BlockedInvalidConfig
                } else if env_lookup(var_name).is_some_and(|v| !v.trim().is_empty()) {
                    AiSuggestionGateStatus::ReadyUserCredential
                } else {
                    AiSuggestionGateStatus::BlockedMissingCredential
                }
            }
            CredentialSource::LocalVaultPath(path) => {
                if validate_vault_path(path).is_err() {
                    AiSuggestionGateStatus::BlockedInvalidConfig
                } else if fs::read_to_string(path).is_ok_and(|v| !v.trim().is_empty()) {
                    AiSuggestionGateStatus::ReadyUserCredential
                } else {
                    AiSuggestionGateStatus::BlockedMissingCredential
                }
            }
        },
    };

    AiSuggestionGateSummary {
        enabled: true,
        feature_compiled,
        status,
        provider: config.provider.clone(),
        credential_source_kind,
        allow_photo_upload: false,
    }
}

// PT-BR: Solicita uma sugestão opcional através do gate protegido e faz clamping da saída.
// EN-GB: Requests an optional suggestion through the protected gate and clamps the output.
// AI-CTX: Returns Ok(None) when disabled; rejects photo upload; never returns raw credentials.
pub fn request_ai_suggestion<F>(
    config: &AiSuggestionGateConfig,
    provider: &dyn RetouchSuggestionProvider,
    request: &RetouchSuggestionRequest,
    env_lookup: F,
) -> Result<Option<RetouchSuggestion>, RetouchError>
where
    F: Fn(&str) -> Option<String>,
{
    if !config.enabled {
        return Ok(None);
    }
    if config.allow_photo_upload {
        return Err(RetouchError::AiPolicyViolation(
            "client photo upload is forbidden",
        ));
    }

    #[cfg(not(feature = "retouch-ai-suggestions"))]
    {
        let _ = (provider, request, env_lookup);
        Err(RetouchError::AiFeatureGateDisabled)
    }

    #[cfg(feature = "retouch-ai-suggestions")]
    {
        let summary = evaluate_ai_suggestion_gate(config, env_lookup);
        match summary.status {
            AiSuggestionGateStatus::ReadyLocal | AiSuggestionGateStatus::ReadyUserCredential => {
                let mut suggestion = provider.suggest(request)?;
                let (clamped, was_clamped) = suggestion.proposed_adjustments.clamped()?;
                suggestion.proposed_adjustments = clamped;
                suggestion.was_clamped = was_clamped || suggestion.was_clamped;
                suggestion.advisory_only = true;
                Ok(Some(suggestion))
            }
            AiSuggestionGateStatus::BlockedInvalidConfig => {
                Err(RetouchError::InvalidCredentialConfig(String::from(
                    "invalid AI provider or credential configuration",
                )))
            }
            AiSuggestionGateStatus::BlockedMissingCredential => {
                Err(RetouchError::MissingCredential(format!(
                    "credential source '{}' is missing or empty",
                    config.credential_source.kind_label()
                )))
            }
            AiSuggestionGateStatus::BlockedPhotoUploadForbidden => Err(
                RetouchError::AiPolicyViolation("client photo upload is forbidden"),
            ),
            AiSuggestionGateStatus::DisabledByDefault => Ok(None),
            AiSuggestionGateStatus::CompiledFeatureDisabled => {
                Err(RetouchError::AiFeatureGateDisabled)
            }
        }
    }
}

// PT-BR: Opções de execução do Zorya Retouch por foto (dry-run por padrão).
// EN-GB: Per-photo Zorya Retouch execution options (dry-run by default).
// AI-CTX: When output_dir is None, no files are created on disk.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RetouchOptions {
    pub output_dir: Option<PathBuf>,
    pub adjustments: RetouchAdjustments,
    pub selection_id: Option<String>,
    pub ai_gate: AiSuggestionGateConfig,
}

// PT-BR: Relatório conciso e auditável de uma execução por foto do Zorya Retouch.
// EN-GB: Concise, auditable report for a single-photo Zorya Retouch run.
// AI-CTX: Records recipe, before/after metadata, AI gate status, and safety policy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RetouchReport {
    pub schema_version: String,
    pub dry_run: bool,
    pub original_file_untouched: bool,
    pub source_filename: String,
    pub source_sha256: String,
    pub output_copy_filename: Option<String>,
    pub recipe_filename: Option<String>,
    pub recipe: RetouchRecipe,
    pub before_after: BeforeAfterMetadata,
    pub ai_suggestion_gate: AiSuggestionGateSummary,
    pub policy: RetouchSafetyPolicy,
    pub summary: String,
}

fn write_bytes_atomic_no_overwrite(path: &Path, bytes: &[u8]) -> Result<(), RetouchError> {
    if path.exists() {
        return Err(RetouchError::OutputAlreadyExists(path.to_path_buf()));
    }
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(|source| RetouchError::Io {
        path: parent.to_path_buf(),
        source,
    })?;
    let seq = RETOUCH_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(".retouch-tmp-{}-{seq}", std::process::id());
    let tmp_path = parent.join(tmp_name);

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|source| RetouchError::Io {
            path: tmp_path.clone(),
            source,
        })?;
    file.write_all(bytes).map_err(|source| RetouchError::Io {
        path: tmp_path.clone(),
        source,
    })?;
    file.sync_all().map_err(|source| RetouchError::Io {
        path: tmp_path.clone(),
        source,
    })?;
    drop(file);

    if path.exists() {
        let _ = fs::remove_file(&tmp_path);
        return Err(RetouchError::OutputAlreadyExists(path.to_path_buf()));
    }
    fs::rename(&tmp_path, path).map_err(|source| {
        let _ = fs::remove_file(&tmp_path);
        RetouchError::Io {
            path: path.to_path_buf(),
            source,
        }
    })
}

// PT-BR: Executa Retouch não destrutivo em uma única foto, gravando cópia BMP e receita se solicitado.
// EN-GB: Runs non-destructive Retouch on a single photo, writing BMP copy and recipe if requested.
// AI-CTX: Verifies original file SHA-256 is unchanged at the end of the run.
pub fn run_single_photo_retouch(
    photo_path: &Path,
    options: &RetouchOptions,
) -> Result<RetouchReport, RetouchError> {
    let (applied_adjustments, was_clamped) = options.adjustments.clamped()?;
    let (before_img, source_sha256) = load_single_photo_rgb(photo_path)?;
    let before = compute_photo_metrics(&before_img, source_sha256.clone());

    let after_img = apply_retouch_to_rgb(&before_img, &applied_adjustments);
    let after_bmp = encode_bmp_24(&after_img)?;
    let after_sha256 = sha256_hex(&after_bmp);
    let after = compute_photo_metrics(&after_img, after_sha256);

    let focus_score_delta = match (before.focus_score, after.focus_score) {
        (Some(b), Some(a)) => Some(a - b),
        _ => None,
    };
    let before_after = BeforeAfterMetadata {
        delta: MetricsDelta {
            mean_luma_delta: after.mean_luma - before.mean_luma,
            median_luma_delta: after.median_luma - before.median_luma,
            shadow_clip_ratio_delta: after.shadow_clip_ratio - before.shadow_clip_ratio,
            highlight_clip_ratio_delta: after.highlight_clip_ratio - before.highlight_clip_ratio,
            focus_score_delta,
        },
        before,
        after,
    };

    let source_filename = photo_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| String::from("photo"));
    let stem = photo_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| String::from("photo"));

    let recipe_seed = format!(
        "{source_filename}|{source_sha256}|{:.4}|{:.4}|{:.4}|{:.4}|{:.4}",
        applied_adjustments.exposure_ev,
        applied_adjustments.temperature_shift,
        applied_adjustments.tint_shift,
        applied_adjustments.saturation_delta,
        applied_adjustments.sharpen_amount
    );
    let recipe_id = format!("retouch-{:016x}", fnv1a_64(recipe_seed.as_bytes()));

    let output_copy_filename = options
        .output_dir
        .as_ref()
        .map(|_| format!("{stem}.retouch.bmp"));
    let recipe_filename = options
        .output_dir
        .as_ref()
        .map(|_| format!("{stem}.retouch.recipe.json"));

    let selections_schema_version = options
        .selection_id
        .as_ref()
        .map(|_| String::from(SELECTIONS_SCHEMA_VERSION));

    let policy = RetouchSafetyPolicy::default();
    let recipe = RetouchRecipe {
        schema_version: String::from(RETOUCH_RECIPE_SCHEMA_VERSION),
        recipe_id,
        source_filename: source_filename.clone(),
        source_sha256: source_sha256.clone(),
        output_copy_filename: output_copy_filename.clone(),
        selection_id: options.selection_id.clone(),
        selections_schema_version,
        requested_adjustments: options.adjustments,
        applied_adjustments,
        was_clamped,
        reverted: false,
        undo_stack: vec![RetouchUndoStep {
            step_index: 0,
            previous_adjustments: RetouchAdjustments::default(),
            applied_adjustments,
            rationale: if was_clamped {
                String::from("bounded global photometric edit (clamped to safe limits)")
            } else {
                String::from("bounded global photometric edit")
            },
        }],
        policy: policy.clone(),
    };

    let dry_run = options.output_dir.is_none();
    if let (Some(dir), Some(copy_name), Some(rec_name)) = (
        options.output_dir.as_deref(),
        output_copy_filename.as_deref(),
        recipe_filename.as_deref(),
    ) {
        let copy_path = dir.join(copy_name);
        let recipe_path = dir.join(rec_name);
        if copy_path == photo_path || recipe_path == photo_path {
            return Err(RetouchError::OutputMatchesSource(photo_path.to_path_buf()));
        }
        let recipe_json = serde_json::to_vec_pretty(&recipe)?;
        write_bytes_atomic_no_overwrite(&copy_path, &after_bmp)?;
        write_bytes_atomic_no_overwrite(&recipe_path, &recipe_json)?;
    }

    // PT-BR: Verifica integridade SHA-256 do arquivo original após a operação.
    // EN-GB: Verifies original file SHA-256 integrity after the operation.
    // AI-CTX: Guarantees original_file_untouched is backed by runtime verification.
    let post_bytes = fs::read(photo_path).map_err(|source| RetouchError::Io {
        path: photo_path.to_path_buf(),
        source,
    })?;
    let post_sha256 = sha256_hex(&post_bytes);
    if post_sha256 != source_sha256 {
        return Err(RetouchError::OriginalModified {
            expected_sha256: source_sha256,
            actual_sha256: post_sha256,
        });
    }

    let ai_suggestion_gate =
        evaluate_ai_suggestion_gate(&options.ai_gate, |name| std::env::var(name).ok());
    let summary = format!(
        "{source_filename}: mode={} exposure={:+.2}EV temp={:+.2} tint={:+.2} sat={:+.2} sharp={:.2} clamped={} delta_luma={:+.2} originals_untouched=true",
        if dry_run { "dry-run" } else { "copy-written" },
        applied_adjustments.exposure_ev,
        applied_adjustments.temperature_shift,
        applied_adjustments.tint_shift,
        applied_adjustments.saturation_delta,
        applied_adjustments.sharpen_amount,
        was_clamped,
        before_after.delta.mean_luma_delta,
    );

    Ok(RetouchReport {
        schema_version: String::from(RETOUCH_REPORT_SCHEMA_VERSION),
        dry_run,
        original_file_untouched: true,
        source_filename,
        source_sha256,
        output_copy_filename,
        recipe_filename,
        recipe,
        before_after,
        ai_suggestion_gate,
        policy,
        summary,
    })
}

// PT-BR: Renderiza um relatório textual conciso para saída de CLI.
// EN-GB: Renders a concise plain-text report for CLI output.
// AI-CTX: Highlights dry-run state, clamping, deltas, AI gate status, and untouched originals.
#[must_use]
pub fn render_retouch_report_text(report: &RetouchReport) -> String {
    format!(
        "Zorya Retouch Report ({})\n{}\nrecipe_id={} ai_gate={:?} originals_untouched={}\n",
        report.schema_version,
        report.summary,
        report.recipe.recipe_id,
        report.ai_suggestion_gate.status,
        report.original_file_untouched
    )
}

// PT-BR: Grava RetouchReport em JSON de forma atômica, recusando sobrescrever arquivo existente.
// EN-GB: Writes RetouchReport JSON atomically, refusing to overwrite an existing file.
// AI-CTX: Matches write_lightroom_ai_report_json safety guarantees.
pub fn write_retouch_report_json(report: &RetouchReport, path: &Path) -> Result<(), RetouchError> {
    let json = serde_json::to_vec_pretty(report)?;
    write_bytes_atomic_no_overwrite(path, &json)
}

// PT-BR: Versão do contrato JSON do pipeline conservador de pele em modo seco (dry-run).
// EN-GB: JSON schema version for the conservative skin retouch dry-run pipeline contract.
// AI-CTX: Contract-only planning layer; never mutates pixels or files.
pub const RETOUCH_SKIN_DRY_RUN_SCHEMA_VERSION: &str = "zorya.retouch.skin.dry_run.v1";

// PT-BR: Limites conservadores para planejamento seco de pele preservando textura natural.
// EN-GB: Conservative bounds for dry-run skin planning while preserving natural texture.
// AI-CTX: Prevents over-smoothing and rejects non-finite values before planning.
pub const MIN_SKIN_TONE_EVENNESS: f64 = 0.0;
pub const MAX_SKIN_TONE_EVENNESS: f64 = 0.25;
pub const MIN_SKIN_TEXTURE_PRESERVATION: f64 = 0.80;
pub const MAX_SKIN_TEXTURE_PRESERVATION: f64 = 1.00;
pub const MIN_SKIN_SHINE_REDUCTION: f64 = 0.0;
pub const MAX_SKIN_SHINE_REDUCTION: f64 = 0.20;

// PT-BR: Parâmetros conservadores do pipeline de pele em modo seco; padrão é neutro.
// EN-GB: Conservative parameters for the dry-run skin pipeline; default is neutral.
// AI-CTX: texture_preservation defaults to 1.00 (maximum natural texture retention).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SkinRetouchParams {
    pub tone_evenness: f64,
    pub texture_preservation: f64,
    pub shine_reduction: f64,
}

impl Default for SkinRetouchParams {
    fn default() -> Self {
        Self {
            tone_evenness: 0.0,
            texture_preservation: 1.0,
            shine_reduction: 0.0,
        }
    }
}

impl SkinRetouchParams {
    // PT-BR: Rejeita parâmetros NaN ou infinitos antes do planejamento.
    // EN-GB: Rejects NaN or infinite parameters before planning.
    // AI-CTX: Boundary guard for library callers.
    pub fn validate_finite(&self) -> Result<(), RetouchError> {
        if !self.tone_evenness.is_finite() {
            return Err(RetouchError::InvalidAdjustment(
                "skin tone_evenness must be finite",
            ));
        }
        if !self.texture_preservation.is_finite() {
            return Err(RetouchError::InvalidAdjustment(
                "skin texture_preservation must be finite",
            ));
        }
        if !self.shine_reduction.is_finite() {
            return Err(RetouchError::InvalidAdjustment(
                "skin shine_reduction must be finite",
            ));
        }
        Ok(())
    }

    // PT-BR: Valida finitude e aplica clamping conservador, sinalizando se houve corte.
    // EN-GB: Validates finiteness and applies conservative clamping, reporting whether clamping occurred.
    // AI-CTX: Keeps every dry-run skin parameter inside safe, natural-looking limits.
    pub fn clamped(&self) -> Result<(Self, bool), RetouchError> {
        self.validate_finite()?;
        let clamped = Self {
            tone_evenness: self
                .tone_evenness
                .clamp(MIN_SKIN_TONE_EVENNESS, MAX_SKIN_TONE_EVENNESS),
            texture_preservation: self
                .texture_preservation
                .clamp(MIN_SKIN_TEXTURE_PRESERVATION, MAX_SKIN_TEXTURE_PRESERVATION),
            shine_reduction: self
                .shine_reduction
                .clamp(MIN_SKIN_SHINE_REDUCTION, MAX_SKIN_SHINE_REDUCTION),
        };
        let was_clamped = (clamped.tone_evenness - self.tone_evenness).abs() > f64::EPSILON
            || (clamped.texture_preservation - self.texture_preservation).abs() > f64::EPSILON
            || (clamped.shine_reduction - self.shine_reduction).abs() > f64::EPSILON;
        Ok((clamped, was_clamped))
    }

    // PT-BR: Retorna verdadeiro quando todos os parâmetros estão no estado neutro conservador.
    // EN-GB: Returns true when all parameters are at the conservative neutral baseline.
    // AI-CTX: tone_evenness=0.0, texture_preservation=1.0, shine_reduction=0.0.
    #[must_use]
    pub fn is_neutral(&self) -> bool {
        self.tone_evenness.abs() < f64::EPSILON
            && (self.texture_preservation - MAX_SKIN_TEXTURE_PRESERVATION).abs() < f64::EPSILON
            && self.shine_reduction.abs() < f64::EPSILON
    }
}

// PT-BR: Política explícita de segurança do pipeline conservador de pele em modo seco.
// EN-GB: Explicit safety policy for the conservative dry-run skin retouch pipeline.
// AI-CTX: Forces dry-run, single-photo, natural texture, and zero biometric/generative edits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinRetouchPipelinePolicy {
    pub dry_run_only: bool,
    pub single_photo_only: bool,
    pub preserves_natural_texture: bool,
    pub generative_smoothing_allowed: bool,
    pub face_geometry_changes_allowed: bool,
    pub biometric_identity_changes_allowed: bool,
    pub writes_pixels_or_files: bool,
    pub original_file_untouched: bool,
}

impl Default for SkinRetouchPipelinePolicy {
    fn default() -> Self {
        Self {
            dry_run_only: true,
            single_photo_only: true,
            preserves_natural_texture: true,
            generative_smoothing_allowed: false,
            face_geometry_changes_allowed: false,
            biometric_identity_changes_allowed: false,
            writes_pixels_or_files: false,
            original_file_untouched: true,
        }
    }
}

impl SkinRetouchPipelinePolicy {
    // PT-BR: Garante que nenhuma invariante conservadora de modo seco foi violada.
    // EN-GB: Ensures none of the conservative dry-run safety invariants are violated.
    // AI-CTX: Fails closed before generating a dry-run plan.
    pub fn validate(&self) -> Result<(), RetouchError> {
        if !self.dry_run_only {
            return Err(RetouchError::InvalidAdjustment(
                "skin retouch pipeline must stay dry_run_only",
            ));
        }
        if !self.single_photo_only {
            return Err(RetouchError::InvalidAdjustment(
                "skin retouch pipeline must stay single_photo_only",
            ));
        }
        if !self.preserves_natural_texture {
            return Err(RetouchError::InvalidAdjustment(
                "skin retouch pipeline must preserve natural texture",
            ));
        }
        if self.generative_smoothing_allowed {
            return Err(RetouchError::InvalidAdjustment(
                "generative skin smoothing is disallowed",
            ));
        }
        if self.face_geometry_changes_allowed {
            return Err(RetouchError::InvalidAdjustment(
                "face geometry changes are disallowed",
            ));
        }
        if self.biometric_identity_changes_allowed {
            return Err(RetouchError::InvalidAdjustment(
                "biometric identity changes are disallowed",
            ));
        }
        if self.writes_pixels_or_files {
            return Err(RetouchError::InvalidAdjustment(
                "skin retouch dry-run pipeline must not write pixels or files",
            ));
        }
        if !self.original_file_untouched {
            return Err(RetouchError::InvalidAdjustment(
                "original file must remain untouched",
            ));
        }
        Ok(())
    }
}

// PT-BR: Etapas determinísticas do pipeline conservador de pele em modo seco.
// EN-GB: Deterministic stages of the conservative dry-run skin retouch pipeline.
// AI-CTX: Ordered contract stages emitted in SkinRetouchDryRunPlan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkinRetouchStage {
    ValidateInputAndPolicy,
    MeasureSkinSafetyBounds,
    PlanToneEvenness,
    PlanTexturePreservation,
    PlanShineReduction,
    EmitDryRunPlan,
}

// PT-BR: Status individual de uma etapa planejada no modo seco.
// EN-GB: Per-stage status in a dry-run skin retouch plan.
// AI-CTX: Distinguishes active dry-run stages from neutral no-op stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkinRetouchStageStatus {
    PlannedDryRun,
    SkippedNeutral,
}

// PT-BR: Descrição estruturada de uma etapa do plano seco de pele.
// EN-GB: Structured entry describing a single stage in the dry-run skin plan.
// AI-CTX: Always advisory and side-effect-free.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkinRetouchStagePlan {
    pub order: usize,
    pub stage: SkinRetouchStage,
    pub status: SkinRetouchStageStatus,
    pub detail: String,
}

// PT-BR: Plano determinístico em modo seco do pipeline conservador de pele.
// EN-GB: Deterministic dry-run plan for the conservative skin retouch pipeline.
// AI-CTX: Never modifies pixels or writes files; suitable for review before any implementation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SkinRetouchDryRunPlan {
    pub schema_version: String,
    pub plan_id: String,
    pub dry_run: bool,
    pub pixels_modified: bool,
    pub files_written: bool,
    pub source_filename: String,
    pub source_sha256: String,
    pub requested_params: SkinRetouchParams,
    pub applied_params: SkinRetouchParams,
    pub was_clamped: bool,
    pub stages: Vec<SkinRetouchStagePlan>,
    pub policy: SkinRetouchPipelinePolicy,
    pub summary: String,
}

fn validate_skin_source_metadata(
    source_filename: &str,
    source_sha256: &str,
) -> Result<(), RetouchError> {
    if source_filename.trim().is_empty()
        || source_filename.contains('/')
        || source_filename.contains('\\')
        || source_filename.contains("..")
    {
        return Err(RetouchError::InvalidAdjustment(
            "source_filename must be a non-empty basename without path traversal",
        ));
    }
    if source_sha256.len() != 64 || !source_sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(RetouchError::InvalidAdjustment(
            "source_sha256 must be a 64-character hex string",
        ));
    }
    Ok(())
}

// PT-BR: Constrói um plano determinístico em modo seco do pipeline conservador de pele.
// EN-GB: Builds a deterministic dry-run plan for the conservative skin retouch pipeline.
// AI-CTX: Pure function; performs zero I/O and zero pixel mutation.
pub fn plan_skin_retouch_dry_run(
    source_filename: &str,
    source_sha256: &str,
    requested_params: &SkinRetouchParams,
    policy: &SkinRetouchPipelinePolicy,
) -> Result<SkinRetouchDryRunPlan, RetouchError> {
    validate_skin_source_metadata(source_filename, source_sha256)?;
    policy.validate()?;
    let (applied_params, was_clamped) = requested_params.clamped()?;
    let normalized_sha256 = source_sha256.to_ascii_lowercase();

    let seed = format!(
        "{RETOUCH_SKIN_DRY_RUN_SCHEMA_VERSION}|{source_filename}|{normalized_sha256}|{:.4}|{:.4}|{:.4}",
        applied_params.tone_evenness,
        applied_params.texture_preservation,
        applied_params.shine_reduction
    );
    let plan_id = format!("skin-dry-{:016x}", fnv1a_64(seed.as_bytes()));

    let tone_status = if applied_params.tone_evenness > f64::EPSILON {
        SkinRetouchStageStatus::PlannedDryRun
    } else {
        SkinRetouchStageStatus::SkippedNeutral
    };
    let shine_status = if applied_params.shine_reduction > f64::EPSILON {
        SkinRetouchStageStatus::PlannedDryRun
    } else {
        SkinRetouchStageStatus::SkippedNeutral
    };

    let stages = vec![
        SkinRetouchStagePlan {
            order: 0,
            stage: SkinRetouchStage::ValidateInputAndPolicy,
            status: SkinRetouchStageStatus::PlannedDryRun,
            detail: String::from("validate single-photo basename, SHA-256, and dry-run policy"),
        },
        SkinRetouchStagePlan {
            order: 1,
            stage: SkinRetouchStage::MeasureSkinSafetyBounds,
            status: SkinRetouchStageStatus::PlannedDryRun,
            detail: if was_clamped {
                String::from("requested parameters clamped to conservative skin safety bounds")
            } else {
                String::from("requested parameters within conservative skin safety bounds")
            },
        },
        SkinRetouchStagePlan {
            order: 2,
            stage: SkinRetouchStage::PlanToneEvenness,
            status: tone_status,
            detail: format!("tone_evenness={:.2}", applied_params.tone_evenness),
        },
        SkinRetouchStagePlan {
            order: 3,
            stage: SkinRetouchStage::PlanTexturePreservation,
            status: SkinRetouchStageStatus::PlannedDryRun,
            detail: format!(
                "texture_preservation={:.2}",
                applied_params.texture_preservation
            ),
        },
        SkinRetouchStagePlan {
            order: 4,
            stage: SkinRetouchStage::PlanShineReduction,
            status: shine_status,
            detail: format!("shine_reduction={:.2}", applied_params.shine_reduction),
        },
        SkinRetouchStagePlan {
            order: 5,
            stage: SkinRetouchStage::EmitDryRunPlan,
            status: SkinRetouchStageStatus::PlannedDryRun,
            detail: String::from("emit dry-run plan with zero pixel or file mutations"),
        },
    ];

    let summary = format!(
        "{source_filename}: mode=dry-run tone={:.2} texture={:.2} shine={:.2} clamped={} pixels_modified=false files_written=false",
        applied_params.tone_evenness,
        applied_params.texture_preservation,
        applied_params.shine_reduction,
        was_clamped,
    );

    Ok(SkinRetouchDryRunPlan {
        schema_version: String::from(RETOUCH_SKIN_DRY_RUN_SCHEMA_VERSION),
        plan_id,
        dry_run: true,
        pixels_modified: false,
        files_written: false,
        source_filename: String::from(source_filename),
        source_sha256: normalized_sha256,
        requested_params: *requested_params,
        applied_params,
        was_clamped,
        stages,
        policy: policy.clone(),
        summary,
    })
}
