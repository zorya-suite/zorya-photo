use crate::focus::FocusScore;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;

/// Default image extensions recognized in v0.1 (stored lowercase without leading dots).
pub const DEFAULT_ALLOWED_EXTENSIONS: &[&str] =
    &["jpg", "jpeg", "png", "cr3", "dng", "tif", "tiff"];

/// Normalizes an extension string by trimming leading dots and converting to ASCII lowercase.
#[must_use]
pub fn normalize_extension(ext: &str) -> String {
    ext.trim_start_matches('.').to_ascii_lowercase()
}

/// Lightweight summary metadata for an embedded JPEG preview detected in a RAW file.
///
/// Raw binary preview bytes are omitted from serialized reports and exposed via
/// the library functions in [`crate::raw_meta`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct EmbeddedJpegPreviewInfo {
    pub offset: usize,
    pub byte_len: usize,
}

/// Lightweight read-only summary of basic XMP culling and descriptive fields.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct XmpSummary {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rating: Option<i8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub subjects: Vec<String>,
}

impl XmpSummary {
    /// Returns `true` if no recognized XMP fields were extracted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rating.is_none()
            && self.label.is_none()
            && self.title.is_none()
            && self.subjects.is_empty()
    }
}

/// Normalized `[0.0, 1.0]` Metadata Working Group (`mwg-rs`) face region.
///
/// Per the MWG Regions specification, `(x, y)` is the center of the region and
/// `(w, h)` are its width and height, all normalized to `[0.0, 1.0]`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct FaceRegion {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Metadata-only representation of a candidate file discovered on disk,
/// optionally enriched with read-only RAW preview summary, embedded XMP,
/// and matching `<stem>.xmp` sidecar XMP.
///
/// Embedded XMP (`embedded_xmp`, `xmp_summary`) and sidecar XMP (`sidecar_xmp`,
/// `sidecar_xmp_summary`) are stored separately so neither silently overwrites the other.
#[allow(dead_code)]
fn is_false(value: &bool) -> bool {
    !*value
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PhotoCandidate {
    pub path: PathBuf,
    pub file_name: String,
    pub extension: Option<String>,
    pub byte_size: u64,
    #[serde(skip_serializing_if = "is_false")]
    pub favorite: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub unreadable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub embedded_preview: Option<EmbeddedJpegPreviewInfo>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preview_hash: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub focus_score: Option<FocusScore>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exif_datetime_original: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub face_regions: Option<Vec<FaceRegion>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub face_focus_scores: Option<Vec<FocusScore>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub embedded_xmp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xmp_summary: Option<XmpSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidecar_xmp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sidecar_xmp_summary: Option<XmpSummary>,
}

impl PhotoCandidate {
    /// Checks whether this candidate's extension matches any entry in `allowed_extensions`
    /// using case-insensitive comparison.
    #[must_use]
    pub fn has_allowed_extension(&self, allowed_extensions: &[String]) -> bool {
        let Some(ext) = self.extension.as_deref() else {
            return false;
        };
        let normalized_candidate = normalize_extension(ext);
        allowed_extensions
            .iter()
            .any(|allowed| normalize_extension(allowed) == normalized_candidate)
    }

    /// Returns the effective raw XMP packet string according to explicit precedence:
    /// sidecar `<stem>.xmp` overrides embedded XMP.
    #[must_use]
    pub fn effective_xmp(&self) -> Option<&str> {
        self.sidecar_xmp.as_deref().or(self.embedded_xmp.as_deref())
    }

    /// Returns the effective XMP summary according to explicit precedence:
    ///
    /// 1. `sidecar_xmp_summary` (from a matching `<stem>.xmp` sidecar file) takes precedence
    ///    because external sidecars represent non-destructive user/editor overrides.
    /// 2. `xmp_summary` (from XMP embedded inside the RAW file) is used as fallback when no
    ///    valid sidecar summary is present.
    #[must_use]
    pub fn effective_xmp_summary(&self) -> Option<&XmpSummary> {
        self.sidecar_xmp_summary
            .as_ref()
            .or(self.xmp_summary.as_ref())
    }
}

/// Deterministic criteria applied during photo selection.
///
/// When any optional XMP filter (`min_rating`, `required_label`, `required_subject`) is set,
/// it is evaluated against [`PhotoCandidate::effective_xmp_summary`] (sidecar `.xmp` takes
/// precedence over embedded XMP). Candidates lacking an effective summary fail only when
/// at least one XMP filter is enabled.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SelectionCriteria {
    pub allowed_extensions: Vec<String>,
    pub min_bytes: u64,
    pub max_bytes: Option<u64>,
    pub reject_empty: bool,
    pub recursive: bool,
    /// Minimum inclusive XMP rating required (e.g. `4` keeps ratings `>= 4`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_rating: Option<i8>,
    /// Required XMP label matched trimmed and ASCII case-insensitively.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required_label: Option<String>,
    /// Required XMP subject/keyword matched trimmed and ASCII case-insensitively.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required_subject: Option<String>,
    // PT-BR: Pontuação mínima inclusiva de foco (variância Laplaciana) exigida para manter o candidato.
    // EN-GB: Minimum inclusive focus score (Laplacian variance) required to keep a candidate.
    // AI-CTX: Opt-in quality gate evaluated in selector::matches_min_focus_score; None preserves v0.1 default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_focus_score: Option<f64>,
}

