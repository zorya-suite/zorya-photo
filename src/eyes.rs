use crate::focus::FocusScore;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs::File;
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

/// Default Eye Aspect Ratio (EAR) threshold separating `Open` (`>= threshold`)
/// from `Closed` (`< threshold`), following standard 6-point EAR geometry.
pub const DEFAULT_EYE_AR_OPEN_THRESHOLD: f64 = 0.20;

/// Pinned YuNet 2023mar model metadata from `opencv/opencv_zoo` (MIT License).
pub const YUNET_2023MAR_FILENAME: &str = "face_detection_yunet_2023mar.onnx";
pub const YUNET_2023MAR_COMMIT: &str = "48b10fa505aeb51fbd127fc60a5c660040e823b7";
pub const YUNET_2023MAR_URL: &str = "https://github.com/opencv/opencv_zoo/raw/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/face_detection_yunet/face_detection_yunet_2023mar.onnx";
pub const YUNET_2023MAR_BYTES: usize = 232_589;
pub const YUNET_2023MAR_SHA256: &str =
    "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4";
pub const YUNET_2023MAR_LICENSE: &str = "MIT";

/// Default square input resolution (`320x320`) used by `opencv/opencv_zoo` `yunet.py`.
pub const YUNET_DEFAULT_INPUT_SIZE: usize = 320;

/// Observed state of an eye for culling/annotation purposes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EyeState {
    Open,
    Closed,
    Unknown,
}

impl EyeState {
    /// Classifies an Eye Aspect Ratio (EAR) against `open_threshold`.
    ///
    /// Returns `EyeState::Unknown` if `ear` or `open_threshold` is non-finite,
    /// `ear < 0.0`, or `open_threshold <= 0.0`.
    #[must_use]
    pub fn from_ear(ear: f64, open_threshold: f64) -> Self {
        if !ear.is_finite() || !open_threshold.is_finite() || ear < 0.0 || open_threshold <= 0.0 {
            return Self::Unknown;
        }
        if ear >= open_threshold {
            Self::Open
        } else {
            Self::Closed
        }
    }
}

/// Normalized `[0.0, 1.0]` 2D eye landmark coordinate.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct EyeLandmarkPoint {
    pub x: f64,
    pub y: f64,
}

impl EyeLandmarkPoint {
    /// Returns `true` when both coordinates are finite and within `[0.0, 1.0]`.
    #[must_use]
    pub fn is_valid_normalized(&self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && (0.0..=1.0).contains(&self.x)
            && (0.0..=1.0).contains(&self.y)
    }
}

/// Computes the 6-point Eye Aspect Ratio (EAR):
/// `(|p1 - p5| + |p2 - p4|) / (2 * |p0 - p3|)`.
///
/// All 6 landmarks must be finite and within normalized `[0.0, 1.0]` bounds, and the
/// horizontal eye corner distance `|p0 - p3|` must be strictly positive (`> f64::EPSILON`).
/// Returns `None` on invalid landmarks or degenerate geometry.
#[must_use]
pub fn compute_eye_aspect_ratio(landmarks: &[EyeLandmarkPoint; 6]) -> Option<f64> {
    if !landmarks.iter().all(EyeLandmarkPoint::is_valid_normalized) {
        return None;
    }

    let horiz = euclidean_distance(landmarks[0], landmarks[3]);
    if !horiz.is_finite() || horiz <= f64::EPSILON {
        return None;
    }

    let vert_a = euclidean_distance(landmarks[1], landmarks[5]);
    let vert_b = euclidean_distance(landmarks[2], landmarks[4]);
    let ear = (vert_a + vert_b) / (2.0 * horiz);

    if ear.is_finite() {
        Some(ear)
    } else {
        None
    }
}

fn euclidean_distance(a: EyeLandmarkPoint, b: EyeLandmarkPoint) -> f64 {
    let dx = a.x - b.x;
    let dy = a.y - b.y;
    dx.hypot(dy)
}

