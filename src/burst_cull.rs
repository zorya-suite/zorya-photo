// PT-BR: Motor da Camada 1 (sem ML) para agrupamento de rajadas por milissegundos,
// detecção de quase-duplicatas (dHash, pHash, histograma e bordas), seleção do melhor
// quadro por grupo, simulação dry-run e relatório explicável.
// EN-GB: Layer 1 (no-ML) engine for millisecond burst clustering, near-duplicate
// detection (dHash, pHash, histogram and edge similarity), best-pick selection per group,
// dry-run simulation and explainable reporting.
// AI-CTX: Zero new crate dependencies; pure deterministic Rust. Face/eye/pose ML models
// remain strictly disabled behind MlGateStatus until license and local runtime are verified.

use crate::focus::{compute_grayscale_focus_score, decode_jpeg_to_luma, FocusScore};
use crate::model::{normalize_extension, PhotoCandidate};
use crate::raw_meta::{
    extract_exif_datetime_original_from_jpeg, extract_raw_metadata_from_file, is_raw_extension,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use thiserror::Error;

static LAYER1_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

// PT-BR: Limiar padrão máximo entre capturas consecutivas na mesma rajada (em milissegundos).
// EN-GB: Default maximum gap between consecutive captures in the same burst (in milliseconds).
// AI-CTX: Configurable via Layer1BurstConfig::burst_max_gap_ms and CLI --burst-max-gap-ms.
pub const DEFAULT_BURST_MAX_GAP_MS: u64 = 2_000;

// PT-BR: Distância máxima padrão de Hamming para dHash (64 bits).
// EN-GB: Default maximum Hamming distance for 64-bit dHash.
// AI-CTX: Lower values are stricter; valid range is 0..=64.
pub const DEFAULT_MAX_DHASH_DISTANCE: u32 = 10;

// PT-BR: Distância máxima padrão de Hamming para pHash (64 bits).
// EN-GB: Default maximum Hamming distance for 64-bit pHash.
// AI-CTX: Lower values are stricter; valid range is 0..=64.
pub const DEFAULT_MAX_PHASH_DISTANCE: u32 = 12;

// PT-BR: Similaridade mínima padrão por interseção de histograma de luminância (0.0..=1.0).
// EN-GB: Default minimum luminance histogram intersection similarity (0.0..=1.0).
// AI-CTX: Higher values are stricter; must be finite and within [0.0, 1.0].
pub const DEFAULT_MIN_HISTOGRAM_SIMILARITY: f64 = 0.85;

// PT-BR: Similaridade mínima padrão de cosseno para mapa de bordas (0.0..=1.0).
// EN-GB: Default minimum cosine similarity for edge maps (0.0..=1.0).
// AI-CTX: Higher values are stricter; must be finite and within [0.0, 1.0].
pub const DEFAULT_MIN_EDGE_SIMILARITY: f64 = 0.75;

// PT-BR: Erros estruturados da validação, execução ou gravação de relatório da Camada 1.
// EN-GB: Structured errors returned by Layer 1 validation, execution or report writing.
// AI-CTX: Uses thiserror to match existing crate error conventions (LabExportError, DeliveryError).
#[derive(Debug, Error)]
pub enum BurstCullError {
    #[error("invalid max_dhash_distance {0}: expected 0..=64")]
    InvalidDhashThreshold(u32),

    #[error("invalid max_phash_distance {0}: expected 0..=64")]
    InvalidPhashThreshold(u32),

    #[error("invalid min_histogram_similarity {0}: expected finite value in 0.0..=1.0")]
    InvalidHistogramThreshold(f64),

    #[error("invalid min_edge_similarity {0}: expected finite value in 0.0..=1.0")]
    InvalidEdgeThreshold(f64),

    #[error(
        "face/eye/pose ML models are disabled behind a deferred gate until license and local runtime are verified"
    )]
    MlModelsDeferred,

    #[error("invalid layer1 report output path: {0}")]
    InvalidOutputPath(PathBuf),

    #[error("layer1 report parent directory does not exist: {0}")]
    MissingParentDirectory(PathBuf),

    #[error("refusing to overwrite existing layer1 report file: {0}")]
    TargetAlreadyExists(PathBuf),

    #[error("I/O error accessing {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to serialize layer1 report JSON: {source}")]
    Serialize {
        #[source]
        source: serde_json::Error,
    },
}

// PT-BR: Estado do gate adiado para modelos de ML (rosto/olhos/pose).
// EN-GB: Status of the deferred gate for ML models (face/eye/pose).
// AI-CTX: Always enabled=false, status="deferred" in Layer 1 until license and runtime verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MlGateStatus {
    pub enabled: bool,
    pub status: String,
    pub models: Vec<String>,
    pub reason: String,
}

impl Default for MlGateStatus {
    fn default() -> Self {
        Self {
            enabled: false,
            status: String::from("deferred"),
            models: vec![
                String::from("face"),
                String::from("eye"),
                String::from("pose"),
            ],
            reason: String::from(
                "face/eye/pose ML models disabled behind deferred gate until license and local runtime are verified",
            ),
        }
    }
}

// PT-BR: Configuração de limiares e execução da Camada 1 (dry-run ativo por padrão).
// EN-GB: Threshold and execution configuration for Layer 1 (dry-run enabled by default).
// AI-CTX: Call validate() before running; enable_ml_face_eye_pose=true always returns MlModelsDeferred.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Layer1BurstConfig {
    pub burst_max_gap_ms: u64,
    pub max_dhash_distance: u32,
    pub max_phash_distance: u32,
    pub min_histogram_similarity: f64,
    pub min_edge_similarity: f64,
    pub dry_run: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copy_kept_dir: Option<PathBuf>,
    pub enable_ml_face_eye_pose: bool,
}

