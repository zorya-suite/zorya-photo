use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

static DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let seq = DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "zorya_photo_cli_test_{}_{}_{}",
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

fn cli_bin() -> &'static str {
    env!("CARGO_BIN_EXE_zorya-photo")
}

fn synthetic_raw_with_preview_and_xmp(rating: i8, label: &str) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(b"RAWHEAD\0\0\0\0");
    // Minimal embedded JPEG SOI..EOI
    buf.extend_from_slice(&[
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00,
    ]);
    buf.extend_from_slice(&[0xFF, 0xD9]);
    let xmp = format!(
        "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\
           <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
             <rdf:Description xmlns:xmp=\"http://ns.adobe.com/xap/1.0/\" xmp:Rating=\"{rating}\" xmp:Label=\"{label}\"/>\
           </rdf:RDF>\
         </x:xmpmeta>\
         <?xpacket end=\"w\"?>"
    );
    buf.extend_from_slice(xmp.as_bytes());
    buf
}

fn create_synthetic_photo_dir(root: &Path) {
    fs::write(
        root.join("zeta.cr3"),
        synthetic_raw_with_preview_and_xmp(5, "Green"),
    )
    .expect("write zeta.cr3");
    fs::write(
        root.join("alpha.dng"),
        synthetic_raw_with_preview_and_xmp(3, "Yellow"),
    )
    .expect("write alpha.dng");
    fs::write(root.join("note.txt"), b"synthetic non-raw notes").expect("write note.txt");
}

#[test]
fn cli_help_lists_key_flags() {
    let output = Command::new(cli_bin())
        .arg("--help")
        .output()
        .expect("run zorya-photo --help");

    assert!(output.status.success(), "--help must exit 0");
    let stdout = String::from_utf8_lossy(&output.stdout);
    for flag in [
        "--json",
        "--selection-csv",
        "--picks-list",
        "--min-focus-score",
        "Laplacian variance",
        "--favorites",
        "--sort",
        "--viewer-html",
        "--write-selection-xmp",
        "--overwrite-selection-xmp",
    ] {
        assert!(
            stdout.contains(flag),
            "--help output missing expected flag {flag}"
        );
    }
}

#[test]
fn cli_json_scan_and_sort_name_orders_candidates() {
    let dir = TempTestDir::new("json_sort");
    create_synthetic_photo_dir(dir.path());

    let output = Command::new(cli_bin())
        .arg(dir.path())
        .arg("--json")
        .arg("--sort")
        .arg("name")
        .output()
        .expect("run zorya-photo --json --sort name");

    assert!(output.status.success(), "--json --sort name must exit 0");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: Value = serde_json::from_str(&stdout).expect("stdout must be valid JSON");

    assert_eq!(parsed["total_scanned"], 3);
    assert_eq!(parsed["kept"], 2);
    assert_eq!(parsed["rejected"], 1);

    let items = parsed["items"].as_array().expect("items array");
    let names: Vec<&str> = items
        .iter()
        .map(|item| {
            item["candidate"]["file_name"]
                .as_str()
                .expect("file_name string")
        })
        .collect();
    assert_eq!(names, vec!["alpha.dng", "note.txt", "zeta.cr3"]);
}

#[test]
fn cli_selection_csv_writes_9_column_header_and_refuses_overwrite() {
    let dir = TempTestDir::new("csv");
    let photos = dir.path().join("photos");
    fs::create_dir_all(&photos).expect("create photos subdir");
    create_synthetic_photo_dir(&photos);

    let csv_path = dir.path().join("report.csv");
    let ok_out = Command::new(cli_bin())
        .arg(&photos)
        .arg("--selection-csv")
        .arg(&csv_path)
        .output()
        .expect("run --selection-csv");

    assert!(ok_out.status.success(), "--selection-csv must exit 0");
    let csv_text = fs::read_to_string(&csv_path).expect("read generated CSV");
    let first_line = csv_text.lines().next().expect("CSV header line");
    assert_eq!(
        first_line,
        "file_name,path,decision,rejection_reasons,rating,label,focus_score,exif_datetime_original,favorite"
    );

    // Refuses to overwrite an existing CSV and preserves its exact contents.
    let existing_csv = dir.path().join("existing.csv");
    let sentinel = b"do-not-overwrite-existing-csv\n";
    fs::write(&existing_csv, sentinel).expect("write existing CSV");

    let fail_out = Command::new(cli_bin())
        .arg(&photos)
        .arg("--selection-csv")
        .arg(&existing_csv)
        .output()
        .expect("run --selection-csv onto existing file");

    assert!(
        !fail_out.status.success(),
        "--selection-csv to existing file must exit non-zero"
    );
    assert_eq!(
        fs::read(&existing_csv).expect("read existing CSV"),
        sentinel
    );
}

