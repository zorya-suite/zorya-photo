// PT-BR: Suíte ponta a ponta (E2E) determinística e 100% sintética para validação do Zorya Photo.
// EN-GB: Deterministic, 100% synthetic end-to-end (E2E) validation suite for Zorya Photo.
// AI-CTX: Zero real photos, zero external networks, zero secrets; covers Selection, Burst, Gallery/Delivery, Retouch, Lightroom AI, Layer 2, and AI Provider gates.

use serde_json::Value;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use zorya_photo::{
    analyze_layer1_frames, compute_photometric_stats, decode_bmp_24, decode_jpeg_to_luma,
    detect_burst_groups, dispatch_text_request, encode_bmp_24, evaluate_ai_suggestion_gate,
    evaluate_layer2_burst_landmarks, is_ai_provider_feature_enabled, is_layer2_ort_compiled,
    propose_develop_settings, request_ai_suggestion, run_single_photo_retouch, scan_and_select,
    sha256_hex, undo_retouch_output, AiProviderConfig, AiProviderError, AiSuggestionGateConfig,
    AiSuggestionGateStatus, AiTextProvider, ContentClassification, Layer1BurstConfig,
    Layer1FrameInput, Layer2AnalysisConfig, Layer2Error, ProviderMode, RejectionReason,
    ResolvedAuth, RetouchAdjustments, RetouchError, RetouchOptions, RetouchSuggestion,
    RetouchSuggestionProvider, RetouchSuggestionRequest, RgbImage, SelectionCriteria,
    SelectionDecision, SyntheticTextRequest, SyntheticTextResponse, SELECTIONS_SCHEMA_VERSION,
};

// PT-BR: Contador atômico para isolar diretórios temporários entre testes paralelos.
// EN-GB: Atomic counter isolating temporary directories across parallel test runs.
// AI-CTX: Ensures deterministic cleanup without cross-test path collisions.
static E2E_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempTestDir {
    path: PathBuf,
}

