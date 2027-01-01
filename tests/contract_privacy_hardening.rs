// PT-BR: Testes automatizados do Incremento 5: contrato de handoff de seleções (`zorya.selections.v1`),
// invariante de privacidade (remoção de EXIF/GPS/seriais/autor), gate de IA desligado por padrão e auditoria estática de segredos.
// EN-GB: Automated Increment 5 tests: selection handoff contract (`zorya.selections.v1`),
// privacy invariant (EXIF/GPS/serial/author stripping), default-off AI gates, and static secret audit.
// AI-CTX: Strictly offline with synthetic fixtures only; zero real photos, zero network, zero credentials.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use zorya_photo::{
    decode_jpeg_to_luma, dispatch_text_request, evaluate_ai_suggestion_gate,
    extract_exif_datetime_original_from_jpeg, parse_selections_json, render_selections_json,
    request_ai_suggestion, run_delivery_export, strip_jpeg_metadata, validate_env_var_name,
    validate_local_endpoint_url, validate_selections_manifest, verify_selection_item_checksum,
    AiProviderConfig, AiProviderError, AiProviderKind, AiSuggestionGateConfig,
    AiSuggestionGateStatus, AiTextProvider, ContentClassification, CredentialSource,
    DeliveryOptions, EmbeddedJpegPreviewInfo, EvaluatedPhoto, PhotoCandidate, PhotometricStats,
    ResolvedAuth, RetouchAdjustments, RetouchError, RetouchSuggestion, RetouchSuggestionProvider,
    RetouchSuggestionRequest, SelectionDecision, SelectionReport, SelectionsValidationError,
    SyntheticTextRequest, SyntheticTextResponse, SELECTIONS_SCHEMA_VERSION,
};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("zorya_inc5_{label}_{}_{nanos}", std::process::id()));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// PT-BR: JPEG sintético mínimo 8x8 em escala de cinza válido para decodificação offline.
// EN-GB: Minimal valid 8x8 baseline grayscale JPEG for offline decoding.
// AI-CTX: Synthetic fixture bytes only; no real photograph data.
fn minimal_8x8_jpeg() -> Vec<u8> {
    vec![
        0xFF, 0xD8, 0xFF, 0xDB, 0x00, 0x43, 0x00, 0x08, 0x06, 0x06, 0x07, 0x06, 0x05, 0x08, 0x07,
        0x07, 0x07, 0x09, 0x09, 0x08, 0x0A, 0x0C, 0x14, 0x0D, 0x0C, 0x0B, 0x0B, 0x0C, 0x19, 0x12,
        0x13, 0x0F, 0x14, 0x1D, 0x1A, 0x1F, 0x1E, 0x1D, 0x1A, 0x1C, 0x1C, 0x20, 0x24, 0x2E, 0x27,
        0x20, 0x22, 0x2C, 0x23, 0x1C, 0x1C, 0x28, 0x37, 0x29, 0x2C, 0x30, 0x31, 0x34, 0x34, 0x34,
        0x1F, 0x27, 0x39, 0x3D, 0x38, 0x32, 0x3C, 0x2E, 0x33, 0x34, 0x32, 0xFF, 0xC0, 0x00, 0x0B,
        0x08, 0x00, 0x08, 0x00, 0x08, 0x01, 0x01, 0x11, 0x00, 0xFF, 0xC4, 0x00, 0x1F, 0x00, 0x00,
        0x01, 0x05, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0xFF, 0xC4, 0x00,
        0xB5, 0x10, 0x00, 0x02, 0x01, 0x03, 0x03, 0x02, 0x04, 0x03, 0x05, 0x05, 0x04, 0x04, 0x00,
        0x00, 0x01, 0x7D, 0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06,
        0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1,
        0xC1, 0x15, 0x52, 0xD1, 0xF0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0A, 0x16, 0x17, 0x18,
        0x19, 0x1A, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A,
        0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59,
        0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78,
        0x79, 0x7A, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96,
        0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3,
        0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9,
        0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE1, 0xE2, 0xE3, 0xE4, 0xE5,
        0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA,
        0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0xFB, 0xD5, 0x00, 0x00, 0x00,
        0x00, 0xFF, 0xD9,
    ]
}

fn build_jpeg_segment(marker: u8, payload: &[u8]) -> Vec<u8> {
    let len = u16::try_from(payload.len() + 2).expect("segment length fits u16");
    let mut seg = Vec::with_capacity(2 + len as usize);
    seg.push(0xFF);
    seg.push(marker);
    seg.extend_from_slice(&len.to_be_bytes());
    seg.extend_from_slice(payload);
    seg
}