#[test]
fn cli_favorites_overrides_reject_to_keep_and_viewer_html_shows_badge() {
    let dir = TempTestDir::new("favorites_viewer");
    let photos = dir.path().join("photos");
    fs::create_dir_all(&photos).expect("create photos subdir");
    create_synthetic_photo_dir(&photos);

    let fav_path = dir.path().join("favorites.txt");
    fs::write(&fav_path, "# favorite override\nnote.txt\n").expect("write favorites.txt");

    let viewer_path = dir.path().join("viewer.html");

    let output = Command::new(cli_bin())
        .arg(&photos)
        .arg("--favorites")
        .arg(&fav_path)
        .arg("--viewer-html")
        .arg(&viewer_path)
        .arg("--json")
        .output()
        .expect("run --favorites --viewer-html --json");

    assert!(output.status.success(), "CLI run must exit 0");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: Value = serde_json::from_str(&stdout).expect("parse JSON output");

    assert_eq!(parsed["total_scanned"], 3);
    assert_eq!(parsed["kept"], 3);
    assert_eq!(parsed["rejected"], 0);
    assert_eq!(parsed["favorites"]["favorites_entries"], 1);
    assert_eq!(parsed["favorites"]["favorites_matched"], 1);
    assert_eq!(parsed["favorites"]["favorites_unmatched"], 0);

    let items = parsed["items"].as_array().expect("items array");
    let note_item = items
        .iter()
        .find(|item| item["candidate"]["file_name"] == "note.txt")
        .expect("note.txt in items");
    assert_eq!(note_item["candidate"]["favorite"], true);
    assert_eq!(note_item["decision"], "Keep");
    assert_eq!(
        note_item["overridden_rejection_reasons"],
        serde_json::json!(["UnsupportedExtension"])
    );

    let html = fs::read_to_string(&viewer_path).expect("read generated viewer.html");
    assert!(html.contains("★ Favorito"));
    assert!(html.contains("Favorites: 1"));
}

#[test]
fn cli_overwrite_selection_xmp_without_write_flag_exits_nonzero() {
    let dir = TempTestDir::new("overwrite_without_write");
    create_synthetic_photo_dir(dir.path());

    let output = Command::new(cli_bin())
        .arg(dir.path())
        .arg("--overwrite-selection-xmp")
        .output()
        .expect("run --overwrite-selection-xmp alone");

    assert!(
        !output.status.success(),
        "--overwrite-selection-xmp without --write-selection-xmp must exit non-zero"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("--overwrite-selection-xmp requires --write-selection-xmp"));
    assert!(!dir.path().join("zeta.xmp").exists());
    assert!(!dir.path().join("alpha.xmp").exists());
}

