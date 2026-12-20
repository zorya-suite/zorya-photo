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

#[test]
fn face_mesh_tflite_source_provenance_is_pinned_and_documented() {
    use zorya_photo::MEDIAPIPE_FACE_MESH_468_TFLITE_SOURCE;

    assert_eq!(MEDIAPIPE_FACE_MESH_468_TFLITE_SOURCE.license, "Apache-2.0");
    assert_eq!(
        MEDIAPIPE_FACE_MESH_468_TFLITE_SOURCE.expected_bytes,
        2_439_440
    );
    assert_eq!(
        MEDIAPIPE_FACE_MESH_468_TFLITE_SOURCE.expected_sha256,
        "2efcb4f4de43c7614b80a3cc3e8a37354b3b3b40f75cce20f6f38f0f25d65493"
    );
    assert!(MEDIAPIPE_FACE_MESH_468_TFLITE_SOURCE
        .conversion_command
        .contains("tf2onnx.convert"));
}

#[test]
fn verify_model_artifact_with_override_accepts_matching_sha256_and_rejects_mismatch() {
    use zorya_photo::{sha256_hex, verify_model_artifact_with_override};

    let tmp = std::env::temp_dir().join(format!(
        "zorya_layer2_mesh_override_{}.onnx",
        std::process::id()
    ));
    let payload = b"synthetic-local-converted-mesh";
    std::fs::write(&tmp, payload).expect("write temp mesh");
    let valid_sha = sha256_hex(payload);

    assert_eq!(
        verify_model_artifact_with_override(
            &MEDIAPIPE_FACE_MESH_468_PROVENANCE,
            Some(&tmp),
            Some(&valid_sha)
        ),
        ModelArtifactStatus::Verified
    );

    let wrong_sha = "0".repeat(64);
    assert_eq!(
        verify_model_artifact_with_override(
            &MEDIAPIPE_FACE_MESH_468_PROVENANCE,
            Some(&tmp),
            Some(&wrong_sha)
        ),
        ModelArtifactStatus::HashMismatch
    );

    assert_eq!(
        verify_model_artifact_with_override(
            &MEDIAPIPE_FACE_MESH_468_PROVENANCE,
            Some(&tmp),
            Some("not-a-sha256")
        ),
        ModelArtifactStatus::UnverifiedHash
    );

    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn discover_local_ort_library_respects_precedence_and_fails_closed() {
    use zorya_photo::{discover_local_ort_library_with_env, OrtLibrarySource, OrtLibraryStatus};

    let tmp = std::env::temp_dir().join(format!("zorya_layer2_fake_ort_{}.so", std::process::id()));
    std::fs::write(&tmp, b"fake-dylib-bytes").expect("write fake dylib");

    let found_explicit = discover_local_ort_library_with_env(Some(&tmp), None, &[]);
    assert_eq!(found_explicit.status, OrtLibraryStatus::Found);
    assert_eq!(found_explicit.source, OrtLibrarySource::ExplicitConfig);

    let missing_explicit =
        discover_local_ort_library_with_env(Some(&tmp.join("missing.so")), Some(&tmp), &[]);
    assert_eq!(
        missing_explicit.status,
        OrtLibraryStatus::ConfiguredPathInvalid
    );
    assert_eq!(missing_explicit.source, OrtLibrarySource::ExplicitConfig);

    let found_env = discover_local_ort_library_with_env(None, Some(&tmp), &[]);
    assert_eq!(found_env.status, OrtLibraryStatus::Found);
    assert_eq!(found_env.source, OrtLibrarySource::EnvVar);

    let not_found = discover_local_ort_library_with_env(None, None, &["/nonexistent/libort.so"]);
    assert_eq!(not_found.status, OrtLibraryStatus::NotFound);
    assert_eq!(not_found.source, OrtLibrarySource::None);

    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn yunet_box_crop_and_face_mesh_parser_helpers_work_on_synthetic_data() {
    use zorya_photo::{
        crop_and_resize_rgb_roi, decode_yunet_top_face_box, parse_face_mesh_468_output,
        FACE_MESH_LANDMARK_COUNT,
    };

    let cls = [0.9_f32];
    let obj = [0.9_f32];
    let bbox = [0.5_f32, 0.5_f32, 0.0_f32, 0.0_f32];
    let box_out = decode_yunet_top_face_box(&[(&cls, &obj, &bbox, 8)], 8, 0.5)
        .expect("should decode top box");
    assert!(box_out[2] > 0.0 && box_out[3] > 0.0);

    let rgb = vec![128_u8; 32 * 32 * 3];
    let (roi, tensor) =
        crop_and_resize_rgb_roi(&rgb, 32, 32, [8.0, 8.0, 16.0, 16.0], 8).expect("crop ok");
    assert_eq!(tensor.len(), 8 * 8 * 3);
    assert!((tensor[0] - 128.0 / 255.0).abs() < 1e-4);

    let raw_mesh = vec![4.0_f32; FACE_MESH_LANDMARK_COUNT * 3];
    let mesh = parse_face_mesh_468_output(&raw_mesh, 8.0, roi, 32.0, 32.0).expect("mesh parsed");
    assert_eq!(mesh.landmarks().len(), FACE_MESH_LANDMARK_COUNT);
}

#[test]
fn built_in_calibration_and_atomic_report_writer_refuse_overwrite() {
    use zorya_photo::{
        built_in_synthetic_calibration_burst, load_layer2_calibration_fixture,
        write_layer2_report_json, Layer2CalibrationFixture, Layer2CalibrationFrameFixture,
    };

    let (burst_id, frames) = built_in_synthetic_calibration_burst();
    let config = Layer2AnalysisConfig {
        enabled: true,
        ..Layer2AnalysisConfig::default()
    };
    let report =
        evaluate_layer2_burst_landmarks(&burst_id, &frames, &config).expect("eval succeeds");
    assert_eq!(report.total_frames, 5);
    assert_eq!(report.kept_count, 3);
    assert_eq!(report.rejected_count, 2);

    let report_path = std::env::temp_dir().join(format!(
        "zorya_layer2_report_test_{}.json",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&report_path);
    write_layer2_report_json(&report, &report_path).expect("write report json");
    let err = write_layer2_report_json(&report, &report_path).expect_err("refuse overwrite");
    assert!(matches!(err, Layer2Error::OutputAlreadyExists(_)));
    let _ = std::fs::remove_file(&report_path);

    let fixture_path = std::env::temp_dir().join(format!(
        "zorya_layer2_fixture_test_{}.json",
        std::process::id()
    ));
    let fixture = Layer2CalibrationFixture {
        burst_id: String::from("custom-cal"),
        frames: vec![
            Layer2CalibrationFrameFixture {
                frame_id: String::from("c1"),
                path: String::from("synthetic/c1.raw"),
                left_ear: 0.2,
                right_ear: 0.2,
                yaw: 0.0,
                pitch: 0.0,
                roll: 0.0,
            },
            Layer2CalibrationFrameFixture {
                frame_id: String::from("c2"),
                path: String::from("synthetic/c2.raw"),
                left_ear: 0.05,
                right_ear: 0.05,
                yaw: 0.0,
                pitch: 0.0,
                roll: 0.0,
            },
        ],
    };
    std::fs::write(
        &fixture_path,
        serde_json::to_string(&fixture).expect("serialize fixture"),
    )
    .expect("write fixture");
    let (loaded_id, loaded_frames) =
        load_layer2_calibration_fixture(&fixture_path).expect("load fixture");
    assert_eq!(loaded_id, "custom-cal");
    assert_eq!(loaded_frames.len(), 2);
    let _ = std::fs::remove_file(&fixture_path);
}

#[cfg(feature = "layer2-ort")]
#[test]
fn cli_layer2_ort_synthetic_calibration_and_unverified_blocker() {
    let dir = std::env::temp_dir().join(format!("zorya_layer2_cli_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let report_path = dir.join("layer2_report.json");

    let output = std::process::Command::new(env!("CARGO_BIN_EXE_zorya-photo"))
        .arg(&dir)
        .arg("--layer2-simulate")
        .arg("--layer2-synthetic-calibration")
        .arg("--layer2-report-json")
        .arg(&report_path)
        .output()
        .expect("run layer2 synthetic CLI");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("Layer 2 Dry-Run Report"));
    assert!(stdout.contains("originals_untouched=true"));
    assert!(report_path.is_file());

    let live_output = std::process::Command::new(env!("CARGO_BIN_EXE_zorya-photo"))
        .arg(&dir)
        .arg("--layer2-simulate")
        .output()
        .expect("run layer2 live CLI");
    assert!(
        !live_output.status.success(),
        "live pipeline must fail closed without verified models"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