impl Default for Layer1BurstConfig {
    fn default() -> Self {
        Self {
            burst_max_gap_ms: DEFAULT_BURST_MAX_GAP_MS,
            max_dhash_distance: DEFAULT_MAX_DHASH_DISTANCE,
            max_phash_distance: DEFAULT_MAX_PHASH_DISTANCE,
            min_histogram_similarity: DEFAULT_MIN_HISTOGRAM_SIMILARITY,
            min_edge_similarity: DEFAULT_MIN_EDGE_SIMILARITY,
            dry_run: true,
            copy_kept_dir: None,
            enable_ml_face_eye_pose: false,
        }
    }
}

impl Layer1BurstConfig {
    // PT-BR: Valida todos os limiares e impede ativação do gate de ML adiado.
    // EN-GB: Validates all thresholds and blocks activation of the deferred ML gate.
    // AI-CTX: Called at API entry and CLI startup so invalid settings fail fast before I/O.
    pub fn validate(&self) -> Result<(), BurstCullError> {
        if self.max_dhash_distance > 64 {
            return Err(BurstCullError::InvalidDhashThreshold(
                self.max_dhash_distance,
            ));
        }
        if self.max_phash_distance > 64 {
            return Err(BurstCullError::InvalidPhashThreshold(
                self.max_phash_distance,
            ));
        }
        if !self.min_histogram_similarity.is_finite()
            || !(0.0..=1.0).contains(&self.min_histogram_similarity)
        {
            return Err(BurstCullError::InvalidHistogramThreshold(
                self.min_histogram_similarity,
            ));
        }
        if !self.min_edge_similarity.is_finite() || !(0.0..=1.0).contains(&self.min_edge_similarity)
        {
            return Err(BurstCullError::InvalidEdgeThreshold(
                self.min_edge_similarity,
            ));
        }
        if self.enable_ml_face_eye_pose {
            return Err(BurstCullError::MlModelsDeferred);
        }
        Ok(())
    }
}

// PT-BR: Assinaturas visuais determinísticas extraídas de um buffer luma em tons de cinza.
// EN-GB: Deterministic visual features extracted from an 8-bit grayscale luma buffer.
// AI-CTX: Bundles dHash, pHash, 16-bin luminance histogram, edge signature and Laplacian focus score.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FrameVisualFeatures {
    pub dhash: u64,
    pub phash: u64,
    pub histogram: [f64; 16],
    #[serde(skip_serializing)]
    pub edge_signature: Vec<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus_score: Option<FocusScore>,
}

impl FrameVisualFeatures {
    // PT-BR: Extrai todas as características visuais da Camada 1 a partir de luma 8 bits.
    // EN-GB: Extracts all Layer 1 visual features from an 8-bit grayscale luma buffer.
    // AI-CTX: Returns None if buffer is empty or dimensions mismatch width * height.
    #[must_use]
    pub fn from_luma(luma: &[u8], width: usize, height: usize) -> Option<Self> {
        let dhash = compute_dhash_64(luma, width, height)?;
        let phash = compute_phash_64(luma, width, height)?;
        let histogram = compute_luma_histogram(luma)?;
        let edge_signature = compute_edge_signature(luma, width, height)?;
        let focus_score = compute_grayscale_focus_score(luma, width, height);
        Some(Self {
            dhash,
            phash,
            histogram,
            edge_signature,
            focus_score,
        })
    }
}

// PT-BR: Entrada normalizada de um quadro para o motor determinístico da Camada 1.
// EN-GB: Normalised per-frame input for the deterministic Layer 1 engine.
// AI-CTX: Allows both pure synthetic unit/acceptance tests and filesystem-backed PhotoCandidate runs.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer1FrameInput {
    pub path: PathBuf,
    pub byte_size: u64,
    pub timestamp_raw: Option<String>,
    pub timestamp_ms: Option<i64>,
    pub xmp_rating: Option<i8>,
    pub focus_score: Option<FocusScore>,
    pub features: Option<FrameVisualFeatures>,
}

impl Layer1FrameInput {
    // PT-BR: Cria uma entrada sintética de quadro diretamente de um buffer luma.
    // EN-GB: Builds a synthetic frame input directly from an 8-bit luma buffer.
    // AI-CTX: Used by synthetic acceptance tests without requiring disk fixtures or external codecs.
    #[must_use]
    pub fn from_luma(
        path: PathBuf,
        byte_size: u64,
        timestamp_raw: Option<&str>,
        xmp_rating: Option<i8>,
        luma: &[u8],
        width: usize,
        height: usize,
    ) -> Self {
        let features = FrameVisualFeatures::from_luma(luma, width, height);
        let focus_score = features.as_ref().and_then(|f| f.focus_score);
        let timestamp_ms = timestamp_raw.and_then(parse_timestamp_to_unix_ms);
        Self {
            path,
            byte_size,
            timestamp_raw: timestamp_raw.map(str::to_owned),
            timestamp_ms,
            xmp_rating,
            focus_score,
            features,
        }
    }
}

// PT-BR: Decisão final por quadro na avaliação de rajadas e quase-duplicatas.
// EN-GB: Final per-frame decision in burst and near-duplicate evaluation.
// AI-CTX: Serialised as lowercase strings ("kept", "rejected") for clean JSON reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BurstFrameDecisionStatus {
    Kept,
    Rejected,
}

// PT-BR: Motivo explícito de rejeição de um quadro dentro de um grupo de quase-duplicatas.
// EN-GB: Explicit rejection reason for a frame inside a near-duplicate group.
// AI-CTX: Keyed deterministically in Layer1BurstReport::rejection_reason_counts via code().
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum BurstRejectionReason {
    NearDuplicateOfBestPick,
    LowerFocusThanBestPick,
    LowerRatingThanBestPick,
    DeterministicTieBreak,
}

impl BurstRejectionReason {
    // PT-BR: Código estável do motivo de rejeição para contagens e integração com CLI/JSON.
    // EN-GB: Stable rejection reason code for aggregate counts and CLI/JSON integration.
    // AI-CTX: Matches RejectionReason::code() convention in model.rs.
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::NearDuplicateOfBestPick => "NearDuplicateOfBestPick",
            Self::LowerFocusThanBestPick => "LowerFocusThanBestPick",
            Self::LowerRatingThanBestPick => "LowerRatingThanBestPick",
            Self::DeterministicTieBreak => "DeterministicTieBreak",
        }
    }
}