// PT-BR: Gera um JPEG sintético 8x8 válido em tons de cinza (texturizado ou plano) para testes de foco.
// EN-GB: Generates a valid synthetic 8x8 grayscale JPEG (textured or flat) for focus threshold tests.
// AI-CTX: Mirrors synthetic_valid_8x8_jpeg in integration_raw_meta.rs with zero external fixtures.
fn synthetic_8x8_jpeg(textured: bool) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0xFF, 0xD8]);
    // APP0 JFIF header.
    out.extend_from_slice(&[
        0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00, 0x00, 0x01, 0x00,
        0x01, 0x00, 0x00,
    ]);
    // DQT: DC=1, AC=127 so AC(0,1)=+1 yields strong edge variance.
    out.extend_from_slice(&[0xFF, 0xDB, 0x00, 0x43, 0x00, 1_u8]);
    out.extend_from_slice(&[127_u8; 63]);
    // SOF0: 8x8, 1 component (grayscale).
    out.extend_from_slice(&[
        0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x08, 0x00, 0x08, 0x01, 0x01, 0x11, 0x00,
    ]);
    // DHT DC (1 symbol: len=0).
    out.extend_from_slice(&[
        0xFF, 0xC4, 0x00, 0x14, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ]);
    // DHT AC (1 symbol: len=1, sym=0x01 / EOB).
    out.extend_from_slice(&[
        0xFF, 0xC4, 0x00, 0x15, 0x10, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
    ]);
    // SOS header.
    out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
    if textured {
        // Textured 8x8 block (DC=0, AC(0,1)=+1, EOB).
        out.extend_from_slice(&[0x2B, 0xFF, 0xD9]);
    } else {
        // Flat 8x8 block (DC=0, EOB).
        out.extend_from_slice(&[0x00, 0xFF, 0xD9]);
    }
    out
}

#[test]
fn cli_min_focus_score_filters_candidates_in_json_and_csv_and_respects_favorites() {
    let dir = TempTestDir::new("min_focus_score");
    let photos = dir.path().join("photos");
    fs::create_dir_all(&photos).expect("create photos subdir");

    let mut sharp = vec![0x49, 0x49, 0x2A, 0x00];
    sharp.extend_from_slice(&synthetic_8x8_jpeg(true));
    let mut flat = vec![0x49, 0x49, 0x2A, 0x00];
    flat.extend_from_slice(&synthetic_8x8_jpeg(false));

    fs::write(photos.join("sharp.cr3"), &sharp).expect("write sharp.cr3");
    fs::write(photos.join("flat.cr3"), &flat).expect("write flat.cr3");
    fs::write(photos.join("no_preview.dng"), b"synthetic-no-preview")
        .expect("write no_preview.dng");

    let csv_path = dir.path().join("focus_report.csv");
    let output = Command::new(cli_bin())
        .arg(&photos)
        .arg("--min-focus-score")
        .arg("0.01")
        .arg("--selection-csv")
        .arg(&csv_path)
        .arg("--json")
        .output()
        .expect("run --min-focus-score --selection-csv --json");

    assert!(output.status.success(), "--min-focus-score must exit 0");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parsed: Value = serde_json::from_str(&stdout).expect("parse JSON output");

    assert_eq!(parsed["total_scanned"], 3);
    assert_eq!(parsed["kept"], 1);
    assert_eq!(parsed["rejected"], 2);
    assert_eq!(
        parsed["rejection_reason_counts"],
        serde_json::json!({ "BelowMinFocusScore": 2 })
    );

    let items = parsed["items"].as_array().expect("items array");
    let find_item = |name: &str| {
        items
            .iter()
            .find(|item| item["candidate"]["file_name"] == name)
            .expect("expected item")
    };
    assert_eq!(find_item("sharp.cr3")["decision"], "Keep");
    assert_eq!(
        find_item("flat.cr3")["decision"],
        serde_json::json!({ "Reject": ["BelowMinFocusScore"] })
    );
    assert_eq!(
        find_item("no_preview.dng")["decision"],
        serde_json::json!({ "Reject": ["BelowMinFocusScore"] })
    );

    let csv_text = fs::read_to_string(&csv_path).expect("read focus CSV");
    assert!(csv_text.contains("sharp.cr3,"));
    assert!(csv_text.contains("flat.cr3,"));
    assert!(csv_text.contains("BelowMinFocusScore"));

    // Favorites override BelowMinFocusScore to Keep while preserving the original reason.
    let fav_path = dir.path().join("fav.txt");
    fs::write(&fav_path, "flat.cr3\n").expect("write fav.txt");
    let fav_out = Command::new(cli_bin())
        .arg(&photos)
        .arg("--min-focus-score")
        .arg("0.01")
        .arg("--favorites")
        .arg(&fav_path)
        .arg("--json")
        .output()
        .expect("run --min-focus-score --favorites --json");
    assert!(fav_out.status.success(), "--favorites override must exit 0");
    let fav_parsed: Value =
        serde_json::from_str(&String::from_utf8_lossy(&fav_out.stdout)).expect("parse JSON");
    assert_eq!(fav_parsed["kept"], 2);
    assert_eq!(fav_parsed["rejected"], 1);
    assert_eq!(
        fav_parsed["rejection_reason_counts"],
        serde_json::json!({ "BelowMinFocusScore": 1 })
    );
    let fav_items = fav_parsed["items"].as_array().expect("items array");
    let flat_item = fav_items
        .iter()
        .find(|item| item["candidate"]["file_name"] == "flat.cr3")
        .expect("flat.cr3 item");
    assert_eq!(flat_item["decision"], "Keep");
    assert_eq!(
        flat_item["overridden_rejection_reasons"],
        serde_json::json!(["BelowMinFocusScore"])
    );
}

