use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use zorya_photo::{scan_and_select, SelectionCriteria};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let seq = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "zorya_photo_raw_integration_{}_{}_{}",
            label,
            std::process::id(),
            seq
        ));
        fs::create_dir_all(&path).expect("create isolated temp dir");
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

fn synthetic_jpeg(payload: &[u8]) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x02, 0xFF, 0xDA, 0x00, 0x02];
    out.extend_from_slice(payload);
    out.extend_from_slice(&[0xFF, 0xD9]);
    out
}

#[test]
fn scan_and_select_extracts_optional_raw_preview_and_xmp_read_only() {
    let temp = TempTestDir::new("extract");
    let root = temp.path();

    let preview_bytes = synthetic_jpeg(b"synthetic_preview_stream");
    let xmp_bytes = br#"<?xpacket begin="" id="synthetic"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF><rdf:Description xmp:Rating="5" xmp:Label="Blue"><dc:title><rdf:Alt><rdf:li xml:lang="x-default">Alpine Dawn</rdf:li></rdf:Alt></dc:title><dc:subject><rdf:Bag><rdf:li>alpine</rdf:li><rdf:li>dawn</rdf:li></rdf:Bag></dc:subject></rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#;

    let mut both = vec![0x49, 0x49, 0x2A, 0x00];
    let both_preview_offset = both.len();
    both.extend_from_slice(&preview_bytes);
    both.extend_from_slice(xmp_bytes);

    let mut preview_only = vec![0x00; 8];
    preview_only.extend_from_slice(&preview_bytes);

    let mut xmp_only = vec![0x11; 8];
    xmp_only.extend_from_slice(xmp_bytes);

    let neither = b"synthetic raw data with no preview and no xmp".to_vec();
    let mut invalid_xmp = br#"<?xpacket begin=""?>"#.to_vec();
    invalid_xmp.extend_from_slice(&[0xFF, 0xFE]);
    invalid_xmp.extend_from_slice(br#"<?xpacket end="w"?>"#);

    let plain_jpg = synthetic_jpeg(b"not_a_raw_container");

    let fixtures: Vec<(&str, Vec<u8>)> = vec![
        ("both.CR3", both),
        ("preview_only.dng", preview_only),
        ("xmp_only.dng", xmp_only),
        ("neither.dng", neither),
        ("bad_xmp.cr3", invalid_xmp),
        ("plain.jpg", plain_jpg),
    ];

    for (name, data) in &fixtures {
        fs::write(root.join(name), data).expect("write synthetic fixture");
    }

    let report = scan_and_select(root, &SelectionCriteria::default())
        .expect("scan_and_select should succeed");

    let by_name: HashMap<&str, _> = report
        .items
        .iter()
        .map(|item| (item.candidate.file_name.as_str(), &item.candidate))
        .collect();

    let both_item = by_name["both.CR3"];
    let both_preview = both_item
        .embedded_preview
        .expect("both.CR3 should expose embedded_preview");
    assert_eq!(both_preview.offset, both_preview_offset);
    assert_eq!(both_preview.byte_len, preview_bytes.len());
    assert_eq!(
        both_item.embedded_xmp.as_deref(),
        Some(std::str::from_utf8(xmp_bytes).expect("valid utf8 fixture"))
    );
    let both_summary = both_item
        .xmp_summary
        .as_ref()
        .expect("both.CR3 should expose xmp_summary");
    assert_eq!(both_summary.rating, Some(5));
    assert_eq!(both_summary.label.as_deref(), Some("Blue"));
    assert_eq!(both_summary.title.as_deref(), Some("Alpine Dawn"));
    assert_eq!(both_summary.subjects, vec!["alpine", "dawn"]);

    let preview_item = by_name["preview_only.dng"];
    assert!(preview_item.embedded_preview.is_some());
    assert_eq!(preview_item.embedded_xmp, None);
    assert_eq!(preview_item.xmp_summary, None);

    let xmp_item = by_name["xmp_only.dng"];
    assert_eq!(xmp_item.embedded_preview, None);
    assert!(xmp_item.embedded_xmp.is_some());
    assert_eq!(
        xmp_item.xmp_summary.as_ref().and_then(|s| s.rating),
        Some(5)
    );

    let neither_item = by_name["neither.dng"];
    assert_eq!(neither_item.embedded_preview, None);
    assert_eq!(neither_item.embedded_xmp, None);
    assert_eq!(neither_item.xmp_summary, None);

    let bad_xmp_item = by_name["bad_xmp.cr3"];
    assert_eq!(bad_xmp_item.embedded_preview, None);
    assert_eq!(bad_xmp_item.embedded_xmp, None);
    assert_eq!(bad_xmp_item.xmp_summary, None);

    let jpg_item = by_name["plain.jpg"];
    assert_eq!(jpg_item.embedded_preview, None);
    assert_eq!(jpg_item.embedded_xmp, None);
    assert_eq!(jpg_item.xmp_summary, None);

    // JSON report contains summary metadata (not raw binary preview bytes) and optional XMP summary.
    let json = serde_json::to_string_pretty(&report).expect("serialize report");
    assert!(json.contains("\"embedded_preview\""));
    assert!(json.contains("\"byte_len\""));
    assert!(json.contains("\"embedded_xmp\""));
    assert!(json.contains("\"xmp_summary\""));
    assert!(json.contains("\"rating\": 5"));
    assert!(json.contains("\"label\": \"Blue\""));

    // Verify CLI human output includes concise summary indicators.
    let bin = env!("CARGO_BIN_EXE_zorya-photo");
    let output = Command::new(bin)
        .arg(root)
        .output()
        .expect("run zorya-photo CLI");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("cli stdout utf8");
    assert!(stdout.contains("preview:"));
    assert!(stdout.contains("xmp:"));
    assert!(stdout.contains("rating: 5"));
    assert!(stdout.contains("label: Blue"));

    // Verify strict read-only guarantee: every fixture file is byte-for-byte unchanged.
    for (name, original) in &fixtures {
        let after = fs::read(root.join(name)).expect("read fixture after scan");
        assert_eq!(&after, original, "fixture {name} must not be modified");
    }
}

#[test]
fn scan_and_select_loads_sidecar_xmp_with_explicit_precedence() {
    let temp = TempTestDir::new("sidecar");
    let root = temp.path();

    let embedded_xmp = br#"<?xpacket begin="" id="emb"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF><rdf:Description xmp:Rating="2" xmp:Label="Yellow"/></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#;
    let sidecar_xmp = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF><rdf:Description xmp:Rating="5" xmp:Label="Green"><dc:title><rdf:Alt><rdf:li xml:lang="x-default">Edited Sidecar</rdf:li></rdf:Alt></dc:title></rdf:Description></rdf:RDF></x:xmpmeta>"#;

    let mut raw_with_both = vec![0x49, 0x49, 0x2A, 0x00];
    raw_with_both.extend_from_slice(embedded_xmp);

    let raw_sidecar_only = b"synthetic-dng-without-embedded-xmp".to_vec();
    let malformed_sidecar = b"not valid xmp tags".to_vec();

    let fixtures: Vec<(&str, Vec<u8>)> = vec![
        ("IMG_1234.CR3", raw_with_both),
        ("img_1234.XMP", sidecar_xmp.to_vec()),
        ("shot_02.dng", raw_sidecar_only),
        ("shot_02.xmp", sidecar_xmp.to_vec()),
        ("shot_03.nef", b"synthetic-nef".to_vec()),
        ("shot_03.xmp", malformed_sidecar),
    ];

    for (name, data) in &fixtures {
        fs::write(root.join(name), data).expect("write synthetic fixture");
    }

    let report = scan_and_select(root, &SelectionCriteria::default())
        .expect("scan_and_select should succeed");

    let by_name: HashMap<&str, _> = report
        .items
        .iter()
        .map(|item| (item.candidate.file_name.as_str(), &item.candidate))
        .collect();

    // Case 1: Both embedded and sidecar XMP present -> neither is overwritten, sidecar wins in effective_xmp_summary().
    let img = by_name["IMG_1234.CR3"];
    assert_eq!(
        img.xmp_summary.as_ref().and_then(|s| s.rating),
        Some(2),
        "embedded summary must remain intact"
    );
    assert_eq!(
        img.sidecar_xmp_summary.as_ref().and_then(|s| s.rating),
        Some(5)
    );
    let effective = img
        .effective_xmp_summary()
        .expect("effective summary should be present");
    assert_eq!(effective.rating, Some(5));
    assert_eq!(effective.label.as_deref(), Some("Green"));
    assert_eq!(effective.title.as_deref(), Some("Edited Sidecar"));

    // Case 2: Sidecar XMP only (no embedded XMP).
    let shot2 = by_name["shot_02.dng"];
    assert_eq!(shot2.embedded_xmp, None);
    assert_eq!(shot2.xmp_summary, None);
    assert!(shot2.sidecar_xmp.is_some());
    assert_eq!(
        shot2.effective_xmp_summary().and_then(|s| s.rating),
        Some(5)
    );

    // Case 3: Malformed sidecar XMP -> raw text loaded, summary gracefully None.
    let shot3 = by_name["shot_03.nef"];
    assert!(shot3.sidecar_xmp.is_some());
    assert_eq!(shot3.sidecar_xmp_summary, None);
    assert_eq!(shot3.effective_xmp_summary(), None);

    // JSON report includes sidecar fields.
    let json = serde_json::to_string_pretty(&report).expect("serialize report");
    assert!(json.contains("\"sidecar_xmp\""));
    assert!(json.contains("\"sidecar_xmp_summary\""));

    // CLI human output reflects effective (sidecar) rating/label.
    let bin = env!("CARGO_BIN_EXE_zorya-photo");
    let output = Command::new(bin)
        .arg(root)
        .output()
        .expect("run zorya-photo CLI");
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).expect("cli stdout utf8");
    assert!(stdout.contains("sidecar_xmp:"));
    assert!(stdout.contains("rating: 5"));
    assert!(stdout.contains("label: Green"));

    // Verify strict read-only guarantee for both RAW and .xmp sidecar files.
    for (name, original) in &fixtures {
        let after = fs::read(root.join(name)).expect("read fixture after scan");
        assert_eq!(&after, original, "fixture {name} must not be modified");
    }
}

