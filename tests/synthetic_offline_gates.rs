use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use zorya_photo::model::{
    EvaluatedPhoto, PhotoCandidate, RejectionReason, SelectionDecision, SelectionReport,
};
use zorya_photo::{
    compute_dhash_64, escape_csv_field, hamming_distance_u64, is_ai_provider_feature_enabled,
    is_colab_offload_feature_enabled, is_layer2_ort_compiled, neutralize_csv_formula,
    render_selection_csv, validate_safe_relative_path, write_selection_csv, AiProviderConfig,
    CsvExportError, Layer2AnalysisConfig, DEFAULT_MAX_DHASH_DISTANCE, SELECTION_CSV_HEADER,
};

struct TempSandbox {
    dir: PathBuf,
}

impl TempSandbox {
    fn new(label: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "zorya_photo_synthetic_gates_{}_{}_{}",
            label,
            std::process::id(),
            id
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp sandbox dir");
        Self { dir }
    }
}

impl Drop for TempSandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn synthetic_gates_keep_ai_and_offload_disabled_by_default() {
    let ai_cfg = AiProviderConfig::default();
    assert!(!ai_cfg.enabled, "ai provider must default to disabled");

    let layer2_cfg = Layer2AnalysisConfig::default();
    assert!(
        !layer2_cfg.enabled,
        "layer2 analysis must default to disabled"
    );

    if !cfg!(feature = "colab-offload") {
        assert!(
            !is_colab_offload_feature_enabled(),
            "colab offload must be disabled without explicit feature"
        );
    }
    if !cfg!(feature = "ai-provider") {
        assert!(
            !is_ai_provider_feature_enabled(),
            "ai-provider must be disabled without explicit feature"
        );
    }
    if !cfg!(feature = "layer2-ort") {
        assert!(
            !is_layer2_ort_compiled(),
            "layer2-ort must be disabled without explicit feature"
        );
    }
}

#[test]
fn synthetic_csv_formula_neutralization_and_escaping() {
    assert_eq!(neutralize_csv_formula("=SUM(A1:A2)"), "'=SUM(A1:A2)");
    assert_eq!(neutralize_csv_formula("+cmd"), "'+cmd");
    assert_eq!(neutralize_csv_formula("-1+2"), "'-1+2");
    assert_eq!(neutralize_csv_formula("@import"), "'@import");
    assert_eq!(neutralize_csv_formula("normal.jpg"), "normal.jpg");

    assert_eq!(escape_csv_field("a,b"), "\"a,b\"");
    assert_eq!(escape_csv_field("a\"b"), "\"a\"\"b\"");
}

#[test]
fn synthetic_safe_relative_path_blocks_traversal() {
    assert!(validate_safe_relative_path("shoot/frame_001.txt").is_ok());
    assert!(validate_safe_relative_path("../escape.txt").is_err());
    assert!(validate_safe_relative_path("shoot/../../escape.txt").is_err());
    assert!(validate_safe_relative_path("/etc/passwd").is_err());
}

#[test]
fn synthetic_dhash_is_deterministic_in_memory_and_sandbox_is_isolated() {
    let sandbox = TempSandbox::new("dhash");
    let marker = sandbox.dir.join("synthetic_note.txt");
    fs::write(&marker, "synthetic-only-no-real-photo").expect("write synthetic marker");
    assert!(marker.exists());

    let mut gradient = vec![0u8; 32 * 32];
    for y in 0..32usize {
        for x in 0..32usize {
            gradient[y * 32 + x] = ((x * 7 + y) % 256) as u8;
        }
    }
    let h1 = compute_dhash_64(&gradient, 32, 32).expect("dhash for synthetic gradient");
    let h2 =
        compute_dhash_64(&gradient, 32, 32).expect("deterministic dhash for synthetic gradient");
    assert_eq!(h1, h2, "dhash must be deterministic");
    assert_eq!(hamming_distance_u64(h1, h2), 0);

    let inverted: Vec<u8> = gradient.iter().map(|v| 255 - v).collect();
    let h_inv = compute_dhash_64(&inverted, 32, 32).expect("dhash for inverted synthetic buffer");
    assert!(
        hamming_distance_u64(h1, h_inv) > DEFAULT_MAX_DHASH_DISTANCE,
        "inverted synthetic buffer should exceed DEFAULT_MAX_DHASH_DISTANCE"
    );
}