#[test]
fn cli_human_and_json_report_rejection_reason_counts_and_omit_when_none_rejected() {
    let dir = TempTestDir::new("rejection_counts_summary");
    let photos = dir.path().join("photos");
    fs::create_dir_all(&photos).expect("create photos subdir");

    let mut sharp = vec![0x49, 0x49, 0x2A, 0x00];
    sharp.extend_from_slice(&synthetic_8x8_jpeg(true));
    let mut flat = vec![0x49, 0x49, 0x2A, 0x00];
    flat.extend_from_slice(&synthetic_8x8_jpeg(false));

    fs::write(photos.join("sharp.cr3"), &sharp).expect("write sharp.cr3");
    fs::write(photos.join("flat.cr3"), &flat).expect("write flat.cr3");
    fs::write(photos.join("no_preview.dng"), b"synthetic-no-preview")
        .expect("write no_preview.dng");

    let with_rejects = Command::new(cli_bin())
        .arg(&photos)
        .arg("--min-focus-score")
        .arg("0.01")
        .output()
        .expect("run CLI with --min-focus-score");
    assert!(with_rejects.status.success());
    let human_rejects = String::from_utf8_lossy(&with_rejects.stdout);
    assert!(human_rejects.contains("Rejection reasons: BelowMinFocusScore: 2"));

    let all_kept_human = Command::new(cli_bin())
        .arg(&photos)
        .output()
        .expect("run CLI with default criteria");
    assert!(all_kept_human.status.success());
    let human_ok = String::from_utf8_lossy(&all_kept_human.stdout);
    assert!(!human_ok.contains("Rejection reasons:"));

    let all_kept_json = Command::new(cli_bin())
        .arg(&photos)
        .arg("--json")
        .output()
        .expect("run CLI --json with default criteria");
    assert!(all_kept_json.status.success());
    let json_ok = String::from_utf8_lossy(&all_kept_json.stdout);
    assert!(!json_ok.contains("\"rejection_reason_counts\""));
}

#[test]
fn cli_min_focus_score_rejects_invalid_values() {
    let dir = TempTestDir::new("min_focus_invalid");
    create_synthetic_photo_dir(dir.path());

    for bad in ["-1", "NaN"] {
        let output = Command::new(cli_bin())
            .arg(dir.path())
            .arg("--min-focus-score")
            .arg(bad)
            .output()
            .expect("run --min-focus-score with invalid value");

        assert!(
            !output.status.success(),
            "--min-focus-score {bad} must exit non-zero"
        );
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("minimum focus score"),
            "expected diagnostic error for {bad}, got: {stderr}"
        );
    }
}