// PT-BR: Constrói payload EXIF sintético com DateTimeOriginal, GPS, número de série de câmera/lente, autor e MakerNote.
// EN-GB: Builds a synthetic EXIF payload containing DateTimeOriginal, GPS, camera/lens serial numbers, author, and MakerNote.
// AI-CTX: Used to verify that zero sensitive EXIF/GPS/serial/author bytes survive delivery stripping.
fn synthetic_sensitive_exif_payload() -> Vec<u8> {
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II");
    tiff.extend_from_slice(&42u16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes());

    // IFD0 with ExifIFD (0x8769) and GPSInfoIFD (0x8825)
    tiff.extend_from_slice(&2u16.to_le_bytes());
    let exif_ifd_offset = 8u32 + 2 + 24 + 4;
    tiff.extend_from_slice(&0x8769u16.to_le_bytes());
    tiff.extend_from_slice(&4u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&exif_ifd_offset.to_le_bytes());

    let sensitive_blob_offset = exif_ifd_offset + 2 + 12 + 4 + 20;
    tiff.extend_from_slice(&0x8825u16.to_le_bytes());
    tiff.extend_from_slice(&4u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&sensitive_blob_offset.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes());

    // ExifIFD with DateTimeOriginal (0x9003)
    let dt_offset = exif_ifd_offset + 2 + 12 + 4;
    tiff.extend_from_slice(&1u16.to_le_bytes());
    tiff.extend_from_slice(&0x9003u16.to_le_bytes());
    tiff.extend_from_slice(&2u16.to_le_bytes());
    tiff.extend_from_slice(&20u32.to_le_bytes());
    tiff.extend_from_slice(&dt_offset.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes());

    let mut dt_bytes = b"2026:12:21 15:30:00".to_vec();
    dt_bytes.push(0);
    dt_bytes.resize(20, 0);
    tiff.extend_from_slice(&dt_bytes);

    // Synthetic sensitive metadata canaries inside APP1 EXIF block
    tiff.extend_from_slice(b"GPS_SYNTH_23.5505S_46.6333W\0");
    tiff.extend_from_slice(b"CAM_SERIAL_SYNTH_99887766\0");
    tiff.extend_from_slice(b"LENS_SERIAL_SYNTH_55443322\0");
    tiff.extend_from_slice(b"AUTHOR_SYNTH_PHOTOGRAPHER\0");
    tiff.extend_from_slice(b"MAKERNOTE_SYNTH_BODY_ID\0");

    let mut payload = b"Exif\0\0".to_vec();
    payload.extend_from_slice(&tiff);
    payload
}

fn synthetic_jpeg_with_all_sensitive_segments() -> Vec<u8> {
    let base = minimal_8x8_jpeg();
    let mut out = vec![0xFF, 0xD8];
    // APP0 (JFIF) — must be preserved
    out.extend_from_slice(&build_jpeg_segment(
        0xE0,
        b"JFIF\0\x01\x01\x00\x00\x01\x00\x01\x00\x00",
    ));
    // APP1 EXIF (GPS + serials + author + MakerNote + DateTimeOriginal) — must be stripped
    out.extend_from_slice(&build_jpeg_segment(
        0xE1,
        &synthetic_sensitive_exif_payload(),
    ));
    // APP1 XMP — must be stripped
    out.extend_from_slice(&build_jpeg_segment(
        0xE1,
        b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta>SYNTH_XMP_AUTHOR_SECRET</x:xmpmeta>",
    ));
    // Second APP1 ExtendedXMP — must be stripped
    out.extend_from_slice(&build_jpeg_segment(
        0xE1,
        b"http://ns.adobe.com/xmp/extension/\0SYNTH_EXTENDED_XMP_SERIAL",
    ));
    // APP2 ICC_PROFILE — must be preserved
    out.extend_from_slice(&build_jpeg_segment(0xE2, b"ICC_PROFILE\0SYNTH_SRGB_ICC"));
    // APP13 IPTC/Photoshop — must be stripped
    out.extend_from_slice(&build_jpeg_segment(
        0xED,
        b"Photoshop 3.0\0SYNTH_IPTC_BYLINE_LOCATION",
    ));
    // COM comment — must be stripped
    out.extend_from_slice(&build_jpeg_segment(0xFE, b"SYNTH_COM_GPS_NOTE"));
    // Image tables + scan + EOI
    out.extend_from_slice(&base[2..]);
    // Trailing data after EOI — must be dropped
    out.extend_from_slice(b"TRAILING_POST_EOI_GPS_CANARY");
    out
}

