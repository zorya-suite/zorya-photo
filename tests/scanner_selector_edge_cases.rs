use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use zorya_photo::focus::FocusScore;
use zorya_photo::{
    detect_duplicate_groups, evaluate_candidate, scan_directory, EmbeddedJpegPreviewInfo,
    PhotoCandidate, RejectionReason, SelectionCriteria, SelectionDecision,
};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let seq = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "zorya_photo_edge_cases_{}_{}_{}",
            label,
            std::process::id(),
            seq
        ));
        fs::create_dir_all(&path).expect("create isolated temporary directory");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn synthetic_candidate(name: &str, ext: Option<&str>, byte_size: u64) -> PhotoCandidate {
    PhotoCandidate {
        path: PathBuf::from(format!("/synthetic/{name}")),
        file_name: name.to_string(),
        extension: ext.map(str::to_string),
        byte_size,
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

fn with_focus(mut candidate: PhotoCandidate, score: f64) -> PhotoCandidate {
    candidate.focus_score = Some(FocusScore {
        score,
        width: 100,
        height: 100,
    });
    candidate
}

fn with_preview(mut candidate: PhotoCandidate, hash: u64, byte_len: usize) -> PhotoCandidate {
    candidate.preview_hash = Some(hash);
    candidate.embedded_preview = Some(EmbeddedJpegPreviewInfo {
        offset: 128,
        byte_len,
    });
    candidate
}

// ---------------------------------------------------------------------------
// Quality, size, extension, and unreadable edge cases
// ---------------------------------------------------------------------------

#[test]
fn size_boundaries_are_inclusive_for_min_and_max() {
    let criteria = SelectionCriteria {
        min_bytes: 1024,
        max_bytes: Some(2048),
        ..SelectionCriteria::default()
    };

    let below_min = synthetic_candidate("a.jpg", Some("jpg"), 1023);
    let exact_min = synthetic_candidate("b.jpg", Some("jpg"), 1024);
    let exact_max = synthetic_candidate("c.jpg", Some("jpg"), 2048);
    let above_max = synthetic_candidate("d.jpg", Some("jpg"), 2049);

    assert_eq!(
        evaluate_candidate(&below_min, &criteria).decision,
        SelectionDecision::Reject(vec![RejectionReason::BelowMinSize])
    );
    assert_eq!(
        evaluate_candidate(&exact_min, &criteria).decision,
        SelectionDecision::Keep
    );
    assert_eq!(
        evaluate_candidate(&exact_max, &criteria).decision,
        SelectionDecision::Keep
    );
    assert_eq!(
        evaluate_candidate(&above_max, &criteria).decision,
        SelectionDecision::Reject(vec![RejectionReason::AboveMaxSize])
    );
}

#[test]
fn empty_file_respects_reject_empty_flag() {
    let empty = synthetic_candidate("zero.jpg", Some("jpg"), 0);

    let reject_criteria = SelectionCriteria {
        reject_empty: true,
        min_bytes: 0,
        ..SelectionCriteria::default()
    };
    assert_eq!(
        evaluate_candidate(&empty, &reject_criteria).decision,
        SelectionDecision::Reject(vec![RejectionReason::EmptyFile])
    );

    let allow_criteria = SelectionCriteria {
        reject_empty: false,
        min_bytes: 0,
        ..SelectionCriteria::default()
    };
    assert_eq!(
        evaluate_candidate(&empty, &allow_criteria).decision,
        SelectionDecision::Keep
    );
}

#[test]
fn missing_extension_is_rejected_and_mixed_case_is_kept() {
    let criteria = SelectionCriteria::default();

    let no_ext = synthetic_candidate("no_extension", None, 4096);
    let mixed_case = synthetic_candidate("shot.JpG", Some("JpG"), 4096);

    assert_eq!(
        evaluate_candidate(&no_ext, &criteria).decision,
        SelectionDecision::Reject(vec![RejectionReason::UnsupportedExtension])
    );
    assert_eq!(
        evaluate_candidate(&mixed_case, &criteria).decision,
        SelectionDecision::Keep
    );
}

#[test]
fn scanner_handles_invalid_raw_bytes_without_metadata_and_selector_rejects_unreadable() {
    let temp = TempTestDir::new("corrupt_raw");
    fs::write(
        temp.path().join("corrupt.cr3"),
        b"not-a-valid-raw-container",
    )
    .expect("write synthetic corrupt raw");
    fs::write(temp.path().join("empty.jpg"), b"").expect("write synthetic empty jpg");

    let candidates = scan_directory(temp.path(), false).expect("scan synthetic dir");
    assert_eq!(candidates.len(), 2);

    let corrupt = candidates
        .iter()
        .find(|c| c.file_name == "corrupt.cr3")
        .expect("corrupt.cr3 present");
    assert!(!corrupt.unreadable);
    assert!(corrupt.embedded_preview.is_none());
    assert!(corrupt.preview_hash.is_none());
    assert!(corrupt.focus_score.is_none());
    assert_eq!(
        evaluate_candidate(corrupt, &SelectionCriteria::default()).decision,
        SelectionDecision::Keep
    );

    let mut unreadable_candidate = synthetic_candidate("unreadable.cr3", Some("cr3"), 4096);
    unreadable_candidate.unreadable = true;
    assert_eq!(
        evaluate_candidate(&unreadable_candidate, &SelectionCriteria::default()).decision,
        SelectionDecision::Reject(vec![RejectionReason::UnreadableFile])
    );

    let empty_jpg = candidates
        .iter()
        .find(|c| c.file_name == "empty.jpg")
        .expect("empty.jpg present");
    assert!(!empty_jpg.unreadable);
    assert_eq!(
        evaluate_candidate(empty_jpg, &SelectionCriteria::default()).decision,
        SelectionDecision::Reject(vec![RejectionReason::EmptyFile])
    );
}

// ---------------------------------------------------------------------------
// Focus score edge cases
// ---------------------------------------------------------------------------

#[test]
fn focus_threshold_none_keeps_missing_and_low_scores() {
    let criteria = SelectionCriteria {
        min_focus_score: None,
        ..SelectionCriteria::default()
    };

    let missing = synthetic_candidate("missing.jpg", Some("jpg"), 1024);
    let zero = with_focus(synthetic_candidate("zero.jpg", Some("jpg"), 1024), 0.0);

    assert_eq!(
        evaluate_candidate(&missing, &criteria).decision,
        SelectionDecision::Keep
    );
    assert_eq!(
        evaluate_candidate(&zero, &criteria).decision,
        SelectionDecision::Keep
    );
}

#[test]
fn focus_threshold_is_inclusive_and_rejects_missing_score() {
    let criteria = SelectionCriteria {
        min_focus_score: Some(25.0),
        ..SelectionCriteria::default()
    };

    let missing = synthetic_candidate("missing.jpg", Some("jpg"), 1024);
    let below = with_focus(synthetic_candidate("below.jpg", Some("jpg"), 1024), 24.99);
    let exact = with_focus(synthetic_candidate("exact.jpg", Some("jpg"), 1024), 25.0);
    let above = with_focus(synthetic_candidate("above.jpg", Some("jpg"), 1024), 120.5);

    assert_eq!(
        evaluate_candidate(&missing, &criteria).decision,
        SelectionDecision::Reject(vec![RejectionReason::BelowMinFocusScore])
    );
    assert_eq!(
        evaluate_candidate(&below, &criteria).decision,
        SelectionDecision::Reject(vec![RejectionReason::BelowMinFocusScore])
    );
    assert_eq!(
        evaluate_candidate(&exact, &criteria).decision,
        SelectionDecision::Keep
    );
    assert_eq!(
        evaluate_candidate(&above, &criteria).decision,
        SelectionDecision::Keep
    );
}

#[test]
fn non_finite_focus_thresholds_fail_closed() {
    let sharp = with_focus(synthetic_candidate("sharp.jpg", Some("jpg"), 1024), 500.0);

    for bad_threshold in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let criteria = SelectionCriteria {
            min_focus_score: Some(bad_threshold),
            ..SelectionCriteria::default()
        };
        assert_eq!(
            evaluate_candidate(&sharp, &criteria).decision,
            SelectionDecision::Reject(vec![RejectionReason::BelowMinFocusScore]),
            "non-finite threshold {bad_threshold} must fail closed"
        );
    }
}

// ---------------------------------------------------------------------------
// Duplicate detection edge cases
// ---------------------------------------------------------------------------

#[test]
fn duplicate_detection_ignores_empty_unique_and_incomplete_previews() {
    assert!(detect_duplicate_groups(&[]).is_empty());

    let mut missing_hash = synthetic_candidate("no_hash.cr3", Some("cr3"), 4096);
    missing_hash.embedded_preview = Some(EmbeddedJpegPreviewInfo {
        offset: 0,
        byte_len: 512,
    });

    let mut missing_preview = synthetic_candidate("no_preview.cr3", Some("cr3"), 4096);
    missing_preview.preview_hash = Some(42);

    let same_hash_diff_len_a = with_preview(
        synthetic_candidate("len_a.cr3", Some("cr3"), 4096),
        99,
        1000,
    );
    let same_hash_diff_len_b = with_preview(
        synthetic_candidate("len_b.cr3", Some("cr3"), 4096),
        99,
        1001,
    );

    let unique = with_preview(synthetic_candidate("unique.cr3", Some("cr3"), 4096), 7, 500);

    let groups = detect_duplicate_groups(&[
        missing_hash,
        missing_preview,
        same_hash_diff_len_a,
        same_hash_diff_len_b,
        unique,
    ]);
    assert!(groups.is_empty());
}

#[test]
fn duplicate_detection_groups_and_sorts_deterministically() {
    let candidates = vec![
        with_preview(synthetic_candidate("g2_z.cr3", Some("cr3"), 4096), 200, 800),
        with_preview(synthetic_candidate("g1_b.cr3", Some("cr3"), 4096), 100, 600),
        with_preview(synthetic_candidate("g2_a.cr3", Some("cr3"), 4096), 200, 800),
        with_preview(synthetic_candidate("g1_a.cr3", Some("cr3"), 4096), 100, 600),
        with_preview(synthetic_candidate("solo.cr3", Some("cr3"), 4096), 300, 900),
    ];

    let groups = detect_duplicate_groups(&candidates);
    assert_eq!(groups.len(), 2);

    assert_eq!(groups[0].preview_hash, 100);
    assert_eq!(groups[0].preview_len, 600);
    assert_eq!(
        groups[0].paths,
        vec![
            PathBuf::from("/synthetic/g1_a.cr3"),
            PathBuf::from("/synthetic/g1_b.cr3"),
        ]
    );

    assert_eq!(groups[1].preview_hash, 200);
    assert_eq!(groups[1].preview_len, 800);
    assert_eq!(
        groups[1].paths,
        vec![
            PathBuf::from("/synthetic/g2_a.cr3"),
            PathBuf::from("/synthetic/g2_z.cr3"),
        ]
    );
}