impl Default for SelectionCriteria {
    fn default() -> Self {
        Self {
            allowed_extensions: DEFAULT_ALLOWED_EXTENSIONS
                .iter()
                .map(|ext| (*ext).to_string())
                .collect(),
            min_bytes: 0,
            max_bytes: None,
            reject_empty: true,
            recursive: false,
            min_rating: None,
            required_label: None,
            required_subject: None,
            min_focus_score: None,
        }
    }
}

/// Explicit reason a candidate file failed selection criteria.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum RejectionReason {
    UnsupportedExtension,
    EmptyFile,
    BelowMinSize,
    AboveMaxSize,
    XmpFilterMismatch,
    // PT-BR: Candidato abaixo da pontuação mínima de foco ou sem pontuação de foco calculada.
    // EN-GB: Candidate below minimum focus score threshold or missing a computed focus score.
    // AI-CTX: Emitted only when SelectionCriteria::min_focus_score is Some(_); overridable by favorites.
    BelowMinFocusScore,
    UnreadableFile,
}

impl RejectionReason {
    /// Returns a stable machine-readable code for this rejection reason.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::UnsupportedExtension => "UnsupportedExtension",
            Self::EmptyFile => "EmptyFile",
            Self::BelowMinSize => "BelowMinSize",
            Self::AboveMaxSize => "AboveMaxSize",
            Self::XmpFilterMismatch => "XmpFilterMismatch",
            Self::BelowMinFocusScore => "BelowMinFocusScore",
            Self::UnreadableFile => "UnreadableFile",
        }
    }
}

impl fmt::Display for RejectionReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedExtension => write!(f, "unsupported extension"),
            Self::EmptyFile => write!(f, "empty file (0 bytes)"),
            Self::BelowMinSize => write!(f, "below minimum byte size"),
            Self::AboveMaxSize => write!(f, "above maximum byte size"),
            Self::XmpFilterMismatch => write!(f, "does not match XMP filter criteria"),
            Self::BelowMinFocusScore => write!(f, "below minimum focus score"),
            Self::UnreadableFile => write!(f, "unreadable or missing file"),
        }
    }
}

/// Final classification for a candidate photo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum SelectionDecision {
    Keep,
    Reject(Vec<RejectionReason>),
}

impl SelectionDecision {
    /// Returns `true` if the candidate was selected to keep.
    #[must_use]
    pub fn is_keep(&self) -> bool {
        matches!(self, Self::Keep)
    }
}

/// A candidate paired with its evaluation decision.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EvaluatedPhoto {
    pub candidate: PhotoCandidate,
    pub decision: SelectionDecision,
    /// Original selection-rule rejection reasons preserved when a favorite entry forces `Keep`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub overridden_rejection_reasons: Vec<RejectionReason>,
}

/// Group of candidates sharing an identical embedded JPEG preview hash and byte length.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DuplicateGroup {
    pub preview_hash: u64,
    pub preview_len: usize,
    pub paths: Vec<PathBuf>,
}

/// Report-only burst group inferred from EXIF capture timestamp proximity (chain gap <= 2s)
/// or, when EXIF timestamps are absent, from consecutive/shared filename stems in the same
/// directory (non-numeric prefix + trailing numeric sequence, e.g. `IMG_1201`, `IMG_1202`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BurstGroup {
    pub directory: PathBuf,
    pub prefix: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub start_timestamp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end_timestamp: Option<String>,
    pub numbers: Vec<u64>,
    pub paths: Vec<PathBuf>,
}

/// Summary of an opt-in favorites import pass (`--favorites`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct FavoritesSummary {
    pub favorites_entries: usize,
    pub favorites_matched: usize,
    pub favorites_unmatched: usize,
}

/// Non-fatal per-file error recorded while writing selection XMP sidecars.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SidecarWriteErrorEntry {
    pub path: PathBuf,
    pub message: String,
}

/// Summary of an opt-in selection XMP sidecar write pass (`--write-selection-xmp`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SelectionXmpWriteSummary {
    pub written: usize,
    pub overwritten: usize,
    pub skipped_existing: usize,
    pub skipped_backup_exists: usize,
    pub errors: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub error_details: Vec<SidecarWriteErrorEntry>,
}