fn make_candidate(path: PathBuf, ext: Option<&str>, byte_size: u64) -> PhotoCandidate {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    PhotoCandidate {
        path,
        file_name,
        extension: ext.map(str::to_string),
        byte_size,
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
        favorite: false,
    }
}

fn make_report(items: Vec<EvaluatedPhoto>) -> SelectionReport {
    let kept = items.iter().filter(|i| i.decision.is_keep()).count();
    let rejected = items.len() - kept;
    SelectionReport {
        total_scanned: items.len(),
        kept,
        rejected,
        rejection_reason_counts: Default::default(),
        duplicate_group_count: 0,
        duplicate_groups: Vec::new(),
        burst_group_count: 0,
        burst_groups: Vec::new(),
        favorites: None,
        selection_xmp_write: None,
        items,
    }
}

// PT-BR: Verifica round-trip completo do contrato `zorya.selections.v1` e integridade por checksum FNV-1a.
// EN-GB: Verifies full `zorya.selections.v1` selection handoff round-trip and FNV-1a checksum integrity.
// AI-CTX: Covers export -> parse -> client selection update -> re-render -> re-parse -> checksum match/mismatch.
#[test]
fn selection_contract_round_trip_and_checksum_verification() {
    let tmp = TempDir::new("sel_roundtrip");
    let src_dir = tmp.path().join("src");
    let out_dir = tmp.path().join("delivery");
    fs::create_dir_all(&src_dir).expect("create src dir");

    let jpeg = synthetic_jpeg_with_all_sensitive_segments();
    let p1 = src_dir.join("SYNTH_0001.jpg");
    let p2 = src_dir.join("SYNTH_0002.jpg");
    fs::write(&p1, &jpeg).expect("write SYNTH_0001.jpg");
    fs::write(&p2, &jpeg).expect("write SYNTH_0002.jpg");

    let report = make_report(vec![
        EvaluatedPhoto {
            candidate: make_candidate(p1, Some("jpg"), jpeg.len() as u64),
            decision: SelectionDecision::Keep,
            overridden_rejection_reasons: Vec::new(),
        },
        EvaluatedPhoto {
            candidate: make_candidate(p2, Some("jpg"), jpeg.len() as u64),
            decision: SelectionDecision::Keep,
            overridden_rejection_reasons: Vec::new(),
        },
    ]);

    let delivery = run_delivery_export(
        &report,
        &DeliveryOptions {
            output_dir: out_dir.clone(),
            gallery_title: String::from("Synthetic Handoff Contract"),
            dry_run: false,
        },
    )
    .expect("run delivery export");
    assert_eq!(delivery.exported, 2);

    let raw_json = fs::read_to_string(out_dir.join("selections.json")).expect("read selections");
    let mut manifest = parse_selections_json(&raw_json).expect("valid exported selections.json");
    assert_eq!(manifest.schema_version, SELECTIONS_SCHEMA_VERSION);
    assert_eq!(manifest.total_items, 2);
    assert_eq!(manifest.selected_count, 0);
    assert_eq!(manifest.items[0].id, "0001");
    assert_eq!(manifest.items[1].id, "0002");

    // Verify FNV-1a checksum against exported JPEG bytes and detect tampering.
    let exported_bytes =
        fs::read(out_dir.join(&manifest.items[0].relative_path)).expect("read exported jpg");
    assert_eq!(
        verify_selection_item_checksum(&manifest.items[0], &exported_bytes),
        Ok(true)
    );
    let mut tampered = exported_bytes.clone();
    tampered.push(0x00);
    assert_eq!(
        verify_selection_item_checksum(&manifest.items[0], &tampered),
        Ok(false)
    );

    // Simulate client selection handoff round-trip with valid boundary ratings (-1, 5).
    manifest.items[0].client_selected = true;
    manifest.items[0].client_note = String::from("Hero print");
    manifest.items[0].rating = Some(5);
    manifest.items[1].rating = Some(-1);
    manifest.selected_count = 1;

    let reserialized = render_selections_json(&manifest).expect("re-render selections.json");
    let round_tripped = parse_selections_json(&reserialized).expect("re-parse selections.json");
    assert_eq!(round_tripped, manifest);
}

