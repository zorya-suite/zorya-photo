use serde_json::json;
use zorya_photo::{
    build_handoff_outputs, validate_and_build_handoff, validate_handoff_json,
    DeliverySelectionItem, SelectionsManifest, HANDOFF_REJECTION_REPORT_VERSION,
    SELECTIONS_SCHEMA_VERSION,
};

// PT-BR: Cria um item sintético válido para fixtures determinísticas sem tocar o disco.
// EN-GB: Builds a valid synthetic item for deterministic fixtures without touching disk.
// AI-CTX: Uses neutral synthetic identifiers and zero personal data or host paths.
fn synthetic_item(id: &str, filename: &str, selected: bool, note: &str) -> serde_json::Value {
    json!({
        "id": id,
        "filename": filename,
        "relative_path": format!("photos/{filename}"),
        "source_filename": filename,
        "bytes": 1024,
        "fnv1a_64": "0x0123456789abcdef",
        "exif_stripped": true,
        "metadata_segments_removed": 2,
        "metadata_bytes_removed": 128,
        "favorite": selected,
        "rating": if selected { 5 } else { 1 },
        "label": if selected { "pick" } else { "reject" },
        "focus_score": 0.95,
        "client_selected": selected,
        "client_note": note
    })
}

fn synthetic_manifest_json(items: Vec<serde_json::Value>, selected_count: usize) -> String {
    json!({
        "schema_version": SELECTIONS_SCHEMA_VERSION,
        "gallery_title": "Synthetic Validation Gallery",
        "total_items": items.len(),
        "selected_count": selected_count,
        "exif_stripped": true,
        "items": items
    })
    .to_string()
}

#[test]
fn valid_fixture_produces_deterministic_picks_and_rejection_report() {
    let payload_a = synthetic_manifest_json(
        vec![
            synthetic_item("img_03", "003.jpg", true, ""),
            synthetic_item("img_01", "001.jpg", true, ""),
            synthetic_item("img_02", "002.jpg", false, "soft focus"),
        ],
        2,
    );
    let payload_b = synthetic_manifest_json(
        vec![
            synthetic_item("img_02", "002.jpg", false, "soft focus"),
            synthetic_item("img_01", "001.jpg", true, ""),
            synthetic_item("img_03", "003.jpg", true, ""),
        ],
        2,
    );

    let out_a = validate_and_build_handoff(&payload_a).expect("valid fixture A");
    let out_b = validate_and_build_handoff(&payload_b).expect("valid fixture B");

    assert_eq!(out_a, out_b);
    assert_eq!(out_a.picks_list, "photos/001.jpg\nphotos/003.jpg\n");
    assert_eq!(
        out_a.rejection_report.report_version,
        HANDOFF_REJECTION_REPORT_VERSION
    );
    assert_eq!(
        out_a.rejection_report.source_schema_version,
        SELECTIONS_SCHEMA_VERSION
    );
    assert_eq!(out_a.rejection_report.total_items, 3);
    assert_eq!(out_a.rejection_report.picked_count, 2);
    assert_eq!(out_a.rejection_report.rejected_count, 1);
    assert_eq!(out_a.rejection_report.rejections[0].id, "img_02");
    assert_eq!(out_a.rejection_report.rejections[0].reason, "soft focus");

    let json_a = serde_json::to_string(&out_a.rejection_report).expect("serialize report A");
    let json_b = serde_json::to_string(&out_b.rejection_report).expect("serialize report B");
    assert_eq!(json_a, json_b);
}

#[test]
fn empty_fixture_is_valid_with_empty_picks_and_zero_rejections() {
    let payload = synthetic_manifest_json(Vec::new(), 0);
    let out = validate_and_build_handoff(&payload).expect("empty fixture");

    assert_eq!(out.picks_list, "");
    assert_eq!(out.rejection_report.total_items, 0);
    assert_eq!(out.rejection_report.picked_count, 0);
    assert_eq!(out.rejection_report.rejected_count, 0);
    assert!(out.rejection_report.rejections.is_empty());
}

#[test]
fn duplicate_ids_are_rejected_with_explicit_code() {
    let payload = synthetic_manifest_json(
        vec![
            synthetic_item("dup_01", "001.jpg", true, ""),
            synthetic_item("dup_01", "002.jpg", false, "duplicate"),
        ],
        1,
    );

    let err = validate_handoff_json(&payload).expect_err("duplicate id must fail");
    assert_eq!(err.code(), "E_DUPLICATE_ITEM_ID");
}