/// A single eye observation with optional side label, state, and local focus score.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EyeObservation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    pub state: EyeState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus_score: Option<FocusScore>,
}

/// Structured output returned by an [`EyeAnalyzer`] implementation or fallback path.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct EyeAnalysisReport {
    pub eyes: Vec<EyeObservation>,
}

/// Manual/XMP eye-state annotation used as `Option C` fallback when ML analysis
/// returns `None` or is unavailable.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ManualEyeAnnotation {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub right: Option<String>,
}

impl ManualEyeAnnotation {
    /// Converts validated manual eye-state tags into an [`EyeAnalysisReport`].
    #[must_use]
    pub fn to_report(&self) -> EyeAnalysisReport {
        let mut eyes = Vec::new();
        if let Some(left) = self.left.as_deref() {
            eyes.push(EyeObservation {
                side: Some(String::from("left")),
                state: validate_eye_state_tag(left),
                focus_score: None,
            });
        }
        if let Some(right) = self.right.as_deref() {
            eyes.push(EyeObservation {
                side: Some(String::from("right")),
                state: validate_eye_state_tag(right),
                focus_score: None,
            });
        }
        EyeAnalysisReport { eyes }
    }
}

/// Errors produced when verifying, loading, or running an ML [`EyeAnalyzer`] provider.
#[derive(Debug)]
pub enum EyeError {
    ModelNotFound(PathBuf),
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    InvalidHashSpec(String),
    ModelHashMismatch {
        expected: String,
        actual: String,
    },
    ModelLoad(String),
    UnsupportedModelLayout(String),
}

impl fmt::Display for EyeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ModelNotFound(path) => {
                write!(f, "ONNX model file not found: {}", path.display())
            }
            Self::Io { path, source } => {
                write!(
                    f,
                    "I/O error reading ONNX model {}: {source}",
                    path.display()
                )
            }
            Self::InvalidHashSpec(spec) => {
                write!(f, "invalid expected SHA-256 hex digest: {spec}")
            }
            Self::ModelHashMismatch { expected, actual } => {
                write!(
                    f,
                    "ONNX model SHA-256 mismatch: expected {expected}, got {actual}"
                )
            }
            Self::ModelLoad(msg) => write!(f, "failed to load ONNX model: {msg}"),
            Self::UnsupportedModelLayout(msg) => {
                write!(f, "unsupported ONNX model layout: {msg}")
            }
        }
    }
}

impl std::error::Error for EyeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::ModelNotFound(_)
            | Self::InvalidHashSpec(_)
            | Self::ModelHashMismatch { .. }
            | Self::ModelLoad(_)
            | Self::UnsupportedModelLayout(_) => None,
        }
    }
}