// PT-BR: Garante rejeição segura de payloads malformados, truncados, duplicados, com traversal ou fora de faixa.
// EN-GB: Ensures safe rejection of malformed, truncated, duplicate, path-traversal, or out-of-range payloads.
// AI-CTX: Fail-closed contract tests for `parse_selections_json` and `validate_selections_manifest`.
#[test]
fn selection_contract_rejects_malformed_truncated_duplicate_and_out_of_range_payloads() {
    let tmp = TempDir::new("sel_reject");
    let src_dir = tmp.path().join("src");
    let out_dir = tmp.path().join("delivery");
    fs::create_dir_all(&src_dir).expect("create src dir");

    let jpeg = minimal_8x8_jpeg();
    let p1 = src_dir.join("SYNTH_A.jpg");
    fs::write(&p1, &jpeg).expect("write SYNTH_A.jpg");

    let report = make_report(vec![EvaluatedPhoto {
        candidate: make_candidate(p1, Some("jpg"), jpeg.len() as u64),
        decision: SelectionDecision::Keep,
        overridden_rejection_reasons: Vec::new(),
    }]);
    run_delivery_export(&report, &DeliveryOptions::new(out_dir.clone())).expect("export");
    let valid_json = fs::read_to_string(out_dir.join("selections.json")).expect("read json");
    let valid_manifest = parse_selections_json(&valid_json).expect("valid baseline");

    // 1. Malformed, empty, and truncated JSON
    assert!(matches!(
        parse_selections_json(""),
        Err(SelectionsValidationError::InvalidJson(_))
    ));
    assert!(matches!(
        parse_selections_json("{not-valid-json"),
        Err(SelectionsValidationError::InvalidJson(_))
    ));
    assert!(matches!(
        parse_selections_json(&valid_json[..valid_json.len() / 2]),
        Err(SelectionsValidationError::InvalidJson(_))
    ));

    // 2. Unsupported schema version
    let mut bad_schema = valid_manifest.clone();
    bad_schema.schema_version = String::from("zorya.selections.v99");
    let bad_schema_json = render_selections_json(&bad_schema).unwrap();
    assert!(matches!(
        parse_selections_json(&bad_schema_json),
        Err(SelectionsValidationError::UnsupportedSchemaVersion { .. })
    ));

    // 3. Declared total_items mismatch
    let mut bad_total = valid_manifest.clone();
    bad_total.total_items = 99;
    assert!(matches!(
        validate_selections_manifest(&bad_total),
        Err(SelectionsValidationError::TotalItemsMismatch {
            declared: 99,
            actual: 1
        })
    ));

    // 4. Declared selected_count mismatch
    let mut bad_selected = valid_manifest.clone();
    bad_selected.selected_count = 1;
    assert!(matches!(
        validate_selections_manifest(&bad_selected),
        Err(SelectionsValidationError::SelectedCountMismatch {
            declared: 1,
            actual: 0
        })
    ));

    // 5. Duplicate item IDs
    let mut dup = valid_manifest.clone();
    dup.items.push(dup.items[0].clone());
    dup.total_items = 2;
    assert!(matches!(
        validate_selections_manifest(&dup),
        Err(SelectionsValidationError::DuplicateItemId { .. })
    ));

    // 6. Empty / invalid item IDs
    for bad_id in ["", "   ", "../0001", "id with space"] {
        let mut m = valid_manifest.clone();
        m.items[0].id = String::from(bad_id);
        assert!(
            matches!(
                validate_selections_manifest(&m),
                Err(SelectionsValidationError::InvalidItemId { .. })
            ),
            "expected InvalidItemId for `{bad_id}`"
        );
    }

    // 7. Path traversal / absolute paths in filename, relative_path, source_filename
    for unsafe_rel in [
        "/etc/passwd",
        "../secret.jpg",
        "photos/../secret.jpg",
        "photos\\secret.jpg",
        "C:secret.jpg",
    ] {
        let mut m = valid_manifest.clone();
        m.items[0].relative_path = String::from(unsafe_rel);
        assert!(
            matches!(
                validate_selections_manifest(&m),
                Err(SelectionsValidationError::UnsafePath {
                    field: "relative_path",
                    ..
                })
            ),
            "expected UnsafePath for `{unsafe_rel}`"
        );
    }

    let mut bad_filename = valid_manifest.clone();
    bad_filename.items[0].filename = String::from("sub/photo.jpg");
    assert!(matches!(
        validate_selections_manifest(&bad_filename),
        Err(SelectionsValidationError::UnsafePath {
            field: "filename",
            ..
        })
    ));

    // 8. Malformed FNV-1a checksum
    for bad_hash in ["deadbeef", "0x1234", "0xGGGGGGGGGGGGGGGG"] {
        let mut m = valid_manifest.clone();
        m.items[0].fnv1a_64 = Some(String::from(bad_hash));
        assert!(
            matches!(
                validate_selections_manifest(&m),
                Err(SelectionsValidationError::InvalidChecksum { .. })
            ),
            "expected InvalidChecksum for `{bad_hash}`"
        );
        assert!(matches!(
            verify_selection_item_checksum(&m.items[0], &jpeg),
            Err(SelectionsValidationError::InvalidChecksum { .. })
        ));
    }

    // 9. Out-of-range ratings (valid XMP range is -1..=5)
    for bad_rating in [-2_i8, 6_i8, 127_i8] {
        let mut m = valid_manifest.clone();
        m.items[0].rating = Some(bad_rating);
        assert!(matches!(
            validate_selections_manifest(&m),
            Err(SelectionsValidationError::RatingOutOfRange { rating, .. }) if rating == bad_rating
        ));
    }

    // 10. Non-finite focus_score
    let mut nan_score = valid_manifest.clone();
    nan_score.items[0].focus_score = Some(f64::NAN);
    assert!(matches!(
        validate_selections_manifest(&nan_score),
        Err(SelectionsValidationError::NonFiniteFocusScore { .. })
    ));
}