#[test]
fn cli_export_previews_writes_to_output_dir_without_overwriting_or_mutating_sources() {
    let temp = TempTestDir::new("export_previews");
    let source_dir = temp.path().join("source");
    let output_dir = temp.path().join("nested").join("previews_out");
    fs::create_dir_all(&source_dir).expect("create source dir");

    let preview_a = synthetic_jpeg(b"preview_bytes_for_shot_a");
    let mut raw_a = vec![0x49, 0x49, 0x2A, 0x00];
    raw_a.extend_from_slice(&preview_a);

    let preview_collision = synthetic_jpeg(b"new_preview_that_must_not_overwrite");
    let mut raw_collision = vec![0x4D, 0x4D, 0x00, 0x2A];
    raw_collision.extend_from_slice(&preview_collision);

    let raw_no_preview = b"synthetic-dng-without-preview".to_vec();
    let sidecar_a = b"<x:xmpmeta><rdf:Description xmp:Rating=\"4\"/></x:xmpmeta>".to_vec();

    let source_fixtures: Vec<(&str, Vec<u8>)> = vec![
        ("shot_a.CR3", raw_a),
        ("shot_a.xmp", sidecar_a),
        ("shot_b.dng", raw_no_preview),
        ("existing.nef", raw_collision),
    ];
    for (name, bytes) in &source_fixtures {
        fs::write(source_dir.join(name), bytes).expect("write source fixture");
    }

    // First run creates output_dir automatically and writes previews without touching source_dir.
    let bin = env!("CARGO_BIN_EXE_zorya-photo");
    let first_run = Command::new(bin)
        .arg(&source_dir)
        .arg("--export-previews")
        .arg(&output_dir)
        .output()
        .expect("run zorya-photo --export-previews");
    assert!(first_run.status.success());
    assert!(output_dir.is_dir(), "output directory must be created");

    let exported_a =
        fs::read(output_dir.join("shot_a_preview.jpg")).expect("read exported preview");
    assert_eq!(exported_a, preview_a);
    assert!(!output_dir.join("shot_b_preview.jpg").exists());
    assert!(!source_dir.join("shot_a_preview.jpg").exists());

    // Replace existing_preview.jpg with a sentinel file and re-run to verify no overwrite occurs.
    let sentinel = b"existing-different-file-must-not-be-overwritten".to_vec();
    fs::write(output_dir.join("existing_preview.jpg"), &sentinel).expect("write sentinel file");
    let _ = fs::remove_file(output_dir.join("shot_a_preview.jpg"));

    let second_run = Command::new(bin)
        .arg(&source_dir)
        .arg("--export-previews")
        .arg(&output_dir)
        .output()
        .expect("re-run zorya-photo --export-previews");
    assert!(second_run.status.success());
    let stdout = String::from_utf8(second_run.stdout).expect("cli stdout utf8");
    assert!(stdout.contains("Previews exported: 1"));
    assert!(stdout.contains("Skipped (no preview): 2"));
    assert!(stdout.contains("Skipped (already exists): 1"));

    assert_eq!(
        fs::read(output_dir.join("existing_preview.jpg")).expect("read sentinel after re-run"),
        sentinel,
        "existing different file must not be overwritten"
    );

    // Verify all source RAW and sidecar files are byte-for-byte unchanged.
    for (name, original) in &source_fixtures {
        let after = fs::read(source_dir.join(name)).expect("read source fixture after export");
        assert_eq!(
            &after, original,
            "source fixture {name} must not be modified"
        );
    }
}

