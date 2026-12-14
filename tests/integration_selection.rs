use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use zorya_photo::{scan_and_select, RejectionReason, SelectionCriteria, SelectionDecision};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let seq = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "zorya_photo_integration_{}_{}_{}",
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

fn write_dummy_file(path: &Path, size: usize) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent directory");
    }
    let bytes = vec![0xAB_u8; size];
    fs::write(path, bytes).expect("write synthetic fixture file");
}

fn populate_synthetic_fixtures(root: &Path) {
    write_dummy_file(&root.join("frame_01.jpg"), 2048);
    write_dummy_file(&root.join("frame_02.CR3"), 4096);
    write_dummy_file(&root.join("empty_03.dng"), 0);
    write_dummy_file(&root.join("small_04.png"), 128);
    write_dummy_file(&root.join("notes.txt"), 512);
    write_dummy_file(&root.join("nested").join("sub_05.tiff"), 3072);
}

#[test]
fn non_recursive_selection_classifies_top_level_candidates() {
    let temp_dir = TempTestDir::new("non_recursive");
    let root = temp_dir.path().to_path_buf();
    populate_synthetic_fixtures(&root);

    let criteria = SelectionCriteria {
        min_bytes: 500,
        recursive: false,
        ..SelectionCriteria::default()
    };

    let report = scan_and_select(&root, &criteria).expect("scan_and_select should succeed");

    assert_eq!(report.total_scanned, 5);
    assert_eq!(report.kept, 2);
    assert_eq!(report.rejected, 3);
    assert_eq!(report.total_scanned, report.kept + report.rejected);

    let by_name: HashMap<&str, &SelectionDecision> = report
        .items
        .iter()
        .map(|item| (item.candidate.file_name.as_str(), &item.decision))
        .collect();

    assert_eq!(by_name.get("frame_01.jpg"), Some(&&SelectionDecision::Keep));
    assert_eq!(by_name.get("frame_02.CR3"), Some(&&SelectionDecision::Keep));
    assert_eq!(
        by_name.get("empty_03.dng"),
        Some(&&SelectionDecision::Reject(vec![
            RejectionReason::EmptyFile,
            RejectionReason::BelowMinSize,
        ]))
    );
    assert_eq!(
        by_name.get("small_04.png"),
        Some(&&SelectionDecision::Reject(vec![
            RejectionReason::BelowMinSize,
        ]))
    );
    assert_eq!(
        by_name.get("notes.txt"),
        Some(&&SelectionDecision::Reject(vec![
            RejectionReason::UnsupportedExtension,
        ]))
    );
    assert!(!by_name.contains_key("sub_05.tiff"));

    drop(temp_dir);
    assert!(
        !root.exists(),
        "temporary test directory must be cleaned up on drop"
    );
}

#[test]
fn recursive_selection_includes_nested_candidates_and_cleans_up() {
    let temp_dir = TempTestDir::new("recursive");
    let root = temp_dir.path().to_path_buf();
    populate_synthetic_fixtures(&root);

    let criteria = SelectionCriteria {
        min_bytes: 500,
        recursive: true,
        ..SelectionCriteria::default()
    };

    let report = scan_and_select(&root, &criteria).expect("recursive scan_and_select");

    assert_eq!(report.total_scanned, 6);
    assert_eq!(report.kept, 3);
    assert_eq!(report.rejected, 3);
    assert_eq!(report.total_scanned, report.kept + report.rejected);

    let by_name: HashMap<&str, &SelectionDecision> = report
        .items
        .iter()
        .map(|item| (item.candidate.file_name.as_str(), &item.decision))
        .collect();

    assert_eq!(by_name.get("frame_01.jpg"), Some(&&SelectionDecision::Keep));
    assert_eq!(by_name.get("frame_02.CR3"), Some(&&SelectionDecision::Keep));
    assert_eq!(by_name.get("sub_05.tiff"), Some(&&SelectionDecision::Keep));

    // Verify JSON serialization works cleanly for the generated report.
    let json = serde_json::to_string_pretty(&report).expect("SelectionReport serializes to JSON");
    assert!(json.contains("\"total_scanned\": 6"));
    assert!(json.contains("\"sub_05.tiff\""));

    drop(temp_dir);
    assert!(
        !root.exists(),
        "temporary test directory must be cleaned up on drop"
    );
}