// PT-BR: Métricas de similaridade visual entre dois quadros vizinhos no mesmo cluster temporal.
// EN-GB: Visual similarity metrics between two neighbouring frames in the same timestamp cluster.
// AI-CTX: Recorded for auditability and explainable reporting even when frames are split.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NeighborSimilarity {
    pub prev_path: PathBuf,
    pub curr_path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp_gap_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dhash_distance: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phash_distance: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub histogram_similarity: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edge_similarity: Option<f64>,
    pub is_near_duplicate: bool,
}

// PT-BR: Decisão explicável para um único quadro dentro de um grupo.
// EN-GB: Explainable decision record for a single frame inside a group.
// AI-CTX: Contains rejection_reasons (empty when Kept) and a human-readable explanation string.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BurstFrameDecision {
    pub path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus_score: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xmp_rating: Option<i8>,
    pub byte_size: u64,
    pub status: BurstFrameDecisionStatus,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rejection_reasons: Vec<BurstRejectionReason>,
    pub explanation: String,
}

// PT-BR: Grupo de quase-duplicatas dentro de um cluster de rajada, com melhor escolha eleita.
// EN-GB: Near-duplicate group inside a burst cluster, with its selected best pick.
// AI-CTX: Always contains at least one frame and exactly one Kept best_pick_path.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NearDuplicateGroup {
    pub group_id: usize,
    pub directory: PathBuf,
    pub best_pick_path: PathBuf,
    pub frame_count: usize,
    pub rejected_count: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub neighbor_comparisons: Vec<NeighborSimilarity>,
    pub frames: Vec<BurstFrameDecision>,
}

// PT-BR: Estado planejado ou executado da cópia não destrutiva de um quadro mantido.
// EN-GB: Planned or executed status of a non-destructive copy of a kept frame.
// AI-CTX: dry_run=true emits Planned (or SkippedExisting) without creating directories or files.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CopyPlanStatus {
    Planned,
    Copied,
    SkippedExisting,
    Error,
}

// PT-BR: Item individual do plano de simulação dry-run ou cópia não destrutiva.
// EN-GB: Per-file entry of the dry-run simulation or non-destructive copy plan.
// AI-CTX: Original source_path is never deleted or modified.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CopyPlanEntry {
    pub source_path: PathBuf,
    pub destination_path: PathBuf,
    pub status: CopyPlanStatus,
    pub bytes_written: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

// PT-BR: Relatório determinístico e explicável da execução da Camada 1 (sem ML).
// EN-GB: Deterministic, explainable report produced by Layer 1 (no-ML) execution.
// AI-CTX: Includes config, ml_gate (always deferred), group decisions, reason counts and copy_plan.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Layer1BurstReport {
    pub config: Layer1BurstConfig,
    pub ml_gate: MlGateStatus,
    pub total_frames: usize,
    pub timestamp_cluster_count: usize,
    pub group_count: usize,
    pub kept_count: usize,
    pub rejected_count: usize,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub rejection_reason_counts: BTreeMap<String, usize>,
    pub groups: Vec<NearDuplicateGroup>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub copy_plan: Vec<CopyPlanEntry>,
}

// PT-BR: Reduz um buffer luma 8 bits usando média de área determinística.
// EN-GB: Downsamples an 8-bit luma buffer using deterministic area averaging.
// AI-CTX: Supports arbitrary positive source and destination dimensions without external crates.
#[must_use]
pub fn downsample_luma_area(
    luma: &[u8],
    width: usize,
    height: usize,
    dst_w: usize,
    dst_h: usize,
) -> Option<Vec<f64>> {
    if width == 0 || height == 0 || dst_w == 0 || dst_h == 0 {
        return None;
    }
    let expected_len = width.checked_mul(height)?;
    if luma.len() != expected_len {
        return None;
    }
    let mut out = Vec::with_capacity(dst_w.checked_mul(dst_h)?);
    let src_w_f = width as f64;
    let src_h_f = height as f64;
    let dst_w_f = dst_w as f64;
    let dst_h_f = dst_h as f64;

    for dy in 0..dst_h {
        let y0 = (dy as f64 * src_h_f / dst_h_f).floor() as usize;
        let y1 = (((dy + 1) as f64 * src_h_f / dst_h_f).ceil() as usize)
            .max(y0 + 1)
            .min(height);
        for dx in 0..dst_w {
            let x0 = (dx as f64 * src_w_f / dst_w_f).floor() as usize;
            let x1 = (((dx + 1) as f64 * src_w_f / dst_w_f).ceil() as usize)
                .max(x0 + 1)
                .min(width);
            let mut sum = 0.0_f64;
            let mut count = 0_usize;
            for sy in y0..y1 {
                let row = sy * width;
                for sx in x0..x1 {
                    sum += f64::from(luma[row + sx]);
                    count += 1;
                }
            }
            out.push(if count == 0 { 0.0 } else { sum / count as f64 });
        }
    }
    Some(out)
}

// PT-BR: Calcula hash perceptual de diferença (dHash 64 bits) em grade 9x8.
// EN-GB: Computes a 64-bit difference perceptual hash (dHash) over a 9x8 grid.
// AI-CTX: Bit y*8+x is set when grid[y, x] < grid[y, x+1].
#[must_use]
pub fn compute_dhash_64(luma: &[u8], width: usize, height: usize) -> Option<u64> {
    let grid = downsample_luma_area(luma, width, height, 9, 8)?;
    let mut hash = 0_u64;
    for y in 0..8 {
        let row = y * 9;
        for x in 0..8 {
            if grid[row + x] < grid[row + x + 1] {
                hash |= 1_u64 << (y * 8 + x);
            }
        }
    }
    Some(hash)
}