#[test]
fn scan_and_select_and_cli_apply_xmp_filters_with_sidecar_precedence() {
    let temp = TempTestDir::new("xmp_filters");
    let root = temp.path();

    // 1. Keep: embedded rating=1, sidecar overrides to rating=5, label=Green, subject=alpine.
    let mut keep_raw = vec![0x49, 0x49, 0x2A, 0x00];
    keep_raw.extend_from_slice(
        br#"<x:xmpmeta><rdf:Description xmp:Rating="1" xmp:Label="Red"/></x:xmpmeta>"#,
    );
    let keep_sidecar = br#"<x:xmpmeta><rdf:Description xmp:Rating="5" xmp:Label="Green"><dc:subject><rdf:Bag><rdf:li>alpine</rdf:li></rdf:Bag></dc:subject></rdf:Description></x:xmpmeta>"#
        .to_vec();

    // 2. Reject: embedded rating=3 < min_rating 4.
    let mut low_rating_raw = vec![0x49, 0x49, 0x2A, 0x00];
    low_rating_raw.extend_from_slice(
        br#"<x:xmpmeta><rdf:Description xmp:Rating="3" xmp:Label="Green"><dc:subject><rdf:Bag><rdf:li>alpine</rdf:li></rdf:Bag></dc:subject></rdf:Description></x:xmpmeta>"#,
    );

    // 3. Reject: no XMP at all when XMP filters are enabled.
    let plain_jpg = synthetic_jpeg(b"no_xmp_here");

    let fixtures: Vec<(&str, Vec<u8>)> = vec![
        ("keep_shot.CR3", keep_raw),
        ("keep_shot.xmp", keep_sidecar),
        ("low_rating.dng", low_rating_raw),
        ("plain.jpg", plain_jpg),
    ];
    for (name, bytes) in &fixtures {
        fs::write(root.join(name), bytes).expect("write synthetic fixture");
    }

    let criteria = SelectionCriteria {
        min_rating: Some(4),
        required_label: Some(String::from("green")),
        required_subject: Some(String::from("ALPINE")),
        ..SelectionCriteria::default()
    };
    let report = scan_and_select(root, &criteria).expect("scan_and_select with XMP filters");
    assert_eq!(report.total_scanned, 4);
    assert_eq!(report.kept, 1);
    assert_eq!(report.rejected, 3);
    assert_eq!(report.total_scanned, report.kept + report.rejected);

    // Verify CLI human & JSON output with --min-rating, --require-label, --require-subject.
    let bin = env!("CARGO_BIN_EXE_zorya-photo");
    let human = Command::new(bin)
        .arg(root)
        .args([
            "--min-rating",
            "4",
            "--require-label",
            "green",
            "--require-subject",
            "ALPINE",
        ])
        .output()
        .expect("run CLI with XMP filters");
    assert!(human.status.success());
    let human_stdout = String::from_utf8(human.stdout).expect("human stdout utf8");
    assert!(human_stdout.contains("Scanned: 4 | Kept: 1 | Rejected: 3"));
    assert!(human_stdout.contains("does not match XMP filter criteria"));

    let json_out = Command::new(bin)
        .arg(root)
        .args([
            "--min-rating",
            "4",
            "--require-label",
            "green",
            "--require-subject",
            "ALPINE",
            "--json",
        ])
        .output()
        .expect("run CLI --json with XMP filters");
    assert!(json_out.status.success());
    let json_stdout = String::from_utf8(json_out.stdout).expect("json stdout utf8");
    assert!(json_stdout.contains("\"kept\": 1"));
    assert!(json_stdout.contains("\"XmpFilterMismatch\""));

    // Originals remain byte-for-byte unmodified.
    for (name, original) in &fixtures {
        let after = fs::read(root.join(name)).expect("re-read fixture");
        assert_eq!(&after, original, "fixture {name} must not be modified");
    }
}