#[test]
fn synthetic_dhash_regression_thresholds_and_edge_cases() {
    // Constant flat image produces 0 for all horizontal comparisons.
    let flat = vec![128u8; 32 * 32];
    assert_eq!(compute_dhash_64(&flat, 32, 32), Some(0));

    // Horizontal ramp has strictly increasing adjacent luma values.
    let mut ramp = vec![0u8; 32 * 32];
    for y in 0..32usize {
        for x in 0..32usize {
            ramp[y * 32 + x] = (x * 8) as u8;
        }
    }
    let h_ramp = compute_dhash_64(&ramp, 32, 32).expect("dhash for horizontal ramp");

    // Equivalent input with minor synthetic perturbation stays within threshold.
    let mut perturbed = ramp.clone();
    for px in perturbed.iter_mut().step_by(17) {
        *px = px.saturating_add(1);
    }
    let h_perturbed = compute_dhash_64(&perturbed, 32, 32).expect("dhash for perturbed ramp");
    assert!(
        hamming_distance_u64(h_ramp, h_perturbed) <= DEFAULT_MAX_DHASH_DISTANCE,
        "minor perturbation must remain within DEFAULT_MAX_DHASH_DISTANCE"
    );

    // Valid positive dimensions smaller than 9x8 are supported by downsample_luma_area.
    assert_eq!(compute_dhash_64(&[0u8; 64], 8, 8), Some(0));

    // Invalid dimensions (zero) or mismatched buffer length return None without panicking.
    assert_eq!(compute_dhash_64(&[], 0, 0), None);
    assert_eq!(compute_dhash_64(&[0u8; 10], 32, 32), None);
}

#[test]
fn synthetic_catalog_csv_without_photos_exports_safely_with_features_off() {
    let sandbox = TempSandbox::new("csv_no_photo");
    let missing_photo = sandbox.dir.join("synthetic_no_file_001.jpg");
    assert!(!missing_photo.exists(), "must not create real photo files");

    let synthetic_candidate = |file_name: &str, path: PathBuf, unreadable: bool| PhotoCandidate {
        path,
        file_name: file_name.to_string(),
        extension: Some("jpg".to_string()),
        byte_size: 0,
        favorite: false,
        unreadable,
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
    };

    let keep_item = EvaluatedPhoto {
        candidate: synthetic_candidate("synthetic_keep_001.jpg", missing_photo, false),
        decision: SelectionDecision::Keep,
        overridden_rejection_reasons: Vec::new(),
    };
    let reject_item = EvaluatedPhoto {
        candidate: synthetic_candidate(
            "=formula_row.jpg",
            sandbox.dir.join("synthetic_no_file_002.jpg"),
            true,
        ),
        decision: SelectionDecision::Reject(vec![RejectionReason::UnreadableFile]),
        overridden_rejection_reasons: Vec::new(),
    };

    let mut rejection_reason_counts = BTreeMap::new();
    rejection_reason_counts.insert("UnreadableFile".to_string(), 1);

    let report = SelectionReport {
        total_scanned: 2,
        kept: 1,
        rejected: 1,
        rejection_reason_counts,
        duplicate_group_count: 0,
        duplicate_groups: Vec::new(),
        burst_group_count: 0,
        burst_groups: Vec::new(),
        favorites: None,
        selection_xmp_write: None,
        items: vec![keep_item, reject_item],
    };

    let csv = render_selection_csv(&report);
    let lines: Vec<&str> = csv.lines().collect();
    assert_eq!(lines[0], SELECTION_CSV_HEADER);
    assert_eq!(lines.len(), 3, "header + 2 synthetic rows");
    assert!(lines[1].starts_with("synthetic_keep_001.jpg,"));
    assert!(lines[2].starts_with("'=formula_row.jpg,"));
    assert!(lines[2].contains(",Reject,UnreadableFile,"));

    let out_csv = sandbox.dir.join("synthetic_catalog.csv");
    let written = write_selection_csv(&report, &out_csv).expect("write synthetic catalog csv");
    assert_eq!(written, 2);

    // Non-destructive guard: writing again to the same path must fail.
    let err = write_selection_csv(&report, &out_csv).expect_err("refuse overwrite");
    assert!(matches!(err, CsvExportError::TargetAlreadyExists(_)));
}