/// Structured summary of a selection pass across a set of candidates.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SelectionReport {
    pub total_scanned: usize,
    pub kept: usize,
    pub rejected: usize,
    // PT-BR: Contagem determinística de motivos de rejeição entre os itens rejeitados (chaveada por RejectionReason::code).
    // EN-GB: Deterministic count of rejection reasons across rejected items (keyed by RejectionReason::code).
    // AI-CTX: Omitted from JSON when empty for backward compatibility; recomputed after apply_favorites.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub rejection_reason_counts: BTreeMap<String, usize>,
    pub duplicate_group_count: usize,
    pub duplicate_groups: Vec<DuplicateGroup>,
    pub burst_group_count: usize,
    pub burst_groups: Vec<BurstGroup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub favorites: Option<FavoritesSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selection_xmp_write: Option<SelectionXmpWriteSummary>,
    pub items: Vec<EvaluatedPhoto>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate_with_ext(ext: Option<&str>) -> PhotoCandidate {
        let file_name = match ext {
            Some(e) => format!("frame_0001.{e}"),
            None => String::from("frame_0001"),
        };
        PhotoCandidate {
            path: PathBuf::from(&file_name),
            file_name,
            extension: ext.map(normalize_extension),
            byte_size: 1024,
            favorite: false,
            unreadable: false,
            embedded_preview: None,
            preview_hash: None,
            focus_score: None,
            exif_datetime_original: None,
            face_regions: None,
            face_focus_scores: None,
            embedded_xmp: None,
            xmp_summary: None,
            sidecar_xmp: None,
            sidecar_xmp_summary: None,
        }
    }

    #[test]
    fn default_criteria_uses_expected_defaults() {
        let criteria = SelectionCriteria::default();
        assert_eq!(criteria.min_bytes, 0);
        assert_eq!(criteria.max_bytes, None);
        assert!(criteria.reject_empty);
        assert!(!criteria.recursive);
        assert_eq!(criteria.min_rating, None);
        assert_eq!(criteria.required_label, None);
        assert_eq!(criteria.required_subject, None);
        assert_eq!(criteria.min_focus_score, None);
        assert_eq!(
            criteria.allowed_extensions,
            vec!["jpg", "jpeg", "png", "cr3", "dng", "tif", "tiff"]
        );
    }

    #[test]
    fn below_min_focus_score_reason_code_and_display_are_stable() {
        assert_eq!(
            RejectionReason::BelowMinFocusScore.code(),
            "BelowMinFocusScore"
        );
        assert_eq!(
            RejectionReason::BelowMinFocusScore.to_string(),
            "below minimum focus score"
        );
    }

    #[test]
    fn extension_matching_is_case_insensitive() {
        let criteria = SelectionCriteria::default();

        assert!(candidate_with_ext(Some("CR3")).has_allowed_extension(&criteria.allowed_extensions));
        assert!(candidate_with_ext(Some("jpg")).has_allowed_extension(&criteria.allowed_extensions));
        assert!(
            candidate_with_ext(Some("JPEG")).has_allowed_extension(&criteria.allowed_extensions)
        );
        assert!(
            candidate_with_ext(Some("TifF")).has_allowed_extension(&criteria.allowed_extensions)
        );
        assert!(
            !candidate_with_ext(Some("txt")).has_allowed_extension(&criteria.allowed_extensions)
        );
        assert!(!candidate_with_ext(None).has_allowed_extension(&criteria.allowed_extensions));
    }

    #[test]
    fn normalize_extension_trims_dots_and_lowercases() {
        assert_eq!(normalize_extension(".CR3"), "cr3");
        assert_eq!(normalize_extension("JPEG"), "jpeg");
        assert_eq!(normalize_extension("..png"), "png");
    }

    #[test]
    fn effective_xmp_summary_prefers_sidecar_over_embedded() {
        let embedded = XmpSummary {
            rating: Some(2),
            label: Some(String::from("Yellow")),
            ..XmpSummary::default()
        };
        let sidecar = XmpSummary {
            rating: Some(5),
            label: Some(String::from("Green")),
            ..XmpSummary::default()
        };

        let mut candidate = candidate_with_ext(Some("cr3"));
        assert_eq!(candidate.effective_xmp_summary(), None);

        candidate.xmp_summary = Some(embedded.clone());
        assert_eq!(candidate.effective_xmp_summary(), Some(&embedded));

        candidate.sidecar_xmp_summary = Some(sidecar.clone());
        assert_eq!(candidate.effective_xmp_summary(), Some(&sidecar));
        // Embedded summary remains intact and is not overwritten.
        assert_eq!(candidate.xmp_summary.as_ref(), Some(&embedded));
    }
}