#[test]
fn scan_and_select_and_cli_report_duplicate_preview_groups_read_only() {
    let temp = TempTestDir::new("duplicate_groups");
    let root = temp.path();

    let shared_preview = synthetic_jpeg(b"shared_burst_preview_bytes");
    let other_preview = synthetic_jpeg(b"distinct_shot_preview_bytes");

    let mut raw_1 = vec![0x49, 0x49, 0x2A, 0x00, 0x08, 0x00];
    raw_1.extend_from_slice(&shared_preview);

    // Different RAW container header/size, identical embedded preview bytes.
    let mut raw_2 = vec![0x4D, 0x4D, 0x00, 0x2A, 0xFF, 0xEE, 0xDD, 0xCC, 0xBB, 0xAA];
    raw_2.extend_from_slice(&shared_preview);

    let mut raw_unique = vec![0x49, 0x49, 0x2A, 0x00];
    raw_unique.extend_from_slice(&other_preview);

    let no_preview_a = b"synthetic-raw-without-preview-a".to_vec();
    let no_preview_b = b"synthetic-raw-without-preview-b".to_vec();

    let fixtures: Vec<(&str, Vec<u8>)> = vec![
        ("burst_02.dng", raw_2),
        ("burst_01.CR3", raw_1),
        ("unique.dng", raw_unique),
        ("no_prev_a.dng", no_preview_a),
        ("no_prev_b.dng", no_preview_b),
    ];
    for (name, bytes) in &fixtures {
        fs::write(root.join(name), bytes).expect("write synthetic fixture");
    }

    let report = scan_and_select(root, &SelectionCriteria::default())
        .expect("scan_and_select with duplicate detection");

    // Report-only: all 5 valid RAW files are still Kept.
    assert_eq!(report.total_scanned, 5);
    assert_eq!(report.kept, 5);
    assert_eq!(report.rejected, 0);
    assert_eq!(report.duplicate_group_count, 1);
    assert_eq!(report.duplicate_groups.len(), 1);
    assert_eq!(report.duplicate_groups[0].preview_len, shared_preview.len());
    assert_eq!(
        report.duplicate_groups[0].paths,
        vec![root.join("burst_01.CR3"), root.join("burst_02.dng")]
    );

    let bin = env!("CARGO_BIN_EXE_zorya-photo");
    let human = Command::new(bin)
        .arg(root)
        .output()
        .expect("run CLI duplicate detection");
    assert!(human.status.success());
    let human_stdout = String::from_utf8(human.stdout).expect("human stdout utf8");
    assert!(human_stdout.contains("Duplicate groups: 1"));
    assert!(human_stdout.contains("Duplicate preview groups (1):"));
    assert!(human_stdout.contains("burst_01.CR3"));
    assert!(human_stdout.contains("burst_02.dng"));

    let json_out = Command::new(bin)
        .arg(root)
        .arg("--json")
        .output()
        .expect("run CLI --json duplicate detection");
    assert!(json_out.status.success());
    let json_stdout = String::from_utf8(json_out.stdout).expect("json stdout utf8");
    assert!(json_stdout.contains("\"duplicate_group_count\": 1"));
    assert!(json_stdout.contains("\"duplicate_groups\""));
    assert!(json_stdout.contains("\"preview_hash\""));

    // Originals remain byte-for-byte unmodified.
    for (name, original) in &fixtures {
        let after = fs::read(root.join(name)).expect("re-read fixture");
        assert_eq!(&after, original, "fixture {name} must not be modified");
    }
}