/// Computes lowercase hex SHA-256 digest of `data` using pure Rust (FIPS 180-4).
#[must_use]
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a_2f98,
        0x7137_4491,
        0xb5c0_fbcf,
        0xe9b5_dba5,
        0x3956_c25b,
        0x59f1_11f1,
        0x923f_82a4,
        0xab1c_5ed5,
        0xd807_aa98,
        0x1283_5b01,
        0x2431_85be,
        0x550c_7dc3,
        0x72be_5d74,
        0x80de_b1fe,
        0x9bdc_06a7,
        0xc19b_f174,
        0xe49b_69c1,
        0xefbe_4786,
        0x0fc1_9dc6,
        0x240c_a1cc,
        0x2de9_2c6f,
        0x4a74_84aa,
        0x5cb0_a9dc,
        0x76f9_88da,
        0x983e_5152,
        0xa831_c66d,
        0xb003_27c8,
        0xbf59_7fc7,
        0xc6e0_0bf3,
        0xd5a7_9147,
        0x06ca_6351,
        0x1429_2967,
        0x27b7_0a85,
        0x2e1b_2138,
        0x4d2c_6dfc,
        0x5338_0d13,
        0x650a_7354,
        0x766a_0abb,
        0x81c2_c92e,
        0x9272_2c85,
        0xa2bf_e8a1,
        0xa81a_664b,
        0xc24b_8b70,
        0xc76c_51a3,
        0xd192_e819,
        0xd699_0624,
        0xf40e_3585,
        0x106a_a070,
        0x19a4_c116,
        0x1e37_6c08,
        0x2748_774c,
        0x34b0_bcb5,
        0x391c_0cb3,
        0x4ed8_aa4a,
        0x5b9c_ca4f,
        0x682e_6ff3,
        0x748f_82ee,
        0x78a5_636f,
        0x84c8_7814,
        0x8cc7_0208,
        0x90be_fffa,
        0xa450_6ceb,
        0xbef9_a3f7,
        0xc671_78f2,
    ];

    let mut state: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0x00);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let (chunks, _) = padded.as_chunks::<64>();
    for chunk in chunks {
        let mut w = [0_u32; 64];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let base = i * 4;
            *word = u32::from_be_bytes([
                chunk[base],
                chunk[base + 1],
                chunk[base + 2],
                chunk[base + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    let mut hex = String::with_capacity(64);
    for word in state {
        hex.push_str(&format!("{word:08x}"));
    }
    hex
}

/// Verifies `data` against a 64-character SHA-256 hex digest.
pub fn verify_sha256_hex(data: &[u8], expected_hex: &str) -> Result<bool, EyeError> {
    let trimmed = expected_hex.trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(EyeError::InvalidHashSpec(trimmed.to_string()));
    }
    Ok(sha256_hex(data).eq_ignore_ascii_case(trimmed))
}

/// Reads `path` strictly read-only and verifies its bytes against `expected_hex`.
pub fn verify_file_sha256_hex(path: &Path, expected_hex: &str) -> Result<bool, EyeError> {
    let mut file = File::open(path).map_err(|source| {
        if source.kind() == ErrorKind::NotFound {
            EyeError::ModelNotFound(path.to_path_buf())
        } else {
            EyeError::Io {
                path: path.to_path_buf(),
                source,
            }
        }
    })?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|source| EyeError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    verify_sha256_hex(&bytes, expected_hex)
}

/// Resizes an 8-bit grayscale buffer to `target_size x target_size` (must be `320` or `640`)
/// and replicates into a `[1, 3, target_size, target_size]` NCHW `f32` tensor in `[0.0, 255.0]`
/// per OpenCV Zoo YuNet preprocessing (`scalefactor = 1.0`, `mean = (0, 0, 0)`).
#[must_use]
pub fn preprocess_luma_to_yunet_nchw(
    luma: &[u8],
    width: usize,
    height: usize,
    target_size: usize,
) -> Option<Vec<f32>> {
    if !matches!(target_size, 320 | 640) || width == 0 || height == 0 {
        return None;
    }
    let expected_len = width.checked_mul(height)?;
    if luma.len() != expected_len {
        return None;
    }

    let plane_len = target_size.checked_mul(target_size)?;
    let total_len = plane_len.checked_mul(3)?;
    let mut plane = Vec::with_capacity(plane_len);

    for ty in 0..target_size {
        let sy = (ty * height) / target_size;
        for tx in 0..target_size {
            let sx = (tx * width) / target_size;
            let px = *luma.get(sy * width + sx)?;
            plane.push(f32::from(px));
        }
    }

    let mut nchw = Vec::with_capacity(total_len);
    nchw.extend_from_slice(&plane);
    nchw.extend_from_slice(&plane);
    nchw.extend_from_slice(&plane);
    Some(nchw)
}

/// Returns the expected 12 output tensor shapes for `face_detection_yunet_2023mar.onnx`
/// at `input_size` (`320` or `640`): `cls_{8,16,32}`, `obj_{8,16,32}`, `bbox_{8,16,32}`,
/// and `kps_{8,16,32}` across strides 8, 16, 32.
#[must_use]
pub fn expected_yunet_output_shapes(input_size: usize) -> Option<Vec<Vec<usize>>> {
    if !matches!(input_size, 320 | 640) {
        return None;
    }
    let strides = [8_usize, 16, 32];
    let mut shapes = Vec::with_capacity(12);
    for cols in [1_usize, 1, 4, 10] {
        for stride in strides {
            let grid = input_size / stride;
            let cells = grid.checked_mul(grid)?;
            shapes.push(vec![1, cells, cols]);
        }
    }
    Some(shapes)
}

/// Validates observed ONNX output tensor shapes against the pinned YuNet layout.
pub fn validate_yunet_output_shapes(
    output_shapes: &[Vec<usize>],
    input_size: usize,
) -> Result<(), EyeError> {
    let Some(expected) = expected_yunet_output_shapes(input_size) else {
        return Err(EyeError::UnsupportedModelLayout(format!(
            "unsupported YuNet input_size {input_size} (expected 320 or 640)"
        )));
    };
    if output_shapes != expected.as_slice() {
        return Err(EyeError::UnsupportedModelLayout(format!(
            "expected YuNet 12-tensor layout {expected:?}, got {output_shapes:?}"
        )));
    }
    Ok(())
}

/// Trait boundary for future ML-backed (`Option B`) or manual/annotation-backed eye analyzers.
///
/// Implementations operate strictly on decoded 8-bit grayscale (`luma`) buffers and
/// must return `None` when analysis cannot be performed.
pub trait EyeAnalyzer {
    fn analyze_luma(&self, luma: &[u8], width: usize, height: usize) -> Option<EyeAnalysisReport>;
}

/// Runs `primary` (`Option B` ML analyzer) and falls back to `manual` (`Option C`
/// manual/XMP annotation) whenever `primary` returns `None` or an empty report.
#[must_use]
pub fn analyze_with_fallback(
    primary: &dyn EyeAnalyzer,
    luma: &[u8],
    width: usize,
    height: usize,
    manual: Option<&ManualEyeAnnotation>,
) -> EyeAnalysisReport {
    if let Some(report) = primary.analyze_luma(luma, width, height) {
        if !report.eyes.is_empty() {
            return report;
        }
    }

    manual
        .map(ManualEyeAnnotation::to_report)
        .unwrap_or_default()
}

/// Validates a manual/XMP eye-state annotation string into [`EyeState`].
#[must_use]
pub fn validate_eye_state_tag(raw: &str) -> EyeState {
    match raw.trim().to_ascii_lowercase().as_str() {
        "open" => EyeState::Open,
        "closed" => EyeState::Closed,
        _ => EyeState::Unknown,
    }
}

/// Optional `tract-onnx` ML provider skeleton (`ml-eyes` feature).
///
/// Loads a caller-supplied ONNX model file, optionally verifies its SHA-256 digest against
/// [`YUNET_2023MAR_SHA256`], and validates 4D NCHW input rank.
#[cfg(feature = "ml-eyes")]
#[derive(Debug)]
pub struct TractEyeAnalyzer {
    model_path: PathBuf,
    input_rank: usize,
}

#[cfg(feature = "ml-eyes")]
impl TractEyeAnalyzer {
    /// Loads a caller-supplied ONNX model from `path` using `tract-onnx` without hash pinning.
    pub fn from_onnx_path(path: impl AsRef<Path>) -> Result<Self, EyeError> {
        let model_path = path.as_ref().to_path_buf();
        let bytes = read_model_bytes(&model_path)?;
        Self::from_onnx_bytes(model_path, &bytes)
    }

    /// Loads a caller-supplied ONNX model from `path` after verifying its SHA-256 hex digest.
    pub fn from_onnx_path_verified(
        path: impl AsRef<Path>,
        expected_sha256_hex: &str,
    ) -> Result<Self, EyeError> {
        let model_path = path.as_ref().to_path_buf();
        let bytes = read_model_bytes(&model_path)?;
        if !verify_sha256_hex(&bytes, expected_sha256_hex)? {
            return Err(EyeError::ModelHashMismatch {
                expected: expected_sha256_hex.trim().to_ascii_lowercase(),
                actual: sha256_hex(&bytes),
            });
        }
        Self::from_onnx_bytes(model_path, &bytes)
    }

    /// Loads and SHA-256-verifies the pinned `face_detection_yunet_2023mar.onnx` model.
    pub fn from_yunet_2023mar_path(path: impl AsRef<Path>) -> Result<Self, EyeError> {
        Self::from_onnx_path_verified(path, YUNET_2023MAR_SHA256)
    }

    fn from_onnx_bytes(model_path: PathBuf, bytes: &[u8]) -> Result<Self, EyeError> {
        use std::io::Cursor;
        use tract_onnx::prelude::*;

        let mut cursor = Cursor::new(bytes);
        let model = tract_onnx::onnx()
            .model_for_read(&mut cursor)
            .map_err(|err| EyeError::ModelLoad(err.to_string()))?;

        let input_fact = model
            .input_fact(0)
            .map_err(|err| EyeError::UnsupportedModelLayout(err.to_string()))?;
        let input_rank = match input_fact.shape.rank() {
            tract_onnx::tract_hir::infer::GenericFactoid::Only(rank) => usize::try_from(rank)
                .map_err(|err| EyeError::UnsupportedModelLayout(err.to_string()))?,
            other => {
                return Err(EyeError::UnsupportedModelLayout(format!(
                    "input tensor rank is not statically known: {other:?}"
                )))
            }
        };
        if input_rank != 4 {
            return Err(EyeError::UnsupportedModelLayout(format!(
                "expected 4D NCHW image input tensor, found rank {input_rank}"
            )));
        }

        Ok(Self {
            model_path,
            input_rank,
        })
    }

    /// Returns the caller-supplied ONNX model path.
    #[must_use]
    pub fn model_path(&self) -> &Path {
        &self.model_path
    }

    /// Returns the validated input tensor rank.
    #[must_use]
    pub fn input_rank(&self) -> usize {
        self.input_rank
    }

    /// Checked inference entrypoint; explicitly returns [`EyeError::UnsupportedModelLayout`]
    /// until live YuNet tensor execution and eye-crop EAR wiring are completed.
    pub fn analyze_luma_checked(
        &self,
        _luma: &[u8],
        _width: usize,
        _height: usize,
    ) -> Result<EyeAnalysisReport, EyeError> {
        Err(EyeError::UnsupportedModelLayout(String::from(
            "YuNet tensor execution and eye-crop landmark decoding are not wired yet",
        )))
    }
}

#[cfg(feature = "ml-eyes")]
fn read_model_bytes(model_path: &Path) -> Result<Vec<u8>, EyeError> {
    let metadata = std::fs::metadata(model_path).map_err(|source| {
        if source.kind() == ErrorKind::NotFound {
            EyeError::ModelNotFound(model_path.to_path_buf())
        } else {
            EyeError::Io {
                path: model_path.to_path_buf(),
                source,
            }
        }
    })?;
    if !metadata.is_file() {
        return Err(EyeError::ModelLoad(format!(
            "path is not a regular file: {}",
            model_path.display()
        )));
    }
    std::fs::read(model_path).map_err(|source| EyeError::Io {
        path: model_path.to_path_buf(),
        source,
    })
}

#[cfg(feature = "ml-eyes")]
impl EyeAnalyzer for TractEyeAnalyzer {
    fn analyze_luma(&self, luma: &[u8], width: usize, height: usize) -> Option<EyeAnalysisReport> {
        self.analyze_luma_checked(luma, width, height).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeAnalyzer {
        result: Option<EyeAnalysisReport>,
    }

    impl EyeAnalyzer for FakeAnalyzer {
        fn analyze_luma(
            &self,
            _luma: &[u8],
            _width: usize,
            _height: usize,
        ) -> Option<EyeAnalysisReport> {
            self.result.clone()
        }
    }

    #[test]
    fn validates_manual_eye_state_tags_case_insensitively() {
        assert_eq!(validate_eye_state_tag("open"), EyeState::Open);
        assert_eq!(validate_eye_state_tag("  OPEN "), EyeState::Open);
        assert_eq!(validate_eye_state_tag("Closed"), EyeState::Closed);
        assert_eq!(validate_eye_state_tag("blink?"), EyeState::Unknown);
        assert_eq!(validate_eye_state_tag(""), EyeState::Unknown);
    }

    #[test]
    fn computes_ear_for_synthetic_open_and_closed_landmarks() {
        let open_eye = [
            EyeLandmarkPoint { x: 0.20, y: 0.50 },
            EyeLandmarkPoint { x: 0.25, y: 0.46 },
            EyeLandmarkPoint { x: 0.35, y: 0.46 },
            EyeLandmarkPoint { x: 0.40, y: 0.50 },
            EyeLandmarkPoint { x: 0.35, y: 0.54 },
            EyeLandmarkPoint { x: 0.25, y: 0.54 },
        ];
        let open_ear = compute_eye_aspect_ratio(&open_eye).expect("valid open landmarks");
        assert!((open_ear - 0.40).abs() < 1e-9);
        assert_eq!(
            EyeState::from_ear(open_ear, DEFAULT_EYE_AR_OPEN_THRESHOLD),
            EyeState::Open
        );

        let closed_eye = [
            EyeLandmarkPoint { x: 0.20, y: 0.50 },
            EyeLandmarkPoint { x: 0.25, y: 0.49 },
            EyeLandmarkPoint { x: 0.35, y: 0.49 },
            EyeLandmarkPoint { x: 0.40, y: 0.50 },
            EyeLandmarkPoint { x: 0.35, y: 0.51 },
            EyeLandmarkPoint { x: 0.25, y: 0.51 },
        ];
        let closed_ear = compute_eye_aspect_ratio(&closed_eye).expect("valid closed landmarks");
        assert!((closed_ear - 0.10).abs() < 1e-9);
        assert_eq!(
            EyeState::from_ear(closed_ear, DEFAULT_EYE_AR_OPEN_THRESHOLD),
            EyeState::Closed
        );
    }

    #[test]
    fn ear_threshold_boundary_and_invalid_landmarks_behave_deterministically() {
        assert_eq!(EyeState::from_ear(0.20, 0.20), EyeState::Open);
        assert_eq!(EyeState::from_ear(0.1999, 0.20), EyeState::Closed);
        assert_eq!(EyeState::from_ear(-0.1, 0.20), EyeState::Unknown);
        assert_eq!(EyeState::from_ear(f64::NAN, 0.20), EyeState::Unknown);
        assert_eq!(EyeState::from_ear(0.25, 0.0), EyeState::Unknown);

        let out_of_range = [
            EyeLandmarkPoint { x: 1.20, y: 0.50 },
            EyeLandmarkPoint { x: 0.25, y: 0.46 },
            EyeLandmarkPoint { x: 0.35, y: 0.46 },
            EyeLandmarkPoint { x: 0.40, y: 0.50 },
            EyeLandmarkPoint { x: 0.35, y: 0.54 },
            EyeLandmarkPoint { x: 0.25, y: 0.54 },
        ];
        assert_eq!(compute_eye_aspect_ratio(&out_of_range), None);

        let zero_width = [EyeLandmarkPoint { x: 0.5, y: 0.5 }; 6];
        assert_eq!(compute_eye_aspect_ratio(&zero_width), None);
    }

    #[test]
    fn analyze_with_fallback_uses_manual_when_primary_returns_none() {
        let manual = ManualEyeAnnotation {
            left: Some(String::from("open")),
            right: Some(String::from("closed")),
        };

        let none_primary = FakeAnalyzer { result: None };
        let fallback_report = analyze_with_fallback(&none_primary, &[0_u8; 9], 3, 3, Some(&manual));
        assert_eq!(fallback_report.eyes.len(), 2);
        assert_eq!(fallback_report.eyes[0].side.as_deref(), Some("left"));
        assert_eq!(fallback_report.eyes[0].state, EyeState::Open);
        assert_eq!(fallback_report.eyes[1].side.as_deref(), Some("right"));
        assert_eq!(fallback_report.eyes[1].state, EyeState::Closed);

        let ml_report = EyeAnalysisReport {
            eyes: vec![EyeObservation {
                side: Some(String::from("left")),
                state: EyeState::Closed,
                focus_score: None,
            }],
        };
        let ok_primary = FakeAnalyzer {
            result: Some(ml_report.clone()),
        };
        assert_eq!(
            analyze_with_fallback(&ok_primary, &[0_u8; 9], 3, 3, Some(&manual)),
            ml_report
        );

        assert!(analyze_with_fallback(&none_primary, &[0_u8; 9], 3, 3, None)
            .eyes
            .is_empty());
    }

    #[test]
    fn sha256_matches_known_fips_vectors_and_detects_mismatches() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert!(verify_sha256_hex(
            b"abc",
            "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
        )
        .expect("valid hex"));
        assert!(!verify_sha256_hex(b"abd", YUNET_2023MAR_SHA256).expect("valid hex"));
        assert!(matches!(
            verify_sha256_hex(b"abc", "not-hex"),
            Err(EyeError::InvalidHashSpec(_))
        ));

        let missing = PathBuf::from("/nonexistent_zorya_photo_sha256_model.onnx");
        assert!(matches!(
            verify_file_sha256_hex(&missing, YUNET_2023MAR_SHA256),
            Err(EyeError::ModelNotFound(p)) if p == missing
        ));
    }

    #[test]
    fn yunet_preprocessing_and_output_shape_validation_work_deterministically() {
        let luma = vec![42_u8; 16 * 12];
        let nchw = preprocess_luma_to_yunet_nchw(&luma, 16, 12, YUNET_DEFAULT_INPUT_SIZE)
            .expect("valid luma resize to 320x320 NCHW");
        assert_eq!(nchw.len(), 3 * 320 * 320);
        assert!((nchw[0] - 42.0).abs() < f32::EPSILON);

        assert_eq!(preprocess_luma_to_yunet_nchw(&luma, 16, 12, 128), None);
        assert_eq!(preprocess_luma_to_yunet_nchw(&[0_u8; 5], 16, 12, 320), None);

        let valid_320 = expected_yunet_output_shapes(320).expect("320 shapes");
        assert_eq!(valid_320.len(), 12);
        assert!(validate_yunet_output_shapes(&valid_320, 320).is_ok());
        assert!(matches!(
            validate_yunet_output_shapes(&valid_320, 640),
            Err(EyeError::UnsupportedModelLayout(_))
        ));
        assert!(matches!(
            validate_yunet_output_shapes(&[vec![1, 10]], 320),
            Err(EyeError::UnsupportedModelLayout(_))
        ));
    }

    #[cfg(feature = "ml-eyes")]
    #[test]
    fn tract_eye_analyzer_handles_missing_and_hash_mismatch_errors() {
        let missing = PathBuf::from("/nonexistent_zorya_photo_model_path.onnx");
        let err = TractEyeAnalyzer::from_onnx_path(&missing)
            .expect_err("missing model path must fail cleanly");
        assert!(matches!(err, EyeError::ModelNotFound(p) if p == missing));

        let temp_model = std::env::temp_dir().join(format!(
            "zorya_photo_fake_yunet_{}.onnx",
            std::process::id()
        ));
        std::fs::write(&temp_model, b"not-real-yunet-weights").expect("write temp model");
        let mismatch = TractEyeAnalyzer::from_yunet_2023mar_path(&temp_model)
            .expect_err("wrong hash must fail with ModelHashMismatch");
        assert!(matches!(mismatch, EyeError::ModelHashMismatch { .. }));
        let _ = std::fs::remove_file(&temp_model);
    }
}
