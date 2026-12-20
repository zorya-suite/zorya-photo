// PT-BR: Testes sintéticos de aceitação e unidade para a Camada 2 (rosto, pálpebras e pose).
// EN-GB: Synthetic acceptance and unit tests for Layer 2 (face, eyelid and pose analysis).
// AI-CTX: Uses only synthetic FaceMesh468 landmarks; no real photos or network downloads.

use std::path::PathBuf;
use zorya_photo::{
    evaluate_layer2_burst_landmarks, inspect_layer2_status, render_layer2_report_text,
    verify_model_artifact, FaceMesh468, Layer2AnalysisConfig, Layer2Error, Layer2FrameDecision,
    Layer2FrameInput, Layer2RejectionReason, Layer2RuntimeStatus, ModelArtifactStatus,
    MEDIAPIPE_FACE_MESH_468_PROVENANCE, REJECTED_MODELS, YUNET_PROVENANCE,
};

fn make_frame(id: &str, left_ear: f64, right_ear: f64, yaw: f64, pitch: f64) -> Layer2FrameInput {
    Layer2FrameInput {
        frame_id: String::from(id),
        path: PathBuf::from(format!("synthetic/{id}.raw")),
        landmarks: Some(FaceMesh468::synthetic(left_ear, right_ear, yaw, pitch, 0.0)),
    }
}

#[test]
fn default_config_is_disabled_and_dry_run() {
    let config = Layer2AnalysisConfig::default();
    assert!(!config.enabled);
    assert!(config.dry_run);

    let status = inspect_layer2_status(&config);
    assert_eq!(status.runtime_status, Layer2RuntimeStatus::GateDisabled);

    let err = evaluate_layer2_burst_landmarks("b0", &[], &config)
        .expect_err("disabled gate must refuse execution");
    assert!(matches!(err, Layer2Error::GateDisabled));
}

#[test]
fn model_policy_pins_yunet_flags_unverified_face_mesh_and_rejects_insightface_pfld() {
    assert_eq!(YUNET_PROVENANCE.license, "MIT");
    const { assert!(YUNET_PROVENANCE.license_compatible) };
    assert!(YUNET_PROVENANCE.expected_sha256.is_some());
    assert_eq!(
        verify_model_artifact(&YUNET_PROVENANCE, None),
        ModelArtifactStatus::Missing
    );

    assert_eq!(MEDIAPIPE_FACE_MESH_468_PROVENANCE.license, "Apache-2.0");
    const { assert!(MEDIAPIPE_FACE_MESH_468_PROVENANCE.license_compatible) };
    assert!(MEDIAPIPE_FACE_MESH_468_PROVENANCE.expected_sha256.is_none());
    assert_eq!(
        verify_model_artifact(&MEDIAPIPE_FACE_MESH_468_PROVENANCE, None),
        ModelArtifactStatus::UnverifiedHash
    );

    let rejected_ids: Vec<&str> = REJECTED_MODELS.iter().map(|m| m.id).collect();
    assert!(rejected_ids.contains(&"insightface"));
    assert!(rejected_ids.contains(&"pfld"));
}

#[test]
fn naturally_narrow_eyes_and_squinted_smiles_are_not_penalized_by_fixed_threshold() {
    let config = Layer2AnalysisConfig {
        enabled: true,
        ..Layer2AnalysisConfig::default()
    };

    // All frames have EAR around 0.13-0.15 (below typical fixed thresholds like 0.20),
    // representing naturally narrow eyes or squinted smiles.
    let frames = vec![
        make_frame("narrow_01", 0.13, 0.13, 0.00, 0.00),
        make_frame("narrow_02", 0.14, 0.14, 0.00, 0.00),
        make_frame("narrow_03", 0.15, 0.15, 0.00, 0.00),
        make_frame("narrow_04", 0.14, 0.13, 0.00, 0.00),
    ];

    let report = evaluate_layer2_burst_landmarks("narrow-burst", &frames, &config)
        .expect("layer2 evaluation should succeed");
    assert!(report.dry_run);
    assert!(report.original_files_untouched);
    assert_eq!(report.kept_count, 4);
    assert_eq!(report.rejected_count, 0);
    assert!(report
        .frames
        .iter()
        .all(|f| f.decision == Layer2FrameDecision::Kept));
}