fn synthetic_valid_8x8_jpeg() -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0xFF, 0xD8]);
    out.extend_from_slice(&[
        0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00, 0x00, 0x01, 0x00,
        0x01, 0x00, 0x00,
    ]);
    out.extend_from_slice(&[0xFF, 0xDB, 0x00, 0x43, 0x00, 1_u8]);
    out.extend_from_slice(&[127_u8; 63]);
    out.extend_from_slice(&[
        0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x08, 0x00, 0x08, 0x01, 0x01, 0x11, 0x00,
    ]);
    out.extend_from_slice(&[
        0xFF, 0xC4, 0x00, 0x14, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ]);
    out.extend_from_slice(&[
        0xFF, 0xC4, 0x00, 0x15, 0x10, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
    ]);
    out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
    // Textured 8x8 block (DC=0, AC(0,1)=+1, EOB).
    out.extend_from_slice(&[0x2B, 0xFF, 0xD9]);
    out
}

#[test]
fn scan_and_select_computes_optional_focus_score_from_decoded_jpeg_preview() {
    let temp = TempTestDir::new("preview_luma_focus");
    let root = temp.path();

    let valid_jpeg = synthetic_valid_8x8_jpeg();
    let mut raw_with_valid_preview = vec![0x49, 0x49, 0x2A, 0x00];
    raw_with_valid_preview.extend_from_slice(&valid_jpeg);

    // Structurally framed SOI..EOI with invalid JPEG payload (cannot be decoded by zune-jpeg).
    let undecodable_jpeg = synthetic_jpeg(b"not_valid_huffman_scan_data");
    let mut raw_with_bad_preview = vec![0x4D, 0x4D, 0x00, 0x2A];
    raw_with_bad_preview.extend_from_slice(&undecodable_jpeg);

    let raw_no_preview = b"synthetic-raw-without-preview".to_vec();

    let fixtures: Vec<(&str, Vec<u8>)> = vec![
        ("valid_preview.CR3", raw_with_valid_preview),
        ("bad_preview.dng", raw_with_bad_preview),
        ("no_preview.dng", raw_no_preview),
    ];
    for (name, bytes) in &fixtures {
        fs::write(root.join(name), bytes).expect("write synthetic fixture");
    }

    let report = scan_and_select(root, &SelectionCriteria::default())
        .expect("scan_and_select should succeed");

    // Candidates with undecodable or missing previews are NEVER rejected for focus_score == None.
    assert_eq!(report.total_scanned, 3);
    assert_eq!(report.kept, 3);
    assert_eq!(report.rejected, 0);

    let by_name: HashMap<&str, _> = report
        .items
        .iter()
        .map(|item| (item.candidate.file_name.as_str(), &item.candidate))
        .collect();

    let valid_focus = by_name["valid_preview.CR3"]
        .focus_score
        .expect("valid synthetic JPEG preview should produce focus_score");
    assert_eq!(valid_focus.width, 8);
    assert_eq!(valid_focus.height, 8);
    assert!(valid_focus.score > 0.0);

    assert_eq!(by_name["bad_preview.dng"].focus_score, None);
    assert_eq!(by_name["no_preview.dng"].focus_score, None);

    let json = serde_json::to_string_pretty(&report).expect("serialize report");
    assert!(json.contains("\"focus_score\""));

    let bin = env!("CARGO_BIN_EXE_zorya-photo");
    let human = Command::new(bin)
        .arg(root)
        .output()
        .expect("run CLI preview focus");
    assert!(human.status.success());
    let stdout = String::from_utf8(human.stdout).expect("stdout utf8");
    assert!(stdout.contains("preview_focus:"));

    // Originals remain byte-for-byte unmodified.
    for (name, original) in &fixtures {
        let after = fs::read(root.join(name)).expect("re-read fixture");
        assert_eq!(&after, original, "fixture {name} must not be modified");
    }
}