// PT-BR: Calcula hash perceptual por DCT 2D separável (pHash 64 bits) em grade 32x32.
// EN-GB: Computes a 64-bit perceptual DCT hash (pHash) over a 32x32 grid.
// AI-CTX: Compares the 63 AC coefficients of the top-left 8x8 DCT block against their median.
#[must_use]
pub fn compute_phash_64(luma: &[u8], width: usize, height: usize) -> Option<u64> {
    let grid = downsample_luma_area(luma, width, height, 32, 32)?;
    let n = 32_usize;
    let n_f = n as f64;
    let pi_over_n = std::f64::consts::PI / n_f;

    // 1D DCT-II along rows (only first 8 frequency bins needed).
    let mut row_dct = vec![0.0_f64; n * 8];
    for y in 0..n {
        let row_offset = y * n;
        for u in 0..8 {
            let mut sum = 0.0_f64;
            for x in 0..n {
                sum += grid[row_offset + x] * (pi_over_n * (x as f64 + 0.5) * u as f64).cos();
            }
            row_dct[y * 8 + u] = sum;
        }
    }

    // 1D DCT-II along columns for the top-left 8x8 block.
    let mut coeffs = [0.0_f64; 64];
    for v in 0..8 {
        for u in 0..8 {
            let mut sum = 0.0_f64;
            for y in 0..n {
                sum += row_dct[y * 8 + u] * (pi_over_n * (y as f64 + 0.5) * v as f64).cos();
            }
            coeffs[v * 8 + u] = sum;
        }
    }

    // Median of the 63 AC coefficients (excluding DC at index 0).
    let mut ac: Vec<f64> = coeffs[1..].to_vec();
    ac.sort_by(|a, b| a.total_cmp(b));
    let median = ac[ac.len() / 2];

    let mut hash = 0_u64;
    for (idx, &coeff) in coeffs.iter().enumerate().skip(1) {
        if coeff > median {
            hash |= 1_u64 << idx;
        }
    }
    Some(hash)
}

