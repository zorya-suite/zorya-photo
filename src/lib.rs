pub mod eyes;
pub mod focus;
pub mod model;
pub mod raw_meta;
pub mod scanner;
pub mod selector;

use std::path::Path;

#[cfg(feature = "ml-eyes")]
pub use eyes::TractEyeAnalyzer;
pub use eyes::{
    analyze_with_fallback, compute_eye_aspect_ratio, validate_eye_state_tag, EyeAnalysisReport,
    EyeAnalyzer, EyeError, EyeLandmarkPoint, EyeObservation, EyeState, ManualEyeAnnotation,
    DEFAULT_EYE_AR_OPEN_THRESHOLD,
};
pub use focus::{
    compute_grayscale_focus_score, compute_jpeg_preview_focus_score, compute_region_focus_score,
    decode_jpeg_to_luma, FocusScore,
};
pub use model::{
    normalize_extension, DuplicateGroup, EmbeddedJpegPreviewInfo, EvaluatedPhoto, FaceRegion,
    PhotoCandidate, RejectionReason, SelectionCriteria, SelectionDecision, SelectionReport,
    XmpSummary, DEFAULT_ALLOWED_EXTENSIONS,
};
pub use raw_meta::{
    build_xmp_packet, escape_xml, extract_embedded_jpeg_preview, extract_embedded_xmp,
    extract_raw_metadata_from_bytes, extract_raw_metadata_from_file, extract_sidecar_xmp_for_raw,
    find_sidecar_xmp_path, fnv1a_64, is_raw_extension, parse_mwg_face_regions, parse_xmp_summary,
    plan_preview_export_path, preview_export_filename, write_sidecar_xmp_atomic,
    write_sidecar_xmp_for_raw_atomic, EmbeddedJpegPreview, RawMetadata, SidecarXmpMetadata,
    XmpWriteError, RAW_EXTENSIONS,
};
pub use scanner::{scan_directory, ScanError};
pub use selector::{detect_duplicate_groups, evaluate_candidate, evaluate_candidates};

/// Scans `root` according to `criteria.recursive` and evaluates all discovered candidates.
pub fn scan_and_select(
    root: &Path,
    criteria: &SelectionCriteria,
) -> Result<SelectionReport, ScanError> {
    let candidates = scan_directory(root, criteria.recursive)?;
    Ok(evaluate_candidates(&candidates, criteria))
}