#[test]
fn scan_and_select_scores_mwg_face_regions_with_sidecar_precedence() {
    let temp = TempTestDir::new("face_region_focus");
    let root = temp.path();

    let valid_jpeg = synthetic_valid_8x8_jpeg();
    let mut raw_with_sidecar_faces = vec![0x49, 0x49, 0x2A, 0x00];
    raw_with_sidecar_faces.extend_from_slice(&valid_jpeg);

    let sidecar_with_faces = br#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description xmp:Rating="5">
      <mwg-rs:Regions>
        <mwg-rs:RegionList>
          <rdf:Bag>
            <rdf:li mwg-rs:Type="Face" stArea:x="0.5" stArea:y="0.5" stArea:w="1.0" stArea:h="1.0"/>
          </rdf:Bag>
        </mwg-rs:RegionList>
      </mwg-rs:Regions>
    </rdf:Description>
  </rdf:RDF>
</x:xmpmeta>"#
        .to_vec();

    let mut raw_no_regions = vec![0x4D, 0x4D, 0x00, 0x2A];
    raw_no_regions.extend_from_slice(&valid_jpeg);

    let fixtures: Vec<(&str, Vec<u8>)> = vec![
        ("portrait.CR3", raw_with_sidecar_faces),
        ("portrait.xmp", sidecar_with_faces),
        ("landscape.dng", raw_no_regions),
    ];
    for (name, bytes) in &fixtures {
        fs::write(root.join(name), bytes).expect("write synthetic fixture");
    }

    let report = scan_and_select(root, &SelectionCriteria::default())
        .expect("scan_and_select should succeed");

    assert_eq!(report.total_scanned, 3);
    assert_eq!(report.kept, 2);
    assert_eq!(report.rejected, 1);

    let by_name: HashMap<&str, _> = report
        .items
        .iter()
        .map(|item| (item.candidate.file_name.as_str(), &item.candidate))
        .collect();

    let portrait = by_name["portrait.CR3"];
    let regions = portrait
        .face_regions
        .as_ref()
        .expect("portrait.CR3 should have face_regions from sidecar XMP");
    assert_eq!(regions.len(), 1);
    let face_scores = portrait
        .face_focus_scores
        .as_ref()
        .expect("portrait.CR3 should have face_focus_scores");
    assert_eq!(face_scores.len(), 1);
    assert!(face_scores[0].score > 0.0);

    let landscape = by_name["landscape.dng"];
    assert_eq!(landscape.face_regions, None);
    assert_eq!(landscape.face_focus_scores, None);

    let json = serde_json::to_string_pretty(&report).expect("serialize report");
    assert!(json.contains("\"face_regions\""));
    assert!(json.contains("\"face_focus_scores\""));

    let bin = env!("CARGO_BIN_EXE_zorya-photo");
    let human = Command::new(bin)
        .arg(root)
        .output()
        .expect("run CLI face region focus");
    assert!(human.status.success());
    let stdout = String::from_utf8(human.stdout).expect("stdout utf8");
    assert!(stdout.contains("faces: 1"));
    assert!(stdout.contains("face_focus: ["));

    // Originals remain byte-for-byte unmodified.
    for (name, original) in &fixtures {
        let after = fs::read(root.join(name)).expect("re-read fixture");
        assert_eq!(&after, original, "fixture {name} must not be modified");
    }
}