#[test]
fn corrupted_payloads_missing_and_unknown_fields_are_rejected_with_codes() {
    let truncated = "{ \"schema_version\": \"zorya.selections.v1\"";
    assert_eq!(
        validate_handoff_json(truncated)
            .expect_err("truncated JSON must fail")
            .code(),
        "E_INVALID_JSON"
    );

    let missing_field = json!({
        "schema_version": SELECTIONS_SCHEMA_VERSION,
        "total_items": 0,
        "selected_count": 0,
        "exif_stripped": true,
        "items": []
    })
    .to_string();
    assert_eq!(
        validate_handoff_json(&missing_field)
            .expect_err("missing gallery_title must fail")
            .code(),
        "E_MISSING_FIELD"
    );

    let unknown_root_field = json!({
        "schema_version": SELECTIONS_SCHEMA_VERSION,
        "gallery_title": "Synthetic",
        "total_items": 0,
        "selected_count": 0,
        "exif_stripped": true,
        "unexpected": true,
        "items": []
    })
    .to_string();
    assert_eq!(
        validate_handoff_json(&unknown_root_field)
            .expect_err("unknown root field must fail")
            .code(),
        "E_UNKNOWN_FIELD"
    );

    let mut bad_schema =
        serde_json::from_str::<serde_json::Value>(&synthetic_manifest_json(Vec::new(), 0))
            .expect("parse fixture");
    bad_schema["schema_version"] = json!("zorya.selections.v999");
    assert_eq!(
        validate_handoff_json(&bad_schema.to_string())
            .expect_err("wrong schema version must fail")
            .code(),
        "E_UNSUPPORTED_SCHEMA"
    );

    let mut bad_count = serde_json::from_str::<serde_json::Value>(&synthetic_manifest_json(
        vec![synthetic_item("img_01", "001.jpg", true, "")],
        1,
    ))
    .expect("parse fixture");
    bad_count["total_items"] = json!(2);
    assert_eq!(
        validate_handoff_json(&bad_count.to_string())
            .expect_err("total_items mismatch must fail")
            .code(),
        "E_TOTAL_ITEMS_MISMATCH"
    );
}

#[test]
fn unsafe_paths_bad_checksum_and_invalid_in_memory_scores_are_rejected() {
    let mut traversal = synthetic_item("img_01", "001.jpg", true, "");
    traversal["relative_path"] = json!("../secrets/001.jpg");
    let err = validate_handoff_json(&synthetic_manifest_json(vec![traversal], 1))
        .expect_err("path traversal must fail");
    assert_eq!(err.code(), "E_UNSAFE_PATH");

    let mut absolute = synthetic_item("img_01", "001.jpg", true, "");
    absolute["relative_path"] = json!("/etc/passwd");
    let err = validate_handoff_json(&synthetic_manifest_json(vec![absolute], 1))
        .expect_err("absolute path must fail");
    assert_eq!(err.code(), "E_UNSAFE_PATH");

    let mut bad_checksum = synthetic_item("img_01", "001.jpg", true, "");
    bad_checksum["fnv1a_64"] = json!("not-a-checksum");
    let err = validate_handoff_json(&synthetic_manifest_json(vec![bad_checksum], 1))
        .expect_err("bad checksum must fail");
    assert_eq!(err.code(), "E_INVALID_CHECKSUM");

    let mut bad_rating = synthetic_item("img_01", "001.jpg", true, "");
    bad_rating["rating"] = json!(9);
    let err = validate_handoff_json(&synthetic_manifest_json(vec![bad_rating], 1))
        .expect_err("out-of-range rating must fail");
    assert_eq!(err.code(), "E_RATING_OUT_OF_RANGE");

    let nan_manifest = SelectionsManifest {
        schema_version: String::from(SELECTIONS_SCHEMA_VERSION),
        gallery_title: String::from("Synthetic"),
        total_items: 1,
        selected_count: 1,
        exif_stripped: true,
        items: vec![DeliverySelectionItem {
            id: String::from("img_01"),
            filename: String::from("001.jpg"),
            relative_path: String::from("photos/001.jpg"),
            source_filename: String::from("001.jpg"),
            bytes: 1024,
            fnv1a_64: None,
            exif_stripped: true,
            metadata_segments_removed: 0,
            metadata_bytes_removed: 0,
            favorite: true,
            rating: Some(5),
            label: None,
            focus_score: Some(f64::NAN),
            client_selected: true,
            client_note: String::new(),
        }],
    };
    assert_eq!(
        build_handoff_outputs(&nan_manifest)
            .expect_err("non-finite focus_score must fail")
            .code(),
        "E_NON_FINITE_FOCUS_SCORE"
    );
}