// PT-BR: Teste de aceitação ponta a ponta do fluxo v0.1 por qualidade com fixtures sintéticos e verificação não destrutiva.
// EN-GB: End-to-end acceptance test of the v0.1 quality-based workflow using synthetic fixtures and non-destructive checks.
// AI-CTX: Verifies JSON report, rejection_reason_counts, CSV export, picks list, and unchanged source directory bytes.
#[test]
fn cli_v01_quality_workflow_end_to_end_non_destructive_outputs() {
    let root = TempTestDir::new("v01_e2e_workflow");
    let photos = root.path().join("photos");
    let out = root.path().join("out");
    fs::create_dir_all(&photos).expect("create photos dir");
    fs::create_dir_all(&out).expect("create out dir");

    let mut sharp_bytes = b"RAWHEAD\0\0\0\0".to_vec();
    sharp_bytes.extend_from_slice(&synthetic_8x8_jpeg(true));
    let mut blurry_bytes = b"RAWHEAD\0\0\0\0".to_vec();
    blurry_bytes.extend_from_slice(&synthetic_8x8_jpeg(false));

    let sharp_path = photos.join("sharp_hero.cr3");
    let blurry_path = photos.join("blurry_shot.cr3");
    let empty_path = photos.join("empty_frame.cr3");
    let notes_path = photos.join("notes.txt");

    fs::write(&sharp_path, &sharp_bytes).expect("write sharp_hero.cr3");
    fs::write(&blurry_path, &blurry_bytes).expect("write blurry_shot.cr3");
    fs::write(&empty_path, b"").expect("write empty_frame.cr3");
    fs::write(&notes_path, b"synthetic note").expect("write notes.txt");

    let snapshot = |dir: &Path| -> Vec<(String, Vec<u8>)> {
        let mut entries = fs::read_dir(dir)
            .expect("read photos dir")
            .map(|e| {
                let entry = e.expect("dir entry");
                let name = entry.file_name().to_string_lossy().into_owned();
                let bytes = fs::read(entry.path()).expect("read file bytes");
                (name, bytes)
            })
            .collect::<Vec<_>>();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries
    };
    let before = snapshot(&photos);

    let csv_path = out.join("selection.csv");
    let picks_path = out.join("picks.txt");
    let output = Command::new(cli_bin())
        .arg(&photos)
        .arg("--min-focus-score")
        .arg("0.01")
        .arg("--sort")
        .arg("focus")
        .arg("--selection-csv")
        .arg(&csv_path)
        .arg("--picks-list")
        .arg(&picks_path)
        .arg("--json")
        .output()
        .expect("run v0.1 quality workflow");

    assert!(
        output.status.success(),
        "workflow must exit 0, stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let parsed: Value =
        serde_json::from_slice(&output.stdout).expect("stdout must be valid JSON report");
    assert_eq!(parsed["total_scanned"], 4);
    assert_eq!(parsed["kept"], 1);
    assert_eq!(parsed["rejected"], 3);
    assert_eq!(parsed["rejection_reason_counts"]["BelowMinFocusScore"], 3);
    assert_eq!(parsed["rejection_reason_counts"]["EmptyFile"], 1);
    assert_eq!(parsed["rejection_reason_counts"]["UnsupportedExtension"], 1);
    assert_eq!(
        parsed["items"][0]["candidate"]["file_name"],
        "sharp_hero.cr3"
    );
    assert_eq!(parsed["items"][0]["decision"], "Keep");

    let csv = fs::read_to_string(&csv_path).expect("read selection.csv");
    let csv_lines: Vec<&str> = csv.lines().collect();
    assert_eq!(csv_lines.len(), 5, "CSV must have header + 4 rows");
    assert_eq!(
        csv_lines[0],
        "file_name,path,decision,rejection_reasons,rating,label,focus_score,exif_datetime_original,favorite"
    );
    assert!(
        csv_lines[1].starts_with("sharp_hero.cr3,"),
        "first CSV row should be sharp_hero.cr3: {}",
        csv_lines[1]
    );
    assert!(
        csv_lines[1].contains(",Keep,"),
        "first CSV row should be Keep: {}",
        csv_lines[1]
    );

    let picks = fs::read_to_string(&picks_path).expect("read picks.txt");
    assert_eq!(picks, format!("{}\n", sharp_path.display()));

    let after = snapshot(&photos);
    assert_eq!(
        after, before,
        "source photos directory must remain untouched"
    );
}

// PT-BR: Garante que --picks-list recuse sobrescrever arquivo existente e falhe com diretório pai ausente.
// EN-GB: Ensures --picks-list refuses to overwrite existing files and fails on missing parent directories.
// AI-CTX: Guards the non-destructive contract for plain-text picks output at the CLI boundary.
#[test]
fn cli_picks_list_refuses_overwrite_and_missing_parent() {
    let dir = TempTestDir::new("picks_safety");
    create_synthetic_photo_dir(dir.path());

    let existing = dir.path().join("existing_picks.txt");
    let sentinel = b"do-not-overwrite";
    fs::write(&existing, sentinel).expect("write existing picks file");

    let overwrite_out = Command::new(cli_bin())
        .arg(dir.path())
        .arg("--picks-list")
        .arg(&existing)
        .output()
        .expect("run --picks-list on existing file");
    assert!(
        !overwrite_out.status.success(),
        "--picks-list must refuse overwrite"
    );
    let overwrite_stderr = String::from_utf8_lossy(&overwrite_out.stderr);
    assert!(
        overwrite_stderr.contains("already exists"),
        "expected overwrite error, got: {overwrite_stderr}"
    );
    assert_eq!(fs::read(&existing).expect("read sentinel"), sentinel);

    let missing_parent = dir.path().join("does_not_exist").join("picks.txt");
    let missing_out = Command::new(cli_bin())
        .arg(dir.path())
        .arg("--picks-list")
        .arg(&missing_parent)
        .output()
        .expect("run --picks-list with missing parent");
    assert!(
        !missing_out.status.success(),
        "--picks-list must fail when parent directory is missing"
    );
    let missing_stderr = String::from_utf8_lossy(&missing_out.stderr);
    assert!(
        missing_stderr.contains("parent directory does not exist"),
        "expected missing parent error, got: {missing_stderr}"
    );
}

// PT-BR: Verifica mensagens de erro acionáveis para caminho inexistente, arquivo em vez de diretório e limites contraditórios.
// EN-GB: Verifies actionable error messages for missing path, file instead of directory, and contradictory byte bounds.
// AI-CTX: Ensures CLI exits non-zero with clear stderr diagnostics before scanning or writing outputs.
#[test]
fn cli_actionable_errors_for_invalid_paths_and_byte_bounds() {
    let dir = TempTestDir::new("actionable_errors");
    create_synthetic_photo_dir(dir.path());

    let missing_dir = dir.path().join("missing_photos");
    let missing_out = Command::new(cli_bin())
        .arg(&missing_dir)
        .output()
        .expect("run on missing path");
    assert!(!missing_out.status.success());
    let missing_stderr = String::from_utf8_lossy(&missing_out.stderr);
    assert!(
        missing_stderr.contains("target path does not exist"),
        "expected missing path error, got: {missing_stderr}"
    );

    let file_path = dir.path().join("note.txt");
    let file_out = Command::new(cli_bin())
        .arg(&file_path)
        .output()
        .expect("run on file path");
    assert!(!file_out.status.success());
    let file_stderr = String::from_utf8_lossy(&file_out.stderr);
    assert!(
        file_stderr.contains("target path is not a directory"),
        "expected not-a-directory error, got: {file_stderr}"
    );

    let bounds_out = Command::new(cli_bin())
        .arg(dir.path())
        .arg("--min-bytes")
        .arg("1000")
        .arg("--max-bytes")
        .arg("500")
        .output()
        .expect("run with contradictory byte bounds");
    assert!(!bounds_out.status.success());
    let bounds_stderr = String::from_utf8_lossy(&bounds_out.stderr);
    assert!(
        bounds_stderr.contains("--min-bytes (1000) cannot be greater than --max-bytes (500)"),
        "expected byte bounds error, got: {bounds_stderr}"
    );
}