// PT-BR: Calcula a distância de Hamming entre dois hashes de 64 bits.
// EN-GB: Computes the Hamming distance between two 64-bit hashes.
// AI-CTX: Returns count of differing bits in 0..=64.
#[must_use]
pub fn hamming_distance_u64(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

// PT-BR: Calcula histograma normalizado de luminância em 16 faixas.
// EN-GB: Computes a normalised 16-bin luminance histogram.
// AI-CTX: Bins are px >> 4; sums to 1.0 for non-empty buffers.
#[must_use]
pub fn compute_luma_histogram(luma: &[u8]) -> Option<[f64; 16]> {
    if luma.is_empty() {
        return None;
    }
    let mut bins = [0_usize; 16];
    for &px in luma {
        bins[(px >> 4) as usize] += 1;
    }
    let total = luma.len() as f64;
    let mut out = [0.0_f64; 16];
    for (i, &count) in bins.iter().enumerate() {
        out[i] = count as f64 / total;
    }
    Some(out)
}

// PT-BR: Similaridade por interseção entre dois histogramas normalizados de 16 faixas.
// EN-GB: Intersection similarity between two normalised 16-bin histograms.
// AI-CTX: Returns value in [0.0, 1.0] rounded to 4 decimals for deterministic reporting.
#[must_use]
pub fn histogram_intersection(a: &[f64; 16], b: &[f64; 16]) -> f64 {
    let raw: f64 = a.iter().zip(b.iter()).map(|(&x, &y)| x.min(y)).sum();
    ((raw.clamp(0.0, 1.0)) * 10_000.0).round() / 10_000.0
}

// PT-BR: Calcula assinatura de magnitude de bordas em grade 16x16 (14x14 células internas).
// EN-GB: Computes an edge-magnitude signature over a 16x16 grid (14x14 interior cells).
// AI-CTX: Pure finite-difference gradient magnitude (|right-left| + |down-up|).
#[must_use]
pub fn compute_edge_signature(luma: &[u8], width: usize, height: usize) -> Option<Vec<f64>> {
    let grid = downsample_luma_area(luma, width, height, 16, 16)?;
    let mut sig = Vec::with_capacity(14 * 14);
    for y in 1..15 {
        for x in 1..15 {
            let gx = (grid[y * 16 + x + 1] - grid[y * 16 + x - 1]).abs();
            let gy = (grid[(y + 1) * 16 + x] - grid[(y - 1) * 16 + x]).abs();
            sig.push(gx + gy);
        }
    }
    Some(sig)
}

// PT-BR: Calcula similaridade de cosseno entre duas assinaturas de bordas.
// EN-GB: Computes cosine similarity between two edge signatures.
// AI-CTX: Two flat frames (near-zero norm) return 1.0; one flat and one textured return 0.0.
#[must_use]
pub fn edge_cosine_similarity(a: &[f64], b: &[f64]) -> f64 {
    if a.is_empty() || a.len() != b.len() {
        return 0.0;
    }
    let mut dot = 0.0_f64;
    let mut norm_a_sq = 0.0_f64;
    let mut norm_b_sq = 0.0_f64;
    for (&x, &y) in a.iter().zip(b.iter()) {
        dot += x * y;
        norm_a_sq += x * x;
        norm_b_sq += y * y;
    }
    let norm_a = norm_a_sq.sqrt();
    let norm_b = norm_b_sq.sqrt();
    if norm_a <= 1e-12 && norm_b <= 1e-12 {
        return 1.0;
    }
    if norm_a <= 1e-12 || norm_b <= 1e-12 {
        return 0.0;
    }
    let sim = (dot / (norm_a * norm_b)).clamp(0.0, 1.0);
    (sim * 10_000.0).round() / 10_000.0
}

// PT-BR: Converte timestamp EXIF/ISO opcionalmente com milissegundos para Unix ms.
// EN-GB: Parses an EXIF/ISO timestamp (optionally with milliseconds) into Unix milliseconds.
// AI-CTX: Accepts YYYY:MM:DD HH:MM:SS[.mmm] and YYYY-MM-DDTHH:MM:SS[.mmm].
#[must_use]
pub fn parse_timestamp_to_unix_ms(ts: &str) -> Option<i64> {
    let trimmed = ts.trim();
    if trimmed.len() < 19 {
        return None;
    }
    let date_part = trimmed.get(0..10)?;
    let sep = trimmed.as_bytes().get(10).copied()?;
    if sep != b' ' && sep != b'T' {
        return None;
    }
    let time_part = trimmed.get(11..19)?;

    let date_sep1 = date_part.as_bytes().get(4).copied()?;
    let date_sep2 = date_part.as_bytes().get(7).copied()?;
    if !((date_sep1 == b':' && date_sep2 == b':') || (date_sep1 == b'-' && date_sep2 == b'-')) {
        return None;
    }
    if time_part.as_bytes().get(2).copied()? != b':'
        || time_part.as_bytes().get(5).copied()? != b':'
    {
        return None;
    }

    let year = date_part.get(0..4)?.parse::<i64>().ok()?;
    let month = date_part.get(5..7)?.parse::<u32>().ok()?;
    let day = date_part.get(8..10)?.parse::<u32>().ok()?;
    let hour = time_part.get(0..2)?.parse::<i64>().ok()?;
    let minute = time_part.get(3..5)?.parse::<i64>().ok()?;
    let second = time_part.get(6..8)?.parse::<i64>().ok()?;

    if year < 1970
        || !(1..=12).contains(&month)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
    {
        return None;
    }
    let max_day = days_in_month(year, month);
    if day == 0 || day > max_day {
        return None;
    }

    let millis: i64 = if let Some(rest) = trimmed.get(19..) {
        if let Some(frac) = rest.strip_prefix('.') {
            let digits: String = frac
                .chars()
                .take_while(char::is_ascii_digit)
                .take(3)
                .collect();
            if digits.is_empty() {
                0
            } else {
                let val = digits.parse::<i64>().ok()?;
                match digits.len() {
                    1 => val * 100,
                    2 => val * 10,
                    _ => val,
                }
            }
        } else {
            0
        }
    } else {
        0
    };

    let days = days_from_civil(year, month, day);
    let secs = days
        .checked_mul(86_400)?
        .checked_add(hour * 3_600 + minute * 60 + second)?;
    secs.checked_mul(1_000)?.checked_add(millis)
}

fn is_leap_year(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0)
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if is_leap_year(year) {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let m = i64::from(m);
    let d = i64::from(d);
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

// PT-BR: Compara dois quadros vizinhos segundo os limiares configuráveis de similaridade.
// EN-GB: Compares two neighbouring frames against configurable similarity thresholds.
// AI-CTX: Conservative: if either frame lacks visual features, is_near_duplicate is false.
fn compare_neighbors(
    prev: &Layer1FrameInput,
    curr: &Layer1FrameInput,
    config: &Layer1BurstConfig,
) -> NeighborSimilarity {
    let timestamp_gap_ms = match (prev.timestamp_ms, curr.timestamp_ms) {
        (Some(p), Some(c)) => Some(c - p),
        _ => None,
    };

    if let (Some(pf), Some(cf)) = (&prev.features, &curr.features) {
        let dhash_distance = hamming_distance_u64(pf.dhash, cf.dhash);
        let phash_distance = hamming_distance_u64(pf.phash, cf.phash);
        let histogram_similarity = histogram_intersection(&pf.histogram, &cf.histogram);
        let edge_similarity = edge_cosine_similarity(&pf.edge_signature, &cf.edge_signature);
        let is_near_duplicate = dhash_distance <= config.max_dhash_distance
            && phash_distance <= config.max_phash_distance
            && histogram_similarity >= config.min_histogram_similarity
            && edge_similarity >= config.min_edge_similarity;

        NeighborSimilarity {
            prev_path: prev.path.clone(),
            curr_path: curr.path.clone(),
            timestamp_gap_ms,
            dhash_distance: Some(dhash_distance),
            phash_distance: Some(phash_distance),
            histogram_similarity: Some(histogram_similarity),
            edge_similarity: Some(edge_similarity),
            is_near_duplicate,
        }
    } else {
        NeighborSimilarity {
            prev_path: prev.path.clone(),
            curr_path: curr.path.clone(),
            timestamp_gap_ms,
            dhash_distance: None,
            phash_distance: None,
            histogram_similarity: None,
            edge_similarity: None,
            is_near_duplicate: false,
        }
    }
}

// PT-BR: Seleciona deterministicamente o melhor quadro de um grupo de quase-duplicatas.
// EN-GB: Deterministically selects the best pick from a near-duplicate group.
// AI-CTX: Priority: focus_score desc, xmp_rating desc, byte_size desc, path asc.
fn select_best_pick_index(group: &[&Layer1FrameInput]) -> usize {
    let mut best_idx = 0_usize;
    for (idx, cand) in group.iter().enumerate().skip(1) {
        let best = group[best_idx];
        let cand_focus = cand.focus_score.map(|f| f.score);
        let best_focus = best.focus_score.map(|f| f.score);

        let is_better = match (cand_focus, best_focus) {
            (Some(cf), Some(bf)) if (cf - bf).abs() > f64::EPSILON => cf > bf,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            _ => match (cand.xmp_rating, best.xmp_rating) {
                (Some(cr), Some(br)) if cr != br => cr > br,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                _ => match cand.byte_size.cmp(&best.byte_size) {
                    std::cmp::Ordering::Greater => true,
                    std::cmp::Ordering::Less => false,
                    std::cmp::Ordering::Equal => cand.path < best.path,
                },
            },
        };

        if is_better {
            best_idx = idx;
        }
    }
    best_idx
}

// PT-BR: Executa o agrupamento temporal em milissegundos, similaridade visual e seleção
// do melhor quadro em memória, retornando um relatório totalmente explicável.
// EN-GB: Runs millisecond timestamp clustering, visual similarity grouping and best-pick
// selection in memory, returning a fully explainable report.
// AI-CTX: Pure function (no filesystem I/O); copy_plan is populated separately by execute_or_simulate_kept_copies.
pub fn analyze_layer1_frames(
    frames: &[Layer1FrameInput],
    config: &Layer1BurstConfig,
) -> Result<Layer1BurstReport, BurstCullError> {
    config.validate()?;

    let mut by_dir: BTreeMap<PathBuf, Vec<&Layer1FrameInput>> = BTreeMap::new();
    for frame in frames {
        let dir = frame
            .path
            .parent()
            .map_or_else(PathBuf::new, Path::to_path_buf);
        by_dir.entry(dir).or_default().push(frame);
    }

    let mut timestamp_cluster_count = 0_usize;
    let mut groups: Vec<NearDuplicateGroup> = Vec::new();
    let mut rejection_reason_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut kept_count = 0_usize;
    let mut rejected_count = 0_usize;
    let max_gap = config.burst_max_gap_ms as i64;

    for (directory, dir_frames) in by_dir {
        let mut timestamped: Vec<(i64, &Layer1FrameInput)> = Vec::new();
        let mut untimestamped: Vec<&Layer1FrameInput> = Vec::new();

        for frame in dir_frames {
            if let Some(ms) = frame.timestamp_ms {
                timestamped.push((ms, frame));
            } else {
                untimestamped.push(frame);
            }
        }

        timestamped.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.path.cmp(&b.1.path)));
        untimestamped.sort_by(|a, b| a.path.cmp(&b.path));

        // Build millisecond timestamp clusters.
        let mut clusters: Vec<Vec<&Layer1FrameInput>> = Vec::new();
        let mut current_cluster: Vec<(i64, &Layer1FrameInput)> = Vec::new();
        for item in timestamped {
            if let Some(prev) = current_cluster.last() {
                if item.0 - prev.0 <= max_gap {
                    current_cluster.push(item);
                } else {
                    clusters.push(current_cluster.drain(..).map(|(_, f)| f).collect());
                    current_cluster.push(item);
                }
            } else {
                current_cluster.push(item);
            }
        }
        if !current_cluster.is_empty() {
            clusters.push(current_cluster.into_iter().map(|(_, f)| f).collect());
        }
        for frame in untimestamped {
            clusters.push(vec![frame]);
        }

        // Partition each timestamp cluster into near-duplicate sub-groups by neighbor similarity.
        for cluster in clusters {
            timestamp_cluster_count += 1;
            let mut sub_group: Vec<&Layer1FrameInput> = Vec::new();
            let mut sub_neighbors: Vec<NeighborSimilarity> = Vec::new();

            for frame in cluster {
                if let Some(&prev) = sub_group.last() {
                    let sim = compare_neighbors(prev, frame, config);
                    if sim.is_near_duplicate {
                        sub_neighbors.push(sim);
                        sub_group.push(frame);
                    } else {
                        let group = finalize_near_duplicate_group(
                            groups.len() + 1,
                            &directory,
                            &sub_group,
                            std::mem::take(&mut sub_neighbors),
                            &mut rejection_reason_counts,
                            &mut kept_count,
                            &mut rejected_count,
                        );
                        groups.push(group);
                        sub_group.clear();
                        sub_group.push(frame);
                    }
                } else {
                    sub_group.push(frame);
                }
            }

            if !sub_group.is_empty() {
                let group = finalize_near_duplicate_group(
                    groups.len() + 1,
                    &directory,
                    &sub_group,
                    sub_neighbors,
                    &mut rejection_reason_counts,
                    &mut kept_count,
                    &mut rejected_count,
                );
                groups.push(group);
            }
        }
    }

    Ok(Layer1BurstReport {
        config: config.clone(),
        ml_gate: MlGateStatus::default(),
        total_frames: frames.len(),
        timestamp_cluster_count,
        group_count: groups.len(),
        kept_count,
        rejected_count,
        rejection_reason_counts,
        groups,
        copy_plan: Vec::new(),
    })
}

