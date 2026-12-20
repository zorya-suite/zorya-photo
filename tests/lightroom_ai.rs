// PT-BR: Testes unitários e de aceitação para o módulo Zorya Lightroom AI.
// EN-GB: Unit and acceptance tests for the Zorya Lightroom AI module.
// AI-CTX: Uses only synthetic RGB buffers and non-client fixtures.

use zorya_photo::{
    build_lightroom_crs_xmp_packet, compute_photometric_stats, propose_develop_settings,
    render_lightroom_ai_report_text, run_lightroom_ai, write_lightroom_ai_report_json,
    LightroomAiConfig, LightroomAiError, LightroomAiItemStatus,
};

#[test]
fn underexposed_dark_frame_proposes_positive_exposure_and_shadow_lift() {
    let rgb = vec![3_u8; 16 * 16 * 3];
    let stats = compute_photometric_stats(&rgb, 16, 16).expect("stats computed");
    let (settings, rationales) = propose_develop_settings(&stats);
    assert!(settings.exposure_2012 > 0.0);
    assert!(settings.shadows_2012 > 0);
    assert!(!rationales.is_empty());
}

#[test]
fn overexposed_bright_frame_proposes_negative_exposure_and_highlight_recovery() {
    let rgb = vec![252_u8; 16 * 16 * 3];
    let stats = compute_photometric_stats(&rgb, 16, 16).expect("stats computed");
    let (settings, _) = propose_develop_settings(&stats);
    assert!(settings.exposure_2012 < 0.0);
    assert!(settings.highlights_2012 < 0);
}

#[test]
fn warm_color_cast_proposes_bounded_negative_temperature_delta() {
    let mut rgb = Vec::with_capacity(16 * 16 * 3);
    for _ in 0..(16 * 16) {
        rgb.extend_from_slice(&[200, 120, 60]);
    }
    let stats = compute_photometric_stats(&rgb, 16, 16).expect("stats computed");
    let (settings, _) = propose_develop_settings(&stats);
    assert!(settings.temperature_delta < 0);
    assert!(settings.temperature_delta >= -600);
}

#[test]
fn neutral_mid_gray_stays_near_zero_and_xmp_is_well_formed() {
    let rgb = vec![118_u8; 16 * 16 * 3];
    let stats = compute_photometric_stats(&rgb, 16, 16).expect("stats computed");
    let (settings, _) = propose_develop_settings(&stats);
    assert!((settings.exposure_2012).abs() < 0.05);
    assert_eq!(settings.temperature_delta, 0);
    assert_eq!(settings.tint_delta, 0);

    let xmp = build_lightroom_crs_xmp_packet(&settings, Some("Keep"));
    assert!(xmp.contains("xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\""));
    assert!(xmp.contains("crs:HasSettings=\"True\""));
    assert!(xmp.contains("crs:Exposure2012="));
    assert!(xmp.contains("zorya:decision=\"Keep\""));
}

#[test]
fn run_lightroom_ai_handles_no_preview_and_atomic_report_refuses_overwrite() {
    let dir = std::env::temp_dir().join(format!("zorya_lr_ai_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create dir");
    let fake_raw = dir.join("nopreview.cr3");
    std::fs::write(&fake_raw, b"RAW-WITHOUT-JPEG").expect("write fake raw");

    let candidates = zorya_photo::scan_directory(&dir, false).expect("scan dir");
    assert_eq!(candidates.len(), 1);

    let report = run_lightroom_ai(&candidates, &LightroomAiConfig::default()).expect("run ok");
    assert!(report.dry_run);
    assert!(report.original_files_untouched);
    assert_eq!(report.skipped_no_preview, 1);
    assert_eq!(
        report.items[0].status,
        LightroomAiItemStatus::SkippedNoPreview
    );

    let text = render_lightroom_ai_report_text(&report);
    assert!(text.contains("Zorya Lightroom AI Report"));
    assert!(text.contains("originals_untouched=true"));

    let report_path = dir.join("lr_report.json");
    write_lightroom_ai_report_json(&report, &report_path).expect("write report");
    let err = write_lightroom_ai_report_json(&report, &report_path).expect_err("refuse overwrite");
    assert!(matches!(err, LightroomAiError::OutputAlreadyExists(_)));

    let _ = std::fs::remove_dir_all(&dir);
}