impl TempTestDir {
    fn new(label: &str) -> Self {
        let seq = E2E_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "zorya_photo_e2e_{label}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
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

// PT-BR: Gera um JPEG sintético 8x8 em tons de cinza (texturizado/nítido ou plano/desfocado).
// EN-GB: Generates a valid synthetic 8x8 grayscale JPEG (textured/sharp or flat/blurry).
// AI-CTX: Pure in-memory bitstream decodable by zune-jpeg; zero external image fixtures.
fn synthetic_8x8_jpeg(textured: bool) -> Vec<u8> {
    let mut out = Vec::new();
    // SOI
    out.extend_from_slice(&[0xFF, 0xD8]);
    // APP0 JFIF header
    out.extend_from_slice(&[
        0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00, 0x00, 0x01, 0x00,
        0x01, 0x00, 0x00,
    ]);
    // DQT: DC=1, AC=127 so AC(0,1)=+1 produces high Laplacian variance when textured.
    out.extend_from_slice(&[0xFF, 0xDB, 0x00, 0x43, 0x00, 1_u8]);
    out.extend_from_slice(&[127_u8; 63]);
    // SOF0: 8x8, 1 component (grayscale)
    out.extend_from_slice(&[
        0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x08, 0x00, 0x08, 0x01, 0x01, 0x11, 0x00,
    ]);
    // DHT DC (1 symbol: len=0)
    out.extend_from_slice(&[
        0xFF, 0xC4, 0x00, 0x14, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    ]);
    // DHT AC (1 symbol: len=1, sym=0x01 / EOB)
    out.extend_from_slice(&[
        0xFF, 0xC4, 0x00, 0x15, 0x10, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01,
    ]);
    // SOS header
    out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
    if textured {
        // Textured 8x8 block (DC=0, AC(0,1)=+1, EOB)
        out.extend_from_slice(&[0x2B, 0xFF, 0xD9]);
    } else {
        // Flat 8x8 block (DC=0, EOB) -> zero Laplacian variance (blurry/flat)
        out.extend_from_slice(&[0x00, 0xFF, 0xD9]);
    }
    assert!(
        decode_jpeg_to_luma(&out).is_some(),
        "synthetic_8x8_jpeg must always decode cleanly"
    );
    out
}

// PT-BR: Envolve um JPEG sintético com EXIF DateTimeOriginal, SubSecTimeOriginal opcional, GPS IFD, XMP e COM.
// EN-GB: Wraps a synthetic JPEG with EXIF DateTimeOriginal, optional SubSecTimeOriginal, GPS IFD, XMP, and COM segments.
// AI-CTX: Used to verify timestamp burst clustering and metadata stripping in Delivery export.
fn wrap_jpeg_with_exif_and_gps(
    base_jpeg: &[u8],
    datetime: &str,
    subsec: Option<&str>,
    gps_marker: &[u8],
) -> Vec<u8> {
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II");
    tiff.extend_from_slice(&42u16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes());

    // IFD0: 2 entries -> ExifIFDPointer (0x8769) + GPSInfoIFDPointer (0x8825)
    tiff.extend_from_slice(&2u16.to_le_bytes());
    let exif_ifd_offset = 8u32 + 2 + 24 + 4;
    tiff.extend_from_slice(&0x8769u16.to_le_bytes());
    tiff.extend_from_slice(&4u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&exif_ifd_offset.to_le_bytes());

    let mut dt_bytes = datetime.as_bytes().to_vec();
    dt_bytes.push(0);
    let subsec_bytes = subsec.map(|s| {
        let mut v = s.as_bytes().to_vec();
        v.push(0);
        v
    });
    let exif_entries_count: u16 = if subsec_bytes.is_some() { 2 } else { 1 };
    let exif_ifd_size = 2 + u32::from(exif_entries_count) * 12 + 4;
    let dt_offset = exif_ifd_offset + exif_ifd_size;
    let subsec_offset = dt_offset + dt_bytes.len() as u32;
    let gps_offset = subsec_offset + subsec_bytes.as_ref().map_or(0, |v| v.len() as u32);

    tiff.extend_from_slice(&0x8825u16.to_le_bytes());
    tiff.extend_from_slice(&4u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&gps_offset.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0

    // ExifIFD
    tiff.extend_from_slice(&exif_entries_count.to_le_bytes());
    tiff.extend_from_slice(&0x9003u16.to_le_bytes());
    tiff.extend_from_slice(&2u16.to_le_bytes());
    tiff.extend_from_slice(&(dt_bytes.len() as u32).to_le_bytes());
    tiff.extend_from_slice(&dt_offset.to_le_bytes());

    if let Some(ref sb) = subsec_bytes {
        tiff.extend_from_slice(&0x9291u16.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&(sb.len() as u32).to_le_bytes());
        tiff.extend_from_slice(&subsec_offset.to_le_bytes());
    }
    tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0

    tiff.extend_from_slice(&dt_bytes);
    if let Some(ref sb) = subsec_bytes {
        tiff.extend_from_slice(sb);
    }
    tiff.extend_from_slice(gps_marker);

    let mut exif_payload = b"Exif\0\0".to_vec();
    exif_payload.extend_from_slice(&tiff);

    let mut out = vec![0xFF, 0xD8];
    let push_seg = |buf: &mut Vec<u8>, marker: u8, payload: &[u8]| {
        let len = (payload.len() + 2) as u16;
        buf.push(0xFF);
        buf.push(marker);
        buf.extend_from_slice(&len.to_be_bytes());
        buf.extend_from_slice(payload);
    };
    push_seg(&mut out, 0xE1, &exif_payload);
    push_seg(
        &mut out,
        0xE1,
        b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta>SYNTH_XMP</x:xmpmeta>",
    );
    push_seg(&mut out, 0xFE, b"SYNTH_COM_MARKER");
    out.extend_from_slice(&base_jpeg[2..]);
    out
}

// PT-BR: Envolve um JPEG sintético e metadados XMP em um contêiner RAW sintético (CR3/DNG).
// EN-GB: Wraps a synthetic JPEG preview and XMP packet inside a synthetic RAW container (CR3/DNG).
// AI-CTX: Mimics embedded preview + XMP layout without any real camera RAW files.
fn wrap_synthetic_raw(jpeg: &[u8], rating: i8, label: &str) -> Vec<u8> {
    let mut buf = b"SYNTH_RAW_HEADER".to_vec();
    buf.extend_from_slice(jpeg);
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

// PT-BR: Gera um buffer RGB sintético e seu BMP 24-bit codificado com luminância base controlada.
// EN-GB: Generates a synthetic RGB buffer and its 24-bit BMP encoding with controlled base luminance.
// AI-CTX: Used for exposure variation checks and non-destructive Retouch validation.
fn synthetic_rgb_bmp(width: usize, height: usize, base_luma: u8) -> (RgbImage, Vec<u8>) {
    let mut pixels = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        for x in 0..width {
            let delta: i16 = if (x + y) % 2 == 0 { 6 } else { -6 };
            let r = (i16::from(base_luma) + delta).clamp(0, 255) as u8;
            let g = (i16::from(base_luma) + delta / 2).clamp(0, 255) as u8;
            let b = (i16::from(base_luma) - delta / 2).clamp(0, 255) as u8;
            pixels.extend_from_slice(&[r, g, b]);
        }
    }
    let img = RgbImage {
        width,
        height,
        pixels,
    };
    let bmp = encode_bmp_24(&img).expect("encode synthetic 24-bit BMP");
    (img, bmp)
}

// PT-BR: Gera uma cena sintética 32x32 em tons de cinza com nitidez e variação controláveis.
// EN-GB: Generates a structured 32x32 grayscale synthetic scene with controllable sharpness.
// AI-CTX: Used to verify Layer 1 perceptual hashing, histogram, and best-frame picking.
fn make_synthetic_luma_scene(
    width: usize,
    height: usize,
    variant: u8,
    blur_passes: usize,
) -> Vec<u8> {
    let mut buf = vec![0_u8; width * height];
    for y in 0..height {
        for x in 0..width {
            let val = match variant {
                0 => {
                    let grad =
                        (x as f64 / width as f64) * 140.0 + (y as f64 / height as f64) * 40.0;
                    let block = if x > width / 2 && y < height / 2 {
                        48.0
                    } else if x < width / 4 && y > height / 2 {
                        -24.0
                    } else {
                        0.0
                    };
                    let detail: f64 = if (x + y) % 2 == 0 { 14.0 } else { -14.0 };
                    (20.0 + grad + block + detail).clamp(0.0, 255.0) as u8
                }
                _ => {
                    let stripe: f64 = if (x / 4) % 2 == 0 { 225.0 } else { 30.0 };
                    let band: f64 = if y > height / 2 { -20.0 } else { 20.0 };
                    (stripe + band).clamp(0.0, 255.0) as u8
                }
            };
            buf[y * width + x] = val;
        }
    }
    for _ in 0..blur_passes {
        let prev = buf.clone();
        for y in 1..(height - 1) {
            for x in 1..(width - 1) {
                let sum = u16::from(prev[y * width + x])
                    + u16::from(prev[y * width + x - 1])
                    + u16::from(prev[y * width + x + 1])
                    + u16::from(prev[(y - 1) * width + x])
                    + u16::from(prev[(y + 1) * width + x]);
                buf[y * width + x] = (sum / 5) as u8;
            }
        }
    }
    buf
}

fn snapshot_dir_hashes(dir: &Path) -> BTreeMap<PathBuf, String> {
    let mut map = BTreeMap::new();
    for entry in fs::read_dir(dir).expect("read dir for hash snapshot") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.is_file() {
            let bytes = fs::read(&path).expect("read file for hash");
            map.insert(path, sha256_hex(&bytes));
        }
    }
    map
}

#[test]
fn e2e_selection_sharp_vs_blurry_and_exposure_variations() {
    let dir = TempTestDir::new("selection");
    let src = dir.path().join("src");
    let out = dir.path().join("out");
    fs::create_dir_all(&src).expect("create src");
    fs::create_dir_all(&out).expect("create out");

    let sharp_jpg = synthetic_8x8_jpeg(true);
    let blurry_jpg = synthetic_8x8_jpeg(false);
    let raw_sharp_1 = wrap_synthetic_raw(&sharp_jpg, 5, "Green");
    let raw_blurry = wrap_synthetic_raw(&blurry_jpg, 3, "Yellow");
    let raw_sharp_2 = wrap_synthetic_raw(&sharp_jpg, 4, "Blue");

    fs::write(src.join("01_sharp.cr3"), &raw_sharp_1).expect("write sharp cr3");
    fs::write(src.join("02_blurry.dng"), &raw_blurry).expect("write blurry dng");
    fs::write(src.join("03_raw_sharp.cr3"), &raw_sharp_2).expect("write sharp cr3 2");
    fs::write(src.join("04_notes.txt"), b"synthetic non-photo").expect("write notes");

    let before_hashes = snapshot_dir_hashes(&src);

    // Library-level deterministic selection check
    let criteria = SelectionCriteria {
        min_focus_score: Some(1.0),
        ..SelectionCriteria::default()
    };
    let report = scan_and_select(&src, &criteria).expect("scan_and_select succeeds");
    assert_eq!(report.total_scanned, 4);
    assert_eq!(report.kept, 2);
    assert_eq!(report.rejected, 2);

    let decisions: BTreeMap<&str, &SelectionDecision> = report
        .items
        .iter()
        .map(|i| (i.candidate.file_name.as_str(), &i.decision))
        .collect();
    assert_eq!(
        decisions.get("01_sharp.cr3"),
        Some(&&SelectionDecision::Keep)
    );
    assert_eq!(
        decisions.get("03_raw_sharp.cr3"),
        Some(&&SelectionDecision::Keep)
    );
    assert_eq!(
        decisions.get("02_blurry.dng"),
        Some(&&SelectionDecision::Reject(vec![
            RejectionReason::BelowMinFocusScore
        ]))
    );
    assert_eq!(
        decisions.get("04_notes.txt"),
        Some(&&SelectionDecision::Reject(vec![
            RejectionReason::UnsupportedExtension,
            RejectionReason::BelowMinFocusScore,
        ]))
    );

    // Deterministic CLI output check (run twice and compare JSON/CSV/picks)
    let csv_1 = out.join("sel_1.csv");
    let picks_1 = out.join("picks_1.txt");
    let html_1 = out.join("viewer_1.html");
    let run_1 = Command::new(cli_bin())
        .arg(&src)
        .args(["--min-focus-score", "1", "--sort", "focus", "--json"])
        .arg("--selection-csv")
        .arg(&csv_1)
        .arg("--picks-list")
        .arg(&picks_1)
        .arg("--viewer-html")
        .arg(&html_1)
        .output()
        .expect("run CLI selection pass 1");
    assert!(run_1.status.success(), "CLI selection pass 1 must succeed");

    let csv_2 = out.join("sel_2.csv");
    let picks_2 = out.join("picks_2.txt");
    let run_2 = Command::new(cli_bin())
        .arg(&src)
        .args(["--min-focus-score", "1", "--sort", "focus", "--json"])
        .arg("--selection-csv")
        .arg(&csv_2)
        .arg("--picks-list")
        .arg(&picks_2)
        .output()
        .expect("run CLI selection pass 2");
    assert!(run_2.status.success(), "CLI selection pass 2 must succeed");

    assert_eq!(
        run_1.stdout, run_2.stdout,
        "JSON output must be deterministic"
    );
    assert_eq!(
        fs::read_to_string(&csv_1).expect("read csv_1"),
        fs::read_to_string(&csv_2).expect("read csv_2"),
        "CSV output must be deterministic"
    );
    assert_eq!(
        fs::read_to_string(&picks_1).expect("read picks_1"),
        fs::read_to_string(&picks_2).expect("read picks_2"),
        "picks list must be deterministic"
    );
    assert!(html_1.exists(), "viewer HTML must be created");

    // Synthetic exposure variation checks (dark, mid, bright) via photometric stats
    let (dark_rgb, _) = synthetic_rgb_bmp(16, 16, 20);
    let (mid_rgb, _) = synthetic_rgb_bmp(16, 16, 118);
    let (bright_rgb, _) = synthetic_rgb_bmp(16, 16, 240);

    let dark_stats = compute_photometric_stats(&dark_rgb.pixels, 16, 16).expect("dark stats");
    let mid_stats = compute_photometric_stats(&mid_rgb.pixels, 16, 16).expect("mid stats");
    let bright_stats = compute_photometric_stats(&bright_rgb.pixels, 16, 16).expect("bright stats");
    assert!(dark_stats.mean_luma < 40.0);
    assert!((mid_stats.mean_luma - 118.0).abs() < 10.0);
    assert!(bright_stats.mean_luma > 220.0);

    let (dark_prop, _) = propose_develop_settings(&dark_stats);
    let (bright_prop, _) = propose_develop_settings(&bright_stats);
    assert!(dark_prop.exposure_2012 > 0.0);
    assert!(bright_prop.exposure_2012 < 0.0);

    assert_eq!(before_hashes, snapshot_dir_hashes(&src));
}

#[test]
fn e2e_burst_grouping_timestamps_similarity_and_best_pick() {
    let dir = TempTestDir::new("burst");
    let src = dir.path().join("src");
    let dry_copy_dir = dir.path().join("dry_copy");
    let exec_copy_dir = dir.path().join("exec_copy");
    let report_json = dir.path().join("layer1.json");
    fs::create_dir_all(&src).expect("create src");

    let sharp_base = synthetic_8x8_jpeg(true);

    let b1 = wrap_synthetic_raw(
        &wrap_jpeg_with_exif_and_gps(&sharp_base, "2026:12:20 12:00:00", Some("100"), b"GPS"),
        3,
        "Yellow",
    );
    let b2 = wrap_synthetic_raw(
        &wrap_jpeg_with_exif_and_gps(&sharp_base, "2026:12:20 12:00:00", Some("350"), b"GPS"),
        5,
        "Green",
    );
    let b3 = wrap_synthetic_raw(
        &wrap_jpeg_with_exif_and_gps(&sharp_base, "2026:12:20 12:00:00", Some("600"), b"GPS"),
        3,
        "Yellow",
    );
    let isolated = wrap_synthetic_raw(
        &wrap_jpeg_with_exif_and_gps(&sharp_base, "2026:12:20 12:00:12", Some("000"), b"GPS"),
        5,
        "Green",
    );

    fs::write(src.join("burst_01.cr3"), &b1).expect("write b1");
    fs::write(src.join("burst_02.cr3"), &b2).expect("write b2");
    fs::write(src.join("burst_03.cr3"), &b3).expect("write b3");
    fs::write(src.join("solo_04.cr3"), &isolated).expect("write solo");

    let before_hashes = snapshot_dir_hashes(&src);

    // v0.1 report-only burst grouping check
    let report = scan_and_select(&src, &SelectionCriteria::default()).expect("scan_and_select");
    let candidates: Vec<_> = report.items.iter().map(|i| i.candidate.clone()).collect();
    let v01_bursts = detect_burst_groups(&candidates);
    assert_eq!(v01_bursts.len(), 1);
    assert_eq!(v01_bursts[0].paths.len(), 3);

    // Layer 1 dry-run CLI check
    let dry_out = Command::new(cli_bin())
        .arg(&src)
        .args(["--layer1-burst-cull"])
        .arg("--layer1-copy-dir")
        .arg(&dry_copy_dir)
        .arg("--layer1-report-json")
        .arg(&report_json)
        .output()
        .expect("run layer1 dry-run");
    assert!(dry_out.status.success(), "layer1 dry-run must succeed");
    assert!(
        !dry_copy_dir.exists(),
        "dry-run must not create copy destination directory"
    );

    let parsed: Value = serde_json::from_str(&fs::read_to_string(&report_json).expect("read json"))
        .expect("parse layer1 report JSON");
    assert_eq!(parsed["config"]["dry_run"], Value::Bool(true));
    assert_eq!(parsed["ml_gate"]["enabled"], Value::Bool(false));
    assert_eq!(parsed["timestamp_cluster_count"], Value::from(2));
    assert_eq!(parsed["kept_count"], Value::from(2));

    // Layer 1 execute-copy CLI check
    let exec_out = Command::new(cli_bin())
        .arg(&src)
        .args(["--layer1-burst-cull", "--layer1-execute-copy"])
        .arg("--layer1-copy-dir")
        .arg(&exec_copy_dir)
        .output()
        .expect("run layer1 execute-copy");
    assert!(
        exec_out.status.success(),
        "layer1 execute-copy must succeed"
    );
    assert!(exec_copy_dir.join("solo_04.cr3").exists());
    let burst_copied = ["burst_01.cr3", "burst_02.cr3", "burst_03.cr3"]
        .iter()
        .filter(|name| exec_copy_dir.join(name).exists())
        .count();
    assert_eq!(
        burst_copied, 1,
        "exactly one best-pick frame must be copied from the 3-frame burst"
    );

    // Direct Layer 1 API check with 32x32 luma buffers (sharp vs blurred burst + distinct scene)
    let sharp_scene = make_synthetic_luma_scene(32, 32, 0, 0);
    let blurred_scene = make_synthetic_luma_scene(32, 32, 0, 3);
    let distinct_scene = make_synthetic_luma_scene(32, 32, 1, 0);

    let frames = vec![
        Layer1FrameInput::from_luma(
            PathBuf::from("shoot/f1.jpg"),
            1000,
            Some("2026:12:20 12:00:00.100"),
            None,
            &blurred_scene,
            32,
            32,
        ),
        Layer1FrameInput::from_luma(
            PathBuf::from("shoot/f2.jpg"),
            1000,
            Some("2026:12:20 12:00:00.250"),
            None,
            &sharp_scene,
            32,
            32,
        ),
        Layer1FrameInput::from_luma(
            PathBuf::from("shoot/f3.jpg"),
            1000,
            Some("2026:12:20 12:00:00.400"),
            None,
            &distinct_scene,
            32,
            32,
        ),
    ];
    let l1_report = analyze_layer1_frames(&frames, &Layer1BurstConfig::default())
        .expect("analyze_layer1_frames");
    assert_eq!(l1_report.timestamp_cluster_count, 1);
    assert_eq!(l1_report.group_count, 2);
    assert_eq!(l1_report.kept_count, 2);

    assert_eq!(before_hashes, snapshot_dir_hashes(&src));
}

#[test]
fn e2e_gallery_delivery_bridge_exif_stripping_and_contract() {
    let dir = TempTestDir::new("gallery_delivery");
    let src = dir.path().join("src");
    let dry_dir = dir.path().join("dry");
    let out_1 = dir.path().join("out_1");
    let out_2 = dir.path().join("out_2");
    fs::create_dir_all(&src).expect("create src");

    let sharp_base = synthetic_8x8_jpeg(true);
    let jpg_with_gps = wrap_jpeg_with_exif_and_gps(
        &sharp_base,
        "2026:12:20 14:15:16",
        None,
        b"GPS_SYNTH_E2E_SECRET",
    );
    let raw_with_gps = wrap_synthetic_raw(&jpg_with_gps, 5, "Green");

    fs::write(src.join("alpha.jpg"), &jpg_with_gps).expect("write alpha.jpg");
    fs::write(src.join("bravo.cr3"), &raw_with_gps).expect("write bravo.cr3");

    let before_hashes = snapshot_dir_hashes(&src);

    // Dry-run must not create delivery directory
    let dry_out = Command::new(cli_bin())
        .arg(&src)
        .args(["--delivery-dry-run"])
        .arg("--delivery-dir")
        .arg(&dry_dir)
        .output()
        .expect("run delivery dry-run");
    assert!(dry_out.status.success(), "delivery dry-run must succeed");
    assert!(!dry_dir.exists(), "dry-run must not create output dir");

    // Two identical runs must produce identical selections.json and stripped JPEGs
    for out_dir in [&out_1, &out_2] {
        let out = Command::new(cli_bin())
            .arg(&src)
            .args(["--delivery-title", "Synthetic E2E Gallery"])
            .arg("--delivery-dir")
            .arg(out_dir)
            .output()
            .expect("run delivery export");
        assert!(out.status.success(), "delivery export must succeed");
    }

    let sel_1 = fs::read_to_string(out_1.join("selections.json")).expect("read selections_1");
    let sel_2 = fs::read_to_string(out_2.join("selections.json")).expect("read selections_2");
    assert_eq!(sel_1, sel_2, "selections.json must be deterministic");

    let manifest: Value = serde_json::from_str(&sel_1).expect("parse selections.json");
    assert_eq!(
        manifest["schema_version"],
        Value::String(String::from(SELECTIONS_SCHEMA_VERSION))
    );
    let items = manifest["items"].as_array().expect("items array");
    assert_eq!(items.len(), 2);

    for item in items {
        let rel = item["relative_path"].as_str().expect("relative_path");
        let exported_path = out_1.join(rel);
        let bytes = fs::read(&exported_path).expect("read exported jpg");
        assert!(
            !bytes.windows(20).any(|w| w == b"GPS_SYNTH_E2E_SECRET"),
            "GPS payload must be stripped from exported JPEG"
        );
        assert!(
            !bytes.windows(6).any(|w| w == b"Exif\0\0"),
            "EXIF segment must be stripped"
        );
        assert!(
            !bytes.windows(9).any(|w| w == b"x:xmpmeta"),
            "XMP segment must be stripped"
        );
        assert!(
            !bytes.windows(16).any(|w| w == b"SYNTH_COM_MARKER"),
            "COM segment must be stripped"
        );
        assert!(
            decode_jpeg_to_luma(&bytes).is_some(),
            "stripped JPEG must still decode cleanly"
        );
    }

    let html = fs::read_to_string(out_1.join("index.html")).expect("read index.html");
    assert!(html.contains("Synthetic E2E Gallery"));
    assert!(html.contains(SELECTIONS_SCHEMA_VERSION));

    assert_eq!(before_hashes, snapshot_dir_hashes(&src));
}

struct MockRetouchAiProvider;

impl RetouchSuggestionProvider for MockRetouchAiProvider {
    fn provider_id(&self) -> &str {
        "synthetic-mock-retouch-provider"
    }

    fn suggest(
        &self,
        _request: &RetouchSuggestionRequest,
    ) -> Result<RetouchSuggestion, RetouchError> {
        Ok(RetouchSuggestion {
            provider_id: String::from("synthetic-mock-retouch-provider"),
            proposed_adjustments: RetouchAdjustments::default(),
            was_clamped: false,
            advisory_only: true,
            rationale: String::from("synthetic"),
        })
    }
}

#[test]
fn e2e_retouch_non_destructive_handoff_undo_and_gates_off() {
    let dir = TempTestDir::new("retouch");
    let src_dir = dir.path().join("src");
    let out_dir = dir.path().join("retouch_out");
    fs::create_dir_all(&src_dir).expect("create src");

    let (bmp_rgb, bmp_bytes) = synthetic_rgb_bmp(12, 10, 120);
    let bmp_path = src_dir.join("synth_frame.bmp");
    fs::write(&bmp_path, &bmp_bytes).expect("write synth_frame.bmp");
    let orig_sha = sha256_hex(&bmp_bytes);

    // Dry-run default writes nothing
    let dry_opts = RetouchOptions {
        adjustments: RetouchAdjustments {
            exposure_ev: 5.0, // extreme -> clamped safely
            ..Default::default()
        },
        output_dir: None,
        selection_id: Some(String::from("sel-001")),
        ..Default::default()
    };
    let dry_report = run_single_photo_retouch(&bmp_path, &dry_opts).expect("dry-run retouch");
    assert!(dry_report.dry_run);
    assert!(dry_report.recipe.was_clamped);
    assert!(!out_dir.exists());

    // Live output writes BMP copy + recipe JSON without modifying source
    let live_opts = RetouchOptions {
        adjustments: RetouchAdjustments {
            exposure_ev: 0.35,
            temperature_shift: 0.1,
            tint_shift: -0.05,
            saturation_delta: 0.1,
            sharpen_amount: 0.2,
        },
        output_dir: Some(out_dir.clone()),
        selection_id: Some(String::from("sel-001")),
        ..Default::default()
    };
    let live_report = run_single_photo_retouch(&bmp_path, &live_opts).expect("live retouch");
    assert!(!live_report.dry_run);
    assert!(live_report.original_file_untouched);
    assert_eq!(live_report.source_sha256, orig_sha);
    assert_eq!(live_report.before_after.before.width, bmp_rgb.width);
    assert_eq!(live_report.before_after.before.height, bmp_rgb.height);

    let out_bmp_path = out_dir.join(
        live_report
            .output_copy_filename
            .as_ref()
            .expect("out bmp filename"),
    );
    let out_bmp =
        decode_bmp_24(&fs::read(&out_bmp_path).expect("read out bmp")).expect("decode output BMP");
    assert_eq!(out_bmp.width, bmp_rgb.width);
    assert_eq!(out_bmp.height, bmp_rgb.height);

    let recipe_path = out_dir.join(
        live_report
            .recipe_filename
            .as_ref()
            .expect("recipe filename"),
    );
    let recipe_val: Value =
        serde_json::from_str(&fs::read_to_string(&recipe_path).expect("read recipe"))
            .expect("parse recipe JSON");
    assert_eq!(
        recipe_val["selections_schema_version"],
        Value::String(String::from(SELECTIONS_SCHEMA_VERSION))
    );
    assert_eq!(
        recipe_val["selection_id"],
        Value::String(String::from("sel-001"))
    );

    // Undo verifies original SHA-256 and removes output copy
    let undo_report = undo_retouch_output(&recipe_path, &bmp_path).expect("undo retouch");
    assert!(undo_report.reverted);
    assert!(undo_report.copy_removed);
    assert!(!out_bmp_path.exists());
    assert_eq!(
        sha256_hex(&fs::read(&bmp_path).expect("re-read src")),
        orig_sha
    );

    // Retouch AI suggestion gate is OFF by default
    let gate_summary = evaluate_ai_suggestion_gate(&AiSuggestionGateConfig::default(), |_| None);
    assert!(!gate_summary.enabled);
    assert_eq!(
        gate_summary.status,
        AiSuggestionGateStatus::DisabledByDefault
    );
    #[cfg(not(feature = "retouch-ai-suggestions"))]
    assert!(!gate_summary.feature_compiled);
    #[cfg(feature = "retouch-ai-suggestions")]
    assert!(gate_summary.feature_compiled);

    let stats = compute_photometric_stats(&bmp_rgb.pixels, bmp_rgb.width, bmp_rgb.height)
        .expect("photometric stats");
    let req = RetouchSuggestionRequest {
        source_filename: String::from("synth_frame.bmp"),
        photometric_stats: stats,
    };
    let ai_default_res = request_ai_suggestion(
        &AiSuggestionGateConfig::default(),
        &MockRetouchAiProvider,
        &req,
        |_| None,
    );
    assert!(matches!(ai_default_res, Ok(None)));

    #[cfg(not(feature = "retouch-ai-suggestions"))]
    {
        let opt_in_cfg = AiSuggestionGateConfig {
            enabled: true,
            ..Default::default()
        };
        let ai_opt_in_res =
            request_ai_suggestion(&opt_in_cfg, &MockRetouchAiProvider, &req, |_| None);
        assert!(matches!(
            ai_opt_in_res,
            Err(RetouchError::AiFeatureGateDisabled)
        ));
    }

    // Layer 2 gate is OFF by default
    let l2_cfg = Layer2AnalysisConfig::default();
    assert!(!l2_cfg.enabled);
    assert!(l2_cfg.dry_run);
    assert!(matches!(
        evaluate_layer2_burst_landmarks("b0", &[], &l2_cfg),
        Err(Layer2Error::GateDisabled)
    ));

    #[cfg(not(feature = "layer2-ort"))]
    {
        assert!(!is_layer2_ort_compiled());
        let l2_cli = Command::new(cli_bin())
            .arg(&src_dir)
            .arg("--layer2-simulate")
            .output()
            .expect("run disabled layer2 flag");
        assert!(!l2_cli.status.success());
    }
    #[cfg(feature = "layer2-ort")]
    {
        assert!(is_layer2_ort_compiled());
        let l2_cli = Command::new(cli_bin())
            .arg(&src_dir)
            .args(["--layer2-simulate", "--layer2-synthetic-calibration"])
            .output()
            .expect("run layer2 synthetic calibration");
        assert!(l2_cli.status.success());
    }
}

struct MockAiTextProvider;

impl AiTextProvider for MockAiTextProvider {
    fn provider_id(&self) -> &str {
        "synthetic-mock-ai-provider"
    }

    fn complete(
        &self,
        _request: &SyntheticTextRequest,
        _resolved_auth: &ResolvedAuth,
    ) -> Result<SyntheticTextResponse, AiProviderError> {
        unreachable!("disabled or missing-auth gate must never invoke provider::complete")
    }
}

#[test]
fn e2e_pluggable_ai_provider_disabled_by_default_and_fail_closed() {
    const CANARY: &str = "ZORYA_E2E_CANARY_SECRET_DO_NOT_LEAK";
    let default_cfg = AiProviderConfig::default();
    assert!(!default_cfg.enabled);

    let req = SyntheticTextRequest {
        request_id: String::from("e2e-req-1"),
        prompt: String::from("synthetic prompt"),
        max_tokens: 16,
        content_class: ContentClassification::Synthetic,
        batch_id: None,
    };

    let enabled_cfg = AiProviderConfig {
        enabled: true,
        mode: ProviderMode::OpenAiCompatibleRemote,
        endpoint_url: String::from("https://api.example.invalid/v1"),
        model_id: String::from("synthetic/model"),
        api_key_env_var: Some(String::from("ZORYA_E2E_UNSET_API_KEY")),
        records_inputs_outputs: false,
    };

    #[cfg(not(feature = "ai-provider"))]
    {
        assert!(!is_ai_provider_feature_enabled());
        let err = dispatch_text_request(&enabled_cfg, &MockAiTextProvider, &req, None, |_| {
            Some(String::from(CANARY))
        })
        .expect_err("feature gate off must fail closed");
        assert_eq!(err, AiProviderError::FeatureGateDisabled);
        assert!(!format!("{err} {err:?}").contains(CANARY));
    }

    #[cfg(feature = "ai-provider")]
    {
        assert!(is_ai_provider_feature_enabled());
        let err_default =
            dispatch_text_request(&default_cfg, &MockAiTextProvider, &req, None, |_| {
                Some(String::from(CANARY))
            })
            .expect_err("runtime gate off by default must fail closed");
        assert_eq!(err_default, AiProviderError::RuntimeDisabled);

        let err_missing =
            dispatch_text_request(&enabled_cfg, &MockAiTextProvider, &req, None, |_| None)
                .expect_err("missing API key env var must fail closed");
        assert_eq!(
            err_missing,
            AiProviderError::MissingAuth {
                env_var_name: String::from("ZORYA_E2E_UNSET_API_KEY")
            }
        );
    }
}

#[test]
fn e2e_full_chained_pipeline_selection_burst_gallery_lightroom_retouch() {
    let dir = TempTestDir::new("full_pipeline");
    let src = dir.path().join("shoot");
    let delivery_dir = dir.path().join("delivery");
    let l1_copy_dir = dir.path().join("l1_kept");
    let l1_report = dir.path().join("l1_report.json");
    let lr_report = dir.path().join("lr_report.json");
    let retouch_out = dir.path().join("retouch_out");
    let retouch_report = dir.path().join("retouch_report.json");
    let picks_path = dir.path().join("picks.txt");
    let csv_path = dir.path().join("selection.csv");
    fs::create_dir_all(&src).expect("create shoot dir");

    let sharp = synthetic_8x8_jpeg(true);
    let blurry = synthetic_8x8_jpeg(false);
    let f1 = wrap_jpeg_with_exif_and_gps(&blurry, "2026:12:20 15:00:00", Some("100"), b"GPS_1");
    let f2 = wrap_jpeg_with_exif_and_gps(&sharp, "2026:12:20 15:00:00", Some("300"), b"GPS_2");
    let f3 = wrap_synthetic_raw(
        &wrap_jpeg_with_exif_and_gps(&sharp, "2026:12:20 15:00:10", Some("000"), b"GPS_3"),
        5,
        "Green",
    );

    fs::write(src.join("frame_01_blur.jpg"), &f1).expect("write f1");
    fs::write(src.join("frame_02_sharp.jpg"), &f2).expect("write f2");
    fs::write(src.join("frame_03_raw.cr3"), &f3).expect("write f3");

    let before_hashes = snapshot_dir_hashes(&src);

    // 1. Selection + Delivery bridge
    let sel_del = Command::new(cli_bin())
        .arg(&src)
        .args(["--sort", "focus", "--json"])
        .arg("--picks-list")
        .arg(&picks_path)
        .arg("--selection-csv")
        .arg(&csv_path)
        .arg("--delivery-dir")
        .arg(&delivery_dir)
        .output()
        .expect("run selection + delivery");
    assert!(
        sel_del.status.success(),
        "selection + delivery must succeed"
    );

    // 2. Layer 1 burst cull
    let l1 = Command::new(cli_bin())
        .arg(&src)
        .args(["--layer1-burst-cull", "--layer1-execute-copy"])
        .arg("--layer1-copy-dir")
        .arg(&l1_copy_dir)
        .arg("--layer1-report-json")
        .arg(&l1_report)
        .output()
        .expect("run layer1 burst cull");
    assert!(l1.status.success(), "layer1 burst cull must succeed");
    assert!(l1_report.exists());

    // 3. Lightroom AI dry-run
    let lr = Command::new(cli_bin())
        .arg(&src)
        .arg("--lightroom-ai")
        .arg("--lightroom-ai-report-json")
        .arg(&lr_report)
        .output()
        .expect("run lightroom ai");
    assert!(lr.status.success(), "lightroom ai must succeed");
    let lr_val: Value =
        serde_json::from_str(&fs::read_to_string(&lr_report).expect("read lr report"))
            .expect("parse lr report");
    assert_eq!(lr_val["dry_run"], Value::Bool(true));
    assert_eq!(lr_val["original_files_untouched"], Value::Bool(true));
    assert_eq!(lr_val["analyzed"], Value::from(3));

    // 4. Handoff from selections.json -> Retouch -> Undo
    let selections_val: Value = serde_json::from_str(
        &fs::read_to_string(delivery_dir.join("selections.json")).expect("read selections.json"),
    )
    .expect("parse selections.json");
    let first_item = &selections_val["items"][0];
    let item_id = first_item["id"].as_str().expect("item id");
    let item_rel = first_item["relative_path"].as_str().expect("relative_path");
    let delivered_photo = delivery_dir.join(item_rel);

    let ret = Command::new(cli_bin())
        .arg(&delivered_photo)
        .args(["--retouch", "--retouch-exposure", "0.25"])
        .arg("--retouch-output-dir")
        .arg(&retouch_out)
        .arg("--retouch-selection-id")
        .arg(item_id)
        .arg("--retouch-report-json")
        .arg(&retouch_report)
        .output()
        .expect("run retouch on delivered photo");
    assert!(ret.status.success(), "retouch CLI must succeed");

    let ret_val: Value =
        serde_json::from_str(&fs::read_to_string(&retouch_report).expect("read retouch report"))
            .expect("parse retouch report");
    let out_bmp = retouch_out.join(
        ret_val["output_copy_filename"]
            .as_str()
            .expect("output_copy_filename"),
    );
    let recipe_json = retouch_out.join(
        ret_val["recipe_filename"]
            .as_str()
            .expect("recipe_filename"),
    );
    let decoded = decode_bmp_24(&fs::read(&out_bmp).expect("read retouched bmp"))
        .expect("retouched bmp must decode");
    assert_eq!((decoded.width, decoded.height), (8, 8));

    let undo = Command::new(cli_bin())
        .arg(&delivered_photo)
        .arg("--retouch-undo")
        .arg(&recipe_json)
        .output()
        .expect("run retouch undo");
    assert!(undo.status.success(), "retouch undo must succeed");
    assert!(!out_bmp.exists(), "undo must remove retouched copy");

    // 5. All original shoot files remain 100% byte-for-byte untouched
    assert_eq!(before_hashes, snapshot_dir_hashes(&src));
}
