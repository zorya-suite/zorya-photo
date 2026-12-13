use crate::focus::FocusScore;
use serde::Serialize;
use std::fmt;
use std::path::PathBuf;

/// Default Eye Aspect Ratio (EAR) threshold separating `Open` (`>= threshold`)
/// from `Closed` (`< threshold`), following standard 6-point EAR geometry.
pub const DEFAULT_EYE_AR_OPEN_THRESHOLD: f64 = 0.20;

/// Observed state of an eye for culling/annotation purposes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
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

/// Errors produced when loading or running an ML [`EyeAnalyzer`] provider.
#[derive(Debug)]
pub enum EyeError {
    ModelNotFound(PathBuf),
    Io {
        path: PathBuf,
        source: std::io::Error,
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
            Self::ModelNotFound(_) | Self::ModelLoad(_) | Self::UnsupportedModelLayout(_) => None,
        }
    }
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
/// Loads a caller-supplied ONNX model file and validates basic metadata/input rank.
/// Because no weights file or pinned YuNet/MediaPipe tensor I/O contract is bundled yet,
/// [`TractEyeAnalyzer::analyze_luma_checked`] returns [`EyeError::UnsupportedModelLayout`]
/// and [`EyeAnalyzer::analyze_luma`] returns `None` rather than faking detections.
#[cfg(feature = "ml-eyes")]
#[derive(Debug)]
pub struct TractEyeAnalyzer {
    model_path: PathBuf,
    input_rank: usize,
}

#[cfg(feature = "ml-eyes")]
impl TractEyeAnalyzer {
    /// Loads a caller-supplied ONNX model from `path` using `tract-onnx`.
    pub fn from_onnx_path(path: impl AsRef<std::path::Path>) -> Result<Self, EyeError> {
        use std::io::ErrorKind;
        use tract_onnx::prelude::*;

        let model_path = path.as_ref().to_path_buf();
        let metadata = std::fs::metadata(&model_path).map_err(|source| {
            if source.kind() == ErrorKind::NotFound {
                EyeError::ModelNotFound(model_path.clone())
            } else {
                EyeError::Io {
                    path: model_path.clone(),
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

        let model = tract_onnx::onnx()
            .model_for_path(&model_path)
            .map_err(|err| EyeError::ModelLoad(err.to_string()))?;

        let input_fact = model
            .input_fact(0)
            .map_err(|err| EyeError::UnsupportedModelLayout(err.to_string()))?;
        let input_rank = input_fact.rank();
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
    pub fn model_path(&self) -> &std::path::Path {
        &self.model_path
    }

    /// Returns the validated input tensor rank.
    #[must_use]
    pub fn input_rank(&self) -> usize {
        self.input_rank
    }

    /// Checked inference entrypoint; explicitly returns [`EyeError::UnsupportedModelLayout`]
    /// until a pinned, license-validated model's exact tensor I/O contract is wired.
    pub fn analyze_luma_checked(
        &self,
        _luma: &[u8],
        _width: usize,
        _height: usize,
    ) -> Result<EyeAnalysisReport, EyeError> {
        Err(EyeError::UnsupportedModelLayout(String::from(
            "no pinned ONNX face/eye landmark I/O contract is configured yet",
        )))
    }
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
        // Horizontal width = 0.20 (from x=0.20 to x=0.40).
        // Open eye vertical heights = 0.08 -> EAR = (0.08 + 0.08) / (2 * 0.20) = 0.40.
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

        // Closed eye vertical heights = 0.02 -> EAR = (0.02 + 0.02) / (2 * 0.20) = 0.10.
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

        // Out-of-range landmark (> 1.0).
        let out_of_range = [
            EyeLandmarkPoint { x: 1.20, y: 0.50 },
            EyeLandmarkPoint { x: 0.25, y: 0.46 },
            EyeLandmarkPoint { x: 0.35, y: 0.46 },
            EyeLandmarkPoint { x: 0.40, y: 0.50 },
            EyeLandmarkPoint { x: 0.35, y: 0.54 },
            EyeLandmarkPoint { x: 0.25, y: 0.54 },
        ];
        assert_eq!(compute_eye_aspect_ratio(&out_of_range), None);

        // Degenerate zero-width eye (p0 == p3).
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

        // When primary succeeds with non-empty eyes, it takes precedence over manual.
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

        // Neither primary nor manual -> empty report.
        assert!(analyze_with_fallback(&none_primary, &[0_u8; 9], 3, 3, None)
            .eyes
            .is_empty());
    }

    #[cfg(feature = "ml-eyes")]
    #[test]
    fn tract_eye_analyzer_returns_model_not_found_for_missing_path() {
        let missing = PathBuf::from("/nonexistent_zorya_photo_model_path.onnx");
        let err = TractEyeAnalyzer::from_onnx_path(&missing)
            .expect_err("missing model path must fail cleanly");
        assert!(matches!(err, EyeError::ModelNotFound(p) if p == missing));
    }
}