fn finalize_near_duplicate_group(
    group_id: usize,
    directory: &Path,
    members: &[&Layer1FrameInput],
    neighbor_comparisons: Vec<NeighborSimilarity>,
    rejection_reason_counts: &mut BTreeMap<String, usize>,
    kept_count: &mut usize,
    rejected_count: &mut usize,
) -> NearDuplicateGroup {
    let best_idx = select_best_pick_index(members);
    let best = members[best_idx];
    let best_focus = best.focus_score.map(|f| f.score);
    let best_name = best
        .path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("best-pick");

    let mut frame_decisions = Vec::with_capacity(members.len());
    let mut group_rejected = 0_usize;

    for (idx, frame) in members.iter().enumerate() {
        let frame_focus = frame.focus_score.map(|f| f.score);
        if idx == best_idx {
            *kept_count += 1;
            let explanation = if members.len() == 1 {
                format!("kept as unique frame in group #{group_id}")
            } else {
                format!(
                    "kept as best pick in near-duplicate group #{group_id} (focus={}; 1 of {} frames)",
                    format_opt_score(frame_focus),
                    members.len()
                )
            };
            frame_decisions.push(BurstFrameDecision {
                path: frame.path.clone(),
                timestamp: frame.timestamp_raw.clone(),
                focus_score: frame_focus,
                xmp_rating: frame.xmp_rating,
                byte_size: frame.byte_size,
                status: BurstFrameDecisionStatus::Kept,
                rejection_reasons: Vec::new(),
                explanation,
            });
        } else {
            *rejected_count += 1;
            group_rejected += 1;
            let mut reasons = vec![BurstRejectionReason::NearDuplicateOfBestPick];

            let focus_tied = match (frame_focus, best_focus) {
                (Some(ff), Some(bf)) if (bf - ff).abs() > f64::EPSILON => {
                    reasons.push(BurstRejectionReason::LowerFocusThanBestPick);
                    false
                }
                (None, Some(_)) => {
                    reasons.push(BurstRejectionReason::LowerFocusThanBestPick);
                    false
                }
                _ => true,
            };

            if focus_tied {
                match (frame.xmp_rating, best.xmp_rating) {
                    (Some(fr), Some(br)) if br > fr => {
                        reasons.push(BurstRejectionReason::LowerRatingThanBestPick);
                    }
                    (None, Some(_)) => {
                        reasons.push(BurstRejectionReason::LowerRatingThanBestPick);
                    }
                    _ => {
                        reasons.push(BurstRejectionReason::DeterministicTieBreak);
                    }
                }
            }

            for reason in &reasons {
                *rejection_reason_counts
                    .entry(reason.code().to_string())
                    .or_insert(0) += 1;
            }

            let reason_list: Vec<&str> = reasons.iter().map(|r| r.code()).collect();
            let explanation = format!(
                "rejected in group #{group_id}: {} (best pick: {best_name}, focus {} vs {})",
                reason_list.join(", "),
                format_opt_score(frame_focus),
                format_opt_score(best_focus),
            );
            frame_decisions.push(BurstFrameDecision {
                path: frame.path.clone(),
                timestamp: frame.timestamp_raw.clone(),
                focus_score: frame_focus,
                xmp_rating: frame.xmp_rating,
                byte_size: frame.byte_size,
                status: BurstFrameDecisionStatus::Rejected,
                rejection_reasons: reasons,
                explanation,
            });
        }
    }

    NearDuplicateGroup {
        group_id,
        directory: directory.to_path_buf(),
        best_pick_path: best.path.clone(),
        frame_count: members.len(),
        rejected_count: group_rejected,
        neighbor_comparisons,
        frames: frame_decisions,
    }
}

