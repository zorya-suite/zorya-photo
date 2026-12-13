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