// PT-BR: Garante que metadados de localização (GPS), seriais, autor, MakerNotes, XMP, IPTC, COM e dados pós-EOI sejam removidos na exportação.
// EN-GB: Ensures location metadata (GPS), serial numbers, author, MakerNotes, XMP, IPTC, COM, and post-EOI bytes are stripped during export.
// AI-CTX: Non-negotiable privacy invariant for both direct JPEG and RAW embedded-preview client gallery output.
#[test]
fn privacy_invariant_strips_gps_serials_author_makernotes_xmp_iptc_com_and_trailing_bytes() {
    let sensitive_jpeg = synthetic_jpeg_with_all_sensitive_segments();
    assert_eq!(
        extract_exif_datetime_original_from_jpeg(&sensitive_jpeg).as_deref(),
        Some("2026:12:21 15:30:00")
    );
    let luma_before = decode_jpeg_to_luma(&minimal_8x8_jpeg()).expect("decode baseline jpeg");

    let forbidden_canaries = [
        "GPS_SYNTH_23.5505S_46.6333W",
        "CAM_SERIAL_SYNTH_99887766",
        "LENS_SERIAL_SYNTH_55443322",
        "AUTHOR_SYNTH_PHOTOGRAPHER",
        "MAKERNOTE_SYNTH_BODY_ID",
        "SYNTH_XMP_AUTHOR_SECRET",
        "SYNTH_EXTENDED_XMP_SERIAL",
        "SYNTH_IPTC_BYLINE_LOCATION",
        "SYNTH_COM_GPS_NOTE",
        "TRAILING_POST_EOI_GPS_CANARY",
    ];

    // Direct strip_jpeg_metadata check
    let stripped = strip_jpeg_metadata(&sensitive_jpeg).expect("strip metadata");
    assert_eq!(stripped.segments_removed, 5);
    assert_eq!(
        extract_exif_datetime_original_from_jpeg(&stripped.bytes),
        None
    );
    let stripped_lossy = String::from_utf8_lossy(&stripped.bytes);
    for canary in &forbidden_canaries {
        assert!(
            !stripped_lossy.contains(canary),
            "sensitive canary `{canary}` leaked in stripped JPEG"
        );
    }
    assert!(stripped_lossy.contains("JFIF"));
    assert!(stripped_lossy.contains("ICC_PROFILE"));
    assert_eq!(
        decode_jpeg_to_luma(&stripped.bytes).expect("decode stripped"),
        luma_before
    );

    // End-to-end delivery export check (direct JPEG + RAW with embedded JPEG preview)
    let tmp = TempDir::new("privacy_delivery");
    let src_dir = tmp.path().join("client_shoot_synth");
    let out_dir = tmp.path().join("gallery_out");
    fs::create_dir_all(&src_dir).expect("create src dir");

    let src_jpg = src_dir.join("SYNTH_IMG_01.jpg");
    fs::write(&src_jpg, &sensitive_jpeg).expect("write jpg");

    let mut raw_bytes = b"SYNTH_RAW_HEADER".to_vec();
    let preview_offset = raw_bytes.len();
    raw_bytes.extend_from_slice(&sensitive_jpeg);
    raw_bytes.extend_from_slice(b"SYNTH_RAW_TRAILER");
    let src_raw = src_dir.join("SYNTH_IMG_02.cr3");
    fs::write(&src_raw, &raw_bytes).expect("write raw");

    let mut raw_cand = make_candidate(src_raw.clone(), Some("cr3"), raw_bytes.len() as u64);
    raw_cand.embedded_preview = Some(EmbeddedJpegPreviewInfo {
        offset: preview_offset,
        byte_len: sensitive_jpeg.len(),
    });

    let report = make_report(vec![
        EvaluatedPhoto {
            candidate: make_candidate(src_jpg.clone(), Some("jpg"), sensitive_jpeg.len() as u64),
            decision: SelectionDecision::Keep,
            overridden_rejection_reasons: Vec::new(),
        },
        EvaluatedPhoto {
            candidate: raw_cand,
            decision: SelectionDecision::Keep,
            overridden_rejection_reasons: Vec::new(),
        },
    ]);

    let delivery = run_delivery_export(&report, &DeliveryOptions::new(out_dir.clone()))
        .expect("run delivery export");
    assert_eq!(delivery.exported, 2);
    assert_eq!(delivery.errors, 0);

    for exported_name in ["SYNTH_IMG_01.jpg", "SYNTH_IMG_02.jpg"] {
        let exported = fs::read(out_dir.join("photos").join(exported_name)).expect("read export");
        let lossy = String::from_utf8_lossy(&exported);
        for canary in &forbidden_canaries {
            assert!(
                !lossy.contains(canary),
                "sensitive canary `{canary}` leaked in exported `{exported_name}`"
            );
        }
        assert_eq!(extract_exif_datetime_original_from_jpeg(&exported), None);
        assert_eq!(
            decode_jpeg_to_luma(&exported).expect("decode exported"),
            luma_before
        );
    }

    // Ensure host path never leaks into selections.json or index.html
    let host_dir_str = src_dir.to_string_lossy().to_string();
    let selections_json = fs::read_to_string(out_dir.join("selections.json")).unwrap();
    let index_html = fs::read_to_string(out_dir.join("index.html")).unwrap();
    assert!(!selections_json.contains(&host_dir_str));
    assert!(!index_html.contains(&host_dir_str));

    // Originals remain untouched
    assert_eq!(fs::read(&src_jpg).unwrap(), sensitive_jpeg);
    assert_eq!(fs::read(&src_raw).unwrap(), raw_bytes);
}

