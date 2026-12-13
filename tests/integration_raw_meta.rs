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