#[test]
fn cli_viewer_html_writes_self_contained_contact_sheet_without_mutating_sources() {
    let temp = TempTestDir::new("viewer_html");
    let source_dir = temp.path().join("source");
    let out_dir = temp.path().join("out");
    let viewer_path = out_dir.join("nested").join("contact_sheet.html");
    fs::create_dir_all(&source_dir).expect("create source dir");

    let valid_jpeg = synthetic_valid_8x8_jpeg();
    let mut raw_a = vec![0x49, 0x49, 0x2A, 0x00];
    raw_a.extend_from_slice(&valid_jpeg);
    let sidecar_a =
        br#"<x:xmpmeta><rdf:Description xmp:Rating="5" xmp:Label="Green"/></x:xmpmeta>"#.to_vec();

    let fixtures: Vec<(&str, Vec<u8>)> = vec![
        ("shot_01.CR3", raw_a),
        ("shot_01.xmp", sidecar_a),
        ("shot_02.dng", b"no-preview-dng".to_vec()),
    ];
    for (name, bytes) in &fixtures {
        fs::write(source_dir.join(name), bytes).expect("write synthetic fixture");
    }

    let bin = env!("CARGO_BIN_EXE_zorya-photo");
    let run = Command::new(bin)
        .arg(&source_dir)
        .arg("--export-previews")
        .arg(&out_dir)
        .arg("--viewer-html")
        .arg(&viewer_path)
        .output()
        .expect("run CLI with --viewer-html");
    assert!(run.status.success());
    assert!(viewer_path.is_file(), "viewer HTML file must be created");

    let html = fs::read_to_string(&viewer_path).expect("read viewer HTML");
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.contains("shot_01.CR3"));
    assert!(html.contains("<img src=\"shot_01_preview.jpg\""));
    assert!(html.contains("No preview"));
    assert!(html.contains("rating=5"));
    assert!(!html.contains("<script src"));

    for (name, original) in &fixtures {
        let after = fs::read(source_dir.join(name)).expect("re-read source fixture");
        assert_eq!(
            &after, original,
            "source fixture {name} must not be modified"
        );
    }
}