struct UnusedAiProvider;

impl AiTextProvider for UnusedAiProvider {
    fn provider_id(&self) -> &str {
        "unused-mock"
    }

    fn complete(
        &self,
        _request: &SyntheticTextRequest,
        _resolved_auth: &ResolvedAuth,
    ) -> Result<SyntheticTextResponse, AiProviderError> {
        panic!("AI provider must never be called when gate is disabled");
    }
}

struct UnusedRetouchProvider;

impl RetouchSuggestionProvider for UnusedRetouchProvider {
    fn provider_id(&self) -> &str {
        "unused-retouch-mock"
    }

    fn suggest(
        &self,
        _request: &RetouchSuggestionRequest,
    ) -> Result<RetouchSuggestion, RetouchError> {
        panic!("Retouch AI provider must never be called when gate is disabled");
    }
}

// PT-BR: Verifica que todos os gates de IA permanecem desligados por padrão com env ausente, vazia ou inválida,
// e que validadores rejeitam spoofing de loopback sem ecoar segredos.
// EN-GB: Verifies all AI gates default to OFF when env vars are unset, empty, or invalid,
// and that validators reject loopback spoofing without echoing secrets.
// AI-CTX: Covers both AiProviderConfig and AiSuggestionGateConfig plus retouch validator hardening.
#[test]
fn ai_gates_default_off_when_env_unset_empty_or_invalid() {
    // 1. AiProviderConfig defaults to OFF
    let default_ai_cfg = AiProviderConfig::default();
    assert!(!default_ai_cfg.enabled);
    assert!(default_ai_cfg.records_inputs_outputs);
    assert_eq!(default_ai_cfg.api_key_env_var, None);

    let req = SyntheticTextRequest {
        request_id: String::from("synth-001"),
        prompt: String::from("synthetic check"),
        max_tokens: 16,
        content_class: ContentClassification::Synthetic,
        batch_id: None,
    };

    for env_val in [None, Some(""), Some("   "), Some("invalid-value")] {
        let err = dispatch_text_request(&default_ai_cfg, &UnusedAiProvider, &req, None, |_| {
            env_val.map(String::from)
        })
        .expect_err("default AI provider gate must fail closed");
        assert_eq!(err, AiProviderError::RuntimeDisabled);
    }

    // 2. AiSuggestionGateConfig defaults to OFF
    let default_retouch_gate = AiSuggestionGateConfig::default();
    assert!(!default_retouch_gate.enabled);
    assert!(!default_retouch_gate.allow_photo_upload);

    let retouch_req = RetouchSuggestionRequest {
        source_filename: String::from("SYNTH_0001.jpg"),
        photometric_stats: PhotometricStats {
            width: 8,
            height: 8,
            mean_luma: 128.0,
            median_luma: 128.0,
            p02_luma: 32,
            p98_luma: 224,
            shadow_clip_ratio: 0.0,
            highlight_clip_ratio: 0.0,
            mean_r: 128.0,
            mean_g: 128.0,
            mean_b: 128.0,
        },
    };

    for env_val in [None, Some(""), Some("   "), Some("invalid-bool")] {
        let summary =
            evaluate_ai_suggestion_gate(&default_retouch_gate, |_| env_val.map(String::from));
        assert!(!summary.enabled);
        assert_eq!(summary.status, AiSuggestionGateStatus::DisabledByDefault);

        let res = request_ai_suggestion(
            &default_retouch_gate,
            &UnusedRetouchProvider,
            &retouch_req,
            |_| env_val.map(String::from),
        )
        .expect("disabled gate returns Ok(None)");
        assert!(res.is_none());
    }

    // 3. Enabled retouch gate with invalid env var name or unset/whitespace env fails closed
    let invalid_env_gate = AiSuggestionGateConfig {
        enabled: true,
        provider: AiProviderKind::OpenAiCompatible,
        endpoint_url: None,
        credential_source: CredentialSource::EnvVar(String::from("bad-var-name")),
        allow_photo_upload: false,
    };
    let invalid_summary = evaluate_ai_suggestion_gate(&invalid_env_gate, |_| None);
    assert!(matches!(
        invalid_summary.status,
        AiSuggestionGateStatus::CompiledFeatureDisabled
            | AiSuggestionGateStatus::BlockedInvalidConfig
    ));

    // 4. Loopback prefix-spoofing and credentialed URLs must be rejected by retouch validator
    for spoofed in [
        "http://127.0.0.1.evil.invalid:8080",
        "http://localhost.evil.invalid",
        "http://127.0.0.1@evil.invalid",
        "http://127.0.0.1:8080?api_key=SYNTH_CANARY",
        "https://127.0.0.1:8080",
    ] {
        let err = validate_local_endpoint_url(spoofed)
            .expect_err(&format!("spoofed/invalid URL `{spoofed}` must be rejected"));
        assert!(
            !err.to_string().contains("SYNTH_CANARY"),
            "error must not echo query secret"
        );
    }
    assert!(validate_local_endpoint_url("http://127.0.0.1:11434").is_ok());
    assert!(validate_local_endpoint_url("http://localhost:8080/v1").is_ok());
    assert!(validate_local_endpoint_url("http://[::1]:11434").is_ok());

    // 5. Raw secret passed as env var name must be rejected WITHOUT echoing the secret
    let raw_canaries = [
        concat!("sk-", "SYNTH_SECRET_CANARY_123456"),
        concat!("nvapi-", "SYNTH_SECRET_CANARY_123456"),
        concat!("xoxb-", "SYNTH_SECRET_CANARY_123456"),
    ];
    for raw in raw_canaries {
        let err = validate_env_var_name(raw).expect_err("raw key must be rejected");
        let msg = err.to_string();
        assert!(
            !msg.contains("SYNTH_SECRET_CANARY_123456"),
            "validate_env_var_name leaked raw secret in error: {msg}"
        );
    }

    // Keep RetouchAdjustments import exercised cleanly
    assert!(RetouchAdjustments::default().is_neutral());
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if matches!(
            name_str.as_ref(),
            ".git" | "target" | "vendor" | "Cargo.lock"
        ) {
            continue;
        }
        if path.is_dir() {
            collect_files(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

// PT-BR: Auditoria estática offline em arquivos rastreados para garantir ausência de chaves reais ou caminhos de fotos de clientes.
// EN-GB: Offline static audit over repository files confirming no real API keys, tokens, or client photo paths are committed.
// AI-CTX: Excludes target/, .git/, vendor/, and Cargo.lock; constructs prefixes dynamically to avoid self-matching.
#[test]
fn static_secret_and_client_path_audit_over_repo_files() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    collect_files(&manifest_dir, &mut files);
    assert!(!files.is_empty(), "expected tracked repository files");

    let key_prefixes = [
        (concat!("sk", "-"), 20usize),
        (concat!("sk_live", "_"), 16usize),
        (concat!("sk_test", "_"), 16usize),
        (concat!("nvapi", "-"), 20usize),
        (concat!("AI", "za"), 20usize),
        (concat!("ghp", "_"), 20usize),
        (concat!("gho", "_"), 20usize),
        (concat!("github_pat", "_"), 20usize),
        (concat!("xoxb", "-"), 20usize),
        (concat!("xoxp", "-"), 20usize),
        (concat!("AK", "IA"), 16usize),
        (concat!("AS", "IA"), 16usize),
    ];
    let private_key_markers = [
        concat!("-----BEGIN ", "PRIVATE KEY-----"),
        concat!("-----BEGIN RSA ", "PRIVATE KEY-----"),
        concat!("-----BEGIN OPENSSH ", "PRIVATE KEY-----"),
        concat!("-----BEGIN EC ", "PRIVATE KEY-----"),
    ];
    let client_path_markers = [
        concat!("/Users/", "pedro/Pictures"),
        concat!("/Users/", "pedro/Photos"),
        concat!("C:\\Users\\", "pedro\\Pictures"),
        concat!("C:\\Users\\", "pedro\\Photos"),
        concat!("/Vol", "umes/"),
    ];

    for file in files {
        let rel = file.strip_prefix(&manifest_dir).unwrap_or(&file);
        let file_name = file.file_name().and_then(|n| n.to_str()).unwrap_or("");
        assert!(
            file_name != ".env" && !(file_name.starts_with(".env.") && file_name != ".env.example"),
            "unexpected environment secret file present: {}",
            rel.display()
        );

        let Ok(content) = fs::read_to_string(&file) else {
            continue;
        };

        for marker in &private_key_markers {
            assert!(
                !content.contains(marker),
                "private key material found in {}",
                rel.display()
            );
        }

        for marker in &client_path_markers {
            assert!(
                !content.contains(marker),
                "client photo path marker found in {}",
                rel.display()
            );
        }

        for (prefix, min_tail) in &key_prefixes {
            let mut search_from = 0usize;
            while let Some(idx) = content[search_from..].find(prefix) {
                let start = search_from + idx + prefix.len();
                let tail_len = content[start..]
                    .bytes()
                    .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    .count();
                let candidate = &content[start..start + tail_len];
                // Ignore obvious synthetic test canaries that explicitly contain SYNTH or FAKE
                let is_synthetic_canary = candidate.contains("SYNTH") || candidate.contains("FAKE");
                assert!(
                    tail_len < *min_tail || is_synthetic_canary,
                    "potential hardcoded secret with prefix `{prefix}` in {}",
                    rel.display()
                );
                search_from = start;
            }
        }
    }
}

// PT-BR: Garante que `Cargo.toml` mantém `default = []` e nenhuma feature de IA/ML é habilitada por padrão.
// EN-GB: Ensures `Cargo.toml` keeps `default = []` so no AI/ML feature is enabled by default.
// AI-CTX: Guards against accidental default-on opt-in regressions for ai-provider, retouch-ai-suggestions, ml-eyes, or layer2-ort.
#[test]
fn cargo_toml_keeps_ai_feature_gates_off_by_default() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let cargo_toml = fs::read_to_string(manifest_dir.join("Cargo.toml")).expect("read Cargo.toml");

    let default_line = cargo_toml
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("default") && line.contains('='))
        .expect("Cargo.toml must declare default features explicitly");
    assert_eq!(
        default_line, "default = []",
        "Cargo.toml default features must remain empty: found `{default_line}`"
    );

    #[cfg(not(feature = "ai-provider"))]
    assert!(
        !zorya_photo::is_ai_provider_feature_enabled(),
        "ai-provider must report disabled under default build"
    );
}