fn format_opt_score(score: Option<f64>) -> String {
    match score {
        Some(v) => format!("{v:.2}"),
        None => String::from("none"),
    }
}

// PT-BR: Planeja (dry-run) ou executa cópia não destrutiva apenas dos quadros mantidos.
// EN-GB: Plans (dry-run) or executes non-destructive copy of kept frames only.
// AI-CTX: When dry_run=true, never creates copy_kept_dir or writes any bytes.
pub fn execute_or_simulate_kept_copies(
    report: &mut Layer1BurstReport,
    config: &Layer1BurstConfig,
) -> Result<(), BurstCullError> {
    config.validate()?;
    let Some(copy_dir) = config.copy_kept_dir.as_deref() else {
        report.copy_plan.clear();
        return Ok(());
    };

    let mut kept_paths: Vec<PathBuf> = report
        .groups
        .iter()
        .map(|g| g.best_pick_path.clone())
        .collect();
    kept_paths.sort();

    if !config.dry_run {
        fs::create_dir_all(copy_dir).map_err(|source| BurstCullError::Io {
            path: copy_dir.to_path_buf(),
            source,
        })?;
    }

    let mut used_names = std::collections::HashSet::new();
    let mut plan = Vec::with_capacity(kept_paths.len());

    for source_path in kept_paths {
        let file_name = source_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("frame");
        let dest_name = allocate_unique_filename(file_name, &mut used_names);
        let destination_path = copy_dir.join(dest_name);

        if destination_path.exists() {
            plan.push(CopyPlanEntry {
                source_path,
                destination_path,
                status: CopyPlanStatus::SkippedExisting,
                bytes_written: 0,
                error: None,
            });
            continue;
        }

        if config.dry_run {
            plan.push(CopyPlanEntry {
                source_path,
                destination_path,
                status: CopyPlanStatus::Planned,
                bytes_written: 0,
                error: None,
            });
            continue;
        }

        match copy_file_non_destructive(&source_path, &destination_path) {
            Ok(bytes_written) => plan.push(CopyPlanEntry {
                source_path,
                destination_path,
                status: CopyPlanStatus::Copied,
                bytes_written,
                error: None,
            }),
            Err(err) => plan.push(CopyPlanEntry {
                source_path,
                destination_path,
                status: CopyPlanStatus::Error,
                bytes_written: 0,
                error: Some(err.to_string()),
            }),
        }
    }

    report.copy_plan = plan;
    Ok(())
}

fn allocate_unique_filename(
    original: &str,
    used: &mut std::collections::HashSet<String>,
) -> String {
    if used.insert(original.to_string()) {
        return original.to_string();
    }
    let path = Path::new(original);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(original);
    let ext = path.extension().and_then(|s| s.to_str());
    let mut counter = 2_usize;
    loop {
        let candidate = match ext {
            Some(e) => format!("{stem}_{counter}.{e}"),
            None => format!("{stem}_{counter}"),
        };
        if used.insert(candidate.clone()) {
            return candidate;
        }
        counter += 1;
    }
}

// PT-BR: Copia um arquivo de forma atômica e sem sobrescrever o destino nem alterar a origem.
// EN-GB: Copies a file atomically without overwriting destination or modifying source.
// AI-CTX: Uses temp file + hard_link + remove_file so existing destination files are never clobbered.
fn copy_file_non_destructive(src: &Path, dst: &Path) -> Result<u64, std::io::Error> {
    let bytes = fs::read(src)?;
    let parent = dst.parent().unwrap_or_else(|| Path::new("."));
    let seq = LAYER1_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".zorya-layer1-{}-{seq}.tmp", std::process::id()));

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)?;
    if let Err(err) = file.write_all(&bytes).and_then(|()| file.sync_all()) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    drop(file);

    let link_res = fs::hard_link(&tmp_path, dst);
    let _ = fs::remove_file(&tmp_path);
    link_res?;
    Ok(bytes.len() as u64)
}