#[cfg(unix)]
#[test]
fn scan_and_select_ignores_symlinked_raw_and_sidecar_xmp_outside_root() {
    use std::os::unix::fs::symlink;

    let temp = TempTestDir::new("symlink_isolation");
    let root = temp.path().join("root");
    let outside = temp.path().join("outside");
    fs::create_dir_all(&root).expect("create root dir");
    fs::create_dir_all(&outside).expect("create outside dir");

    let outside_raw = outside.join("secret.dng");
    let outside_raw_bytes = synthetic_jpeg(b"outside-secret-preview");
    fs::write(&outside_raw, &outside_raw_bytes).expect("write outside raw");

    let outside_xmp = outside.join("secret.xmp");
    let outside_xmp_bytes =
        br#"<x:xmpmeta><rdf:Description xmp:Rating="5" xmp:Label="LeakedSecret"/></x:xmpmeta>"#;
    fs::write(&outside_xmp, outside_xmp_bytes).expect("write outside xmp");

    // Legitimate RAW inside root paired with a symlinked .xmp pointing outside.
    let valid_raw = root.join("safe.CR3");
    let valid_raw_bytes = b"synthetic-safe-raw-no-embedded-xmp".to_vec();
    fs::write(&valid_raw, &valid_raw_bytes).expect("write safe raw");
    symlink(&outside_xmp, root.join("safe.xmp")).expect("create sidecar symlink");

    // Symlinked RAW inside root pointing outside.
    symlink(&outside_raw, root.join("escaped.dng")).expect("create raw symlink");

    let report = scan_and_select(&root, &SelectionCriteria::default())
        .expect("scan_and_select should succeed safely");

    assert_eq!(report.total_scanned, 1);
    let safe_item = &report.items[0].candidate;
    assert_eq!(safe_item.file_name, "safe.CR3");
    assert_eq!(safe_item.sidecar_xmp, None);
    assert_eq!(safe_item.sidecar_xmp_summary, None);

    // Outside synthetic files remain untouched.
    assert_eq!(
        fs::read(&outside_raw).expect("read outside raw"),
        outside_raw_bytes
    );
    assert_eq!(
        fs::read(&outside_xmp).expect("read outside xmp"),
        outside_xmp_bytes
    );
    assert_eq!(
        fs::read(&valid_raw).expect("read valid raw"),
        valid_raw_bytes
    );
}