#[test]
fn blink_rejected_via_relative_intra_burst_median_deviation() {
    let config = Layer2AnalysisConfig {
        enabled: true,
        ..Layer2AnalysisConfig::default()
    };

    // Narrow-eye baseline ~0.16, single blink at 0.05 (~68.8% below median).
    let frames = vec![
        make_frame("f1", 0.16, 0.16, 0.00, 0.00),
        make_frame("f2", 0.16, 0.16, 0.00, 0.00),
        make_frame("f3_blink", 0.05, 0.05, 0.00, 0.00),
        make_frame("f4", 0.17, 0.17, 0.00, 0.00),
    ];

    let report = evaluate_layer2_burst_landmarks("blink-burst", &frames, &config)
        .expect("layer2 evaluation should succeed");
    assert_eq!(report.kept_count, 3);
    assert_eq!(report.rejected_count, 1);

    let blink = &report.frames[2];
    assert_eq!(blink.frame_id, "f3_blink");
    assert_eq!(blink.decision, Layer2FrameDecision::Rejected);
    assert_eq!(
        blink.rejection_reasons,
        vec![Layer2RejectionReason::RelativeEyelidClosure]
    );
}

#[test]
fn pose_shift_rejects_neighbor_outlier_and_keeps_steady_frames() {
    let config = Layer2AnalysisConfig {
        enabled: true,
        ..Layer2AnalysisConfig::default()
    };

    let frames = vec![
        make_frame("p1", 0.25, 0.25, 0.00, 0.00),
        make_frame("p2", 0.25, 0.25, 0.01, 0.00),
        make_frame("p3_outlier", 0.25, 0.25, 0.35, 0.15),
    ];

    let report = evaluate_layer2_burst_landmarks("pose-burst", &frames, &config)
        .expect("layer2 evaluation should succeed");
    assert_eq!(report.frames[0].decision, Layer2FrameDecision::Kept);
    assert_eq!(report.frames[1].decision, Layer2FrameDecision::Kept);
    assert_eq!(report.frames[2].decision, Layer2FrameDecision::Rejected);
    assert_eq!(
        report.frames[2].rejection_reasons,
        vec![Layer2RejectionReason::ExcessivePoseShift]
    );
}

#[test]
fn dry_run_report_json_and_text_include_rationales_and_model_status() {
    let config = Layer2AnalysisConfig {
        enabled: true,
        ..Layer2AnalysisConfig::default()
    };

    let frames = vec![
        make_frame("r1", 0.24, 0.24, 0.00, 0.00),
        make_frame("r2", 0.06, 0.06, 0.00, 0.00),
    ];
    let report = evaluate_layer2_burst_landmarks("report-burst", &frames, &config)
        .expect("layer2 evaluation should succeed");

    let json = serde_json::to_string_pretty(&report).expect("serialize report JSON");
    assert!(json.contains("\"original_files_untouched\": true"));
    assert!(json.contains("\"unverified_hash\""));
    assert!(json.contains("\"missing\""));
    assert!(json.contains("\"insightface\""));
    assert!(json.contains("\"pfld\""));

    let text = render_layer2_report_text(&report);
    assert!(text.contains("Layer 2 Dry-Run Report"));
    assert!(text.contains("originals_untouched=true"));
    assert!(text.contains("mediapipe_face_mesh_468"));
    assert!(text.contains("yunet_face_detection_2023mar"));
    assert!(text.contains("[KEPT]"));
    assert!(text.contains("[REJECTED]"));
}

#[cfg(feature = "layer2-ort")]
#[test]
fn ort_session_guard_refuses_unverified_face_mesh_and_tampered_yunet() {
    use zorya_photo::OrtLayer2SessionGuard;

    let temp_yunet = std::env::temp_dir().join(format!(
        "zorya_layer2_fake_yunet_{}.onnx",
        std::process::id()
    ));
    std::fs::write(&temp_yunet, b"tampered-yunet-weights").expect("write temp file");

    let config = Layer2AnalysisConfig {
        enabled: true,
        yunet_model_path: Some(temp_yunet.clone()),
        face_mesh_model_path: None,
        ..Layer2AnalysisConfig::default()
    };

    let err = OrtLayer2SessionGuard::verify_and_prepare(&config)
        .expect_err("tampered YuNet must fail SHA-256 verification");
    assert!(matches!(err, Layer2Error::ModelArtifactError(_)));

    let _ = std::fs::remove_file(&temp_yunet);
}