// PT-BR: Executa a Camada 1 sobre PhotoCandidates em disco (somente leitura na origem).
// EN-GB: Runs Layer 1 over filesystem-backed PhotoCandidates (strictly read-only on sources).
// AI-CTX: Supports JPEG directly and RAW embedded JPEG previews; skips non-photo files.
pub fn run_layer1_burst_cull(
    candidates: &[PhotoCandidate],
    config: &Layer1BurstConfig,
) -> Result<Layer1BurstReport, BurstCullError> {
    config.validate()?;

    let mut inputs = Vec::new();
    for candidate in candidates {
        let Some(ext) = candidate.extension.as_deref() else {
            continue;
        };
        let norm_ext = normalize_extension(ext);
        let is_jpeg = norm_ext == "jpg" || norm_ext == "jpeg";
        let is_raw = is_raw_extension(&norm_ext);
        if !is_jpeg && !is_raw {
            continue;
        }

        let xmp_rating = candidate.effective_xmp_summary().and_then(|s| s.rating);
        let (jpeg_bytes, exif_ts) = if is_jpeg {
            match fs::read(&candidate.path) {
                Ok(bytes) => {
                    let ts = extract_exif_datetime_original_from_jpeg(&bytes)
                        .or_else(|| candidate.exif_datetime_original.clone());
                    (Some(bytes), ts)
                }
                Err(_) => (None, candidate.exif_datetime_original.clone()),
            }
        } else {
            match extract_raw_metadata_from_file(&candidate.path) {
                Ok(raw) => (
                    raw.jpeg_preview.map(|p| p.bytes),
                    raw.exif_datetime_original
                        .or_else(|| candidate.exif_datetime_original.clone()),
                ),
                Err(_) => (None, candidate.exif_datetime_original.clone()),
            }
        };

        let features = jpeg_bytes.as_deref().and_then(|bytes| {
            let (luma, w, h) = decode_jpeg_to_luma(bytes)?;
            FrameVisualFeatures::from_luma(&luma, w, h)
        });
        let focus_score = features
            .as_ref()
            .and_then(|f| f.focus_score)
            .or(candidate.focus_score);
        let timestamp_ms = exif_ts.as_deref().and_then(parse_timestamp_to_unix_ms);

        inputs.push(Layer1FrameInput {
            path: candidate.path.clone(),
            byte_size: candidate.byte_size,
            timestamp_raw: exif_ts,
            timestamp_ms,
            xmp_rating,
            focus_score,
            features,
        });
    }

    let mut report = analyze_layer1_frames(&inputs, config)?;
    execute_or_simulate_kept_copies(&mut report, config)?;
    Ok(report)
}

// PT-BR: Renderiza um relatório textual conciso e explicável da Camada 1.
// EN-GB: Renders a concise, explainable plain-text summary of the Layer 1 report.
// AI-CTX: Lists thresholds, deferred ML gate status, per-group kept/rejected decisions and copy plan.
#[must_use]
pub fn render_layer1_report_text(report: &Layer1BurstReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Layer 1 Burst & Near-Duplicate Report (no-ML) | dry_run={}",
        report.config.dry_run
    );
    let _ = writeln!(
        out,
        "Thresholds: burst_max_gap_ms={} | max_dhash={} | max_phash={} | min_hist={:.2} | min_edge={:.2}",
        report.config.burst_max_gap_ms,
        report.config.max_dhash_distance,
        report.config.max_phash_distance,
        report.config.min_histogram_similarity,
        report.config.min_edge_similarity
    );
    let _ = writeln!(
        out,
        "ML Gate: enabled={} | status={} | models={}",
        report.ml_gate.enabled,
        report.ml_gate.status,
        report.ml_gate.models.join(",")
    );
    let _ = writeln!(
        out,
        "Summary: frames={} | timestamp_clusters={} | groups={} | kept={} | rejected={}",
        report.total_frames,
        report.timestamp_cluster_count,
        report.group_count,
        report.kept_count,
        report.rejected_count
    );
    if !report.rejection_reason_counts.is_empty() {
        let reasons: Vec<String> = report
            .rejection_reason_counts
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        let _ = writeln!(out, "Rejection reasons: {}", reasons.join(", "));
    }
    for group in &report.groups {
        let _ = writeln!(
            out,
            "  Group #{} ({} frames, {} rejected) -> best_pick={}",
            group.group_id,
            group.frame_count,
            group.rejected_count,
            group.best_pick_path.display()
        );
        for frame in &group.frames {
            let status = match frame.status {
                BurstFrameDecisionStatus::Kept => "KEEP",
                BurstFrameDecisionStatus::Rejected => "REJECT",
            };
            let _ = writeln!(
                out,
                "    [{status}] {} — {}",
                frame.path.display(),
                frame.explanation
            );
        }
    }
    if !report.copy_plan.is_empty() {
        let _ = writeln!(out, "Copy plan ({} entries):", report.copy_plan.len());
        for entry in &report.copy_plan {
            let _ = writeln!(
                out,
                "  [{:?}] {} -> {}",
                entry.status,
                entry.source_path.display(),
                entry.destination_path.display()
            );
        }
    }
    out
}

// PT-BR: Grava o relatório JSON da Camada 1 de forma atômica sem sobrescrever arquivos existentes.
// EN-GB: Writes the Layer 1 JSON report atomically without overwriting existing files.
// AI-CTX: Mirrors write_lab_manifest safety guards (missing parent dir, TargetAlreadyExists).
pub fn write_layer1_report_json(
    report: &Layer1BurstReport,
    output_path: &Path,
) -> Result<(), BurstCullError> {
    if output_path.as_os_str().is_empty() || output_path.file_name().is_none() {
        return Err(BurstCullError::InvalidOutputPath(output_path.to_path_buf()));
    }
    let parent = output_path.parent().unwrap_or_else(|| Path::new("."));
    if !parent.as_os_str().is_empty() && !parent.is_dir() {
        return Err(BurstCullError::MissingParentDirectory(parent.to_path_buf()));
    }
    if output_path.exists() {
        return Err(BurstCullError::TargetAlreadyExists(
            output_path.to_path_buf(),
        ));
    }

    let json = serde_json::to_string_pretty(report)
        .map_err(|source| BurstCullError::Serialize { source })?;
    let seq = LAYER1_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(
        ".zorya-layer1-report-{}-{seq}.tmp",
        std::process::id()
    ));

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|source| BurstCullError::Io {
            path: tmp_path.clone(),
            source,
        })?;
    if let Err(source) = file
        .write_all(json.as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.sync_all())
    {
        let _ = fs::remove_file(&tmp_path);
        return Err(BurstCullError::Io {
            path: tmp_path,
            source,
        });
    }
    drop(file);

    let link_res = fs::hard_link(&tmp_path, output_path);
    let _ = fs::remove_file(&tmp_path);
    link_res.map_err(|source| {
        if source.kind() == std::io::ErrorKind::AlreadyExists {
            BurstCullError::TargetAlreadyExists(output_path.to_path_buf())
        } else {
            BurstCullError::Io {
                path: output_path.to_path_buf(),
                source,
            }
        }
    })
}
