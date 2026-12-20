// PT-BR: Testes sintéticos de aceitação da Camada 1 (sem ML) para agrupamento de rajadas,
// similaridade perceptual/histograma/bordas, seleção do melhor quadro, simulação dry-run,
// gate de ML adiado e CLI ponta a ponta.
// EN-GB: Synthetic acceptance tests for Layer 1 (no-ML) covering burst clustering,
// perceptual/histogram/edge similarity, best-pick selection, dry-run simulation,
// deferred ML gate and end-to-end CLI execution.
// AI-CTX: Uses exclusively synthetic in-memory luma buffers and synthetic JPEGs; zero real photos.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use zorya_photo::{
    analyze_layer1_frames, compute_dhash_64, compute_edge_signature, compute_luma_histogram,
    compute_phash_64, edge_cosine_similarity, execute_or_simulate_kept_copies, fnv1a_64,
    hamming_distance_u64, histogram_intersection, render_layer1_report_text, BurstCullError,
    BurstFrameDecisionStatus, BurstRejectionReason, CopyPlanStatus, Layer1BurstConfig,
    Layer1FrameInput,
};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

fn unique_temp_dir(prefix: &str) -> PathBuf {
    let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let dir =
        std::env::temp_dir().join(format!("zorya-photo-{prefix}-{}-{seq}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

// PT-BR: Gera um padrão sintético estruturado 32x32 com nitidez controlável.
// EN-GB: Generates a structured 32x32 synthetic pattern with controllable sharpness.
// AI-CTX: High sharpness uses strong alternating contrast; blur averages neighboring pixels.
fn make_synthetic_scene(width: usize, height: usize, variant: u8, blur_passes: usize) -> Vec<u8> {
    let mut buf = vec![0_u8; width * height];
    for y in 0..height {
        for x in 0..width {
            let val = match variant {
                // Base scene A: clear macro luminance gradient + quadrant blocks + fine local detail.
                0 => {
                    let grad =
                        (x as f64 / width as f64) * 140.0 + (y as f64 / height as f64) * 40.0;
                    let block = if x > width / 2 && y < height / 2 {
                        50.0
                    } else if x < width / 4 && y > height / 2 {
                        -25.0
                    } else {
                        0.0
                    };
                    let detail: f64 = if (x + y) % 2 == 0 { 12.0 } else { -12.0 };
                    (20.0 + grad + block + detail).clamp(0.0, 255.0) as u8
                }
                // Distinct scene B: inverted/orthogonal vertical stripes.
                _ => {
                    let stripe: f64 = if (x / 4) % 2 == 0 { 230.0 } else { 25.0 };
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

#[test]
fn millisecond_burst_clustering_respects_configurable_threshold() {
    let scene = make_synthetic_scene(32, 32, 0, 0);
    let frames = vec![
        Layer1FrameInput::from_luma(
            PathBuf::from("shoot/IMG_0001.jpg"),
            1000,
            Some("2026:12:20 12:00:00.100"),
            None,
            &scene,
            32,
            32,
        ),
        Layer1FrameInput::from_luma(
            PathBuf::from("shoot/IMG_0002.jpg"),
            1000,
            Some("2026:12:20 12:00:00.450"),
            None,
            &scene,
            32,
            32,
        ),
        Layer1FrameInput::from_luma(
            PathBuf::from("shoot/IMG_0003.jpg"),
            1000,
            Some("2026:12:20 12:00:01.200"),
            None,
            &scene,
            32,
            32,
        ),
    ];

    // Gap 1 = 350ms, Gap 2 = 750ms -> 1 cluster with 1000ms threshold.
    let wide = Layer1BurstConfig {
        burst_max_gap_ms: 1_000,
        ..Layer1BurstConfig::default()
    };
    let report_wide = analyze_layer1_frames(&frames, &wide).expect("wide config valid");
    assert_eq!(report_wide.timestamp_cluster_count, 1);
    assert_eq!(report_wide.group_count, 1);
    assert_eq!(report_wide.kept_count, 1);
    assert_eq!(report_wide.rejected_count, 2);

    // Tightening threshold to 500ms splits frame 3 into its own cluster.
    let tight = Layer1BurstConfig {
        burst_max_gap_ms: 500,
        ..Layer1BurstConfig::default()
    };
    let report_tight = analyze_layer1_frames(&frames, &tight).expect("tight config valid");
    assert_eq!(report_tight.timestamp_cluster_count, 2);
    assert_eq!(report_tight.group_count, 2);
    assert_eq!(report_tight.kept_count, 2);
    assert_eq!(report_tight.rejected_count, 1);
}

#[test]
fn perceptual_hash_histogram_and_edge_similarity_split_distinct_neighbor() {
    let scene_a_sharp = make_synthetic_scene(32, 32, 0, 0);
    let scene_a_soft = make_synthetic_scene(32, 32, 0, 1);
    let scene_b = make_synthetic_scene(32, 32, 1, 0);

    // Verify primitive invariants directly.
    let dhash_a1 = compute_dhash_64(&scene_a_sharp, 32, 32).unwrap();
    let dhash_a2 = compute_dhash_64(&scene_a_soft, 32, 32).unwrap();
    let dhash_b = compute_dhash_64(&scene_b, 32, 32).unwrap();
    assert!(hamming_distance_u64(dhash_a1, dhash_a2) <= 10);
    assert!(hamming_distance_u64(dhash_a1, dhash_b) > 10);

    let phash_a1 = compute_phash_64(&scene_a_sharp, 32, 32).unwrap();
    let phash_a2 = compute_phash_64(&scene_a_soft, 32, 32).unwrap();
    let phash_b = compute_phash_64(&scene_b, 32, 32).unwrap();
    assert!(hamming_distance_u64(phash_a1, phash_a2) <= 12);
    assert!(hamming_distance_u64(phash_a1, phash_b) > 12);

    let hist_a1 = compute_luma_histogram(&scene_a_sharp).unwrap();
    let hist_b = compute_luma_histogram(&scene_b).unwrap();
    assert!((histogram_intersection(&hist_a1, &hist_a1) - 1.0).abs() < 1e-6);
    assert!(histogram_intersection(&hist_a1, &hist_b) < 0.99);

    let edge_a1 = compute_edge_signature(&scene_a_sharp, 32, 32).unwrap();
    let edge_a2 = compute_edge_signature(&scene_a_soft, 32, 32).unwrap();
    let edge_b = compute_edge_signature(&scene_b, 32, 32).unwrap();
    let edge_sim_same = edge_cosine_similarity(&edge_a1, &edge_a2);
    let edge_sim_diff = edge_cosine_similarity(&edge_a1, &edge_b);
    assert!(edge_sim_same >= 0.75);
    assert!(edge_sim_diff < edge_sim_same);

    let frames = vec![
        Layer1FrameInput::from_luma(
            PathBuf::from("burst/A_soft.jpg"),
            1000,
            Some("2026:12:20 12:00:00.100"),
            None,
            &scene_a_soft,
            32,
            32,
        ),
        Layer1FrameInput::from_luma(
            PathBuf::from("burst/A_sharp.jpg"),
            1000,
            Some("2026:12:20 12:00:00.250"),
            None,
            &scene_a_sharp,
            32,
            32,
        ),
        Layer1FrameInput::from_luma(
            PathBuf::from("burst/B_distinct.jpg"),
            1000,
            Some("2026:12:20 12:00:00.400"),
            None,
            &scene_b,
            32,
            32,
        ),
    ];

    let report =
        analyze_layer1_frames(&frames, &Layer1BurstConfig::default()).expect("analysis succeeds");
    assert_eq!(report.timestamp_cluster_count, 1);
    assert_eq!(report.group_count, 2);
    assert_eq!(report.kept_count, 2);
    assert_eq!(report.rejected_count, 1);
    assert_eq!(
        report.groups[0].best_pick_path,
        PathBuf::from("burst/A_sharp.jpg")
    );
    assert_eq!(
        report.groups[1].best_pick_path,
        PathBuf::from("burst/B_distinct.jpg")
    );
}

#[test]
fn best_pick_selection_and_explainable_report_detail_rejection_reasons() {
    let blurry = make_synthetic_scene(32, 32, 0, 3);
    let medium = make_synthetic_scene(32, 32, 0, 1);
    let sharp = make_synthetic_scene(32, 32, 0, 0);

    let frames = vec![
        Layer1FrameInput::from_luma(
            PathBuf::from("set/frame_blurry.jpg"),
            1200,
            Some("2026:12:20 12:00:00.000"),
            None,
            &blurry,
            32,
            32,
        ),
        Layer1FrameInput::from_luma(
            PathBuf::from("set/frame_sharp.jpg"),
            1200,
            Some("2026:12:20 12:00:00.150"),
            None,
            &sharp,
            32,
            32,
        ),
        Layer1FrameInput::from_luma(
            PathBuf::from("set/frame_medium.jpg"),
            1200,
            Some("2026:12:20 12:00:00.300"),
            None,
            &medium,
            32,
            32,
        ),
    ];

    let config = Layer1BurstConfig {
        max_dhash_distance: 20,
        max_phash_distance: 24,
        min_histogram_similarity: 0.40,
        min_edge_similarity: 0.40,
        ..Layer1BurstConfig::default()
    };
    let report = analyze_layer1_frames(&frames, &config).expect("analysis succeeds");
    assert_eq!(report.group_count, 1);
    assert_eq!(report.kept_count, 1);
    assert_eq!(report.rejected_count, 2);

    let group = &report.groups[0];
    assert_eq!(group.best_pick_path, PathBuf::from("set/frame_sharp.jpg"));
    assert_eq!(group.neighbor_comparisons.len(), 2);

    for frame in &group.frames {
        if frame.path == Path::new("set/frame_sharp.jpg") {
            assert_eq!(frame.status, BurstFrameDecisionStatus::Kept);
            assert!(frame.rejection_reasons.is_empty());
            assert!(frame.explanation.contains("kept as best pick"));
        } else {
            assert_eq!(frame.status, BurstFrameDecisionStatus::Rejected);
            assert!(frame
                .rejection_reasons
                .contains(&BurstRejectionReason::NearDuplicateOfBestPick));
            assert!(frame
                .rejection_reasons
                .contains(&BurstRejectionReason::LowerFocusThanBestPick));
            assert!(frame.explanation.contains("frame_sharp.jpg"));
        }
    }

    assert_eq!(
        report
            .rejection_reason_counts
            .get("NearDuplicateOfBestPick")
            .copied(),
        Some(2)
    );
    assert_eq!(
        report
            .rejection_reason_counts
            .get("LowerFocusThanBestPick")
            .copied(),
        Some(2)
    );

    let text = render_layer1_report_text(&report);
    assert!(text.contains("ML Gate: enabled=false | status=deferred"));
    assert!(text.contains("[KEEP] set/frame_sharp.jpg"));
    assert!(text.contains("[REJECT] set/frame_blurry.jpg"));
    assert!(text.contains("LowerFocusThanBestPick"));
}

#[test]
fn ml_gate_remains_disabled_and_rejects_opt_in() {
    let report = analyze_layer1_frames(&[], &Layer1BurstConfig::default()).expect("default valid");
    assert!(!report.ml_gate.enabled);
    assert_eq!(report.ml_gate.status, "deferred");
    assert_eq!(report.ml_gate.models, vec!["face", "eye", "pose"]);

    let bad = Layer1BurstConfig {
        enable_ml_face_eye_pose: true,
        ..Layer1BurstConfig::default()
    };
    let err = analyze_layer1_frames(&[], &bad).expect_err("ML gate must reject activation");
    assert!(matches!(err, BurstCullError::MlModelsDeferred));
}

#[test]
fn dry_run_and_non_destructive_copy_preserve_originals() {
    let root = unique_temp_dir("layer1-copy");
    let src_dir = root.join("src");
    let copy_dir = root.join("kept_out");
    fs::create_dir_all(&src_dir).expect("create src dir");

    let sharp_path = src_dir.join("IMG_0002.jpg");
    let blurry_path = src_dir.join("IMG_0001.jpg");
    let sharp_bytes = b"synthetic-sharp-bytes".to_vec();
    let blurry_bytes = b"synthetic-blurry-bytes".to_vec();
    fs::write(&sharp_path, &sharp_bytes).expect("write sharp");
    fs::write(&blurry_path, &blurry_bytes).expect("write blurry");

    let sharp_hash = fnv1a_64(&sharp_bytes);
    let blurry_hash = fnv1a_64(&blurry_bytes);

    let scene_sharp = make_synthetic_scene(32, 32, 0, 0);
    let scene_blurry = make_synthetic_scene(32, 32, 0, 2);
    let frames = vec![
        Layer1FrameInput::from_luma(
            blurry_path.clone(),
            blurry_bytes.len() as u64,
            Some("2026:12:20 12:00:00.100"),
            None,
            &scene_blurry,
            32,
            32,
        ),
        Layer1FrameInput::from_luma(
            sharp_path.clone(),
            sharp_bytes.len() as u64,
            Some("2026:12:20 12:00:00.250"),
            None,
            &scene_sharp,
            32,
            32,
        ),
    ];

    // 1. Dry-run simulation: copy_dir must NOT be created.
    let dry_cfg = Layer1BurstConfig {
        dry_run: true,
        copy_kept_dir: Some(copy_dir.clone()),
        max_dhash_distance: 20,
        max_phash_distance: 24,
        min_histogram_similarity: 0.40,
        min_edge_similarity: 0.40,
        ..Layer1BurstConfig::default()
    };
    let mut report = analyze_layer1_frames(&frames, &dry_cfg).expect("analyze");
    execute_or_simulate_kept_copies(&mut report, &dry_cfg).expect("dry-run simulate");
    assert!(!copy_dir.exists(), "dry-run must not create output dir");
    assert_eq!(report.copy_plan.len(), 1);
    assert_eq!(report.copy_plan[0].status, CopyPlanStatus::Planned);
    assert_eq!(report.copy_plan[0].source_path, sharp_path);

    // 2. Real non-destructive copy: only best pick is copied; originals stay intact.
    let exec_cfg = Layer1BurstConfig {
        dry_run: false,
        ..dry_cfg.clone()
    };
    execute_or_simulate_kept_copies(&mut report, &exec_cfg).expect("execute copy");
    assert!(copy_dir.join("IMG_0002.jpg").is_file());
    assert!(!copy_dir.join("IMG_0001.jpg").exists());
    assert_eq!(report.copy_plan[0].status, CopyPlanStatus::Copied);
    assert_eq!(fnv1a_64(&fs::read(&sharp_path).unwrap()), sharp_hash);
    assert_eq!(fnv1a_64(&fs::read(&blurry_path).unwrap()), blurry_hash);

    // 3. Re-running skips existing destination without overwriting.
    execute_or_simulate_kept_copies(&mut report, &exec_cfg).expect("second copy");
    assert_eq!(report.copy_plan[0].status, CopyPlanStatus::SkippedExisting);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn cli_layer1_dry_run_and_execute_copy_end_to_end() {
    let root = unique_temp_dir("layer1-cli");
    let src_dir = root.join("photos");
    let out_dir = root.join("kept");
    let report_json = root.join("layer1_report.json");
    fs::create_dir_all(&src_dir).expect("create photos dir");

    // Minimal valid synthetic 8x8 grayscale JPEG bytes (flat).
    let flat_jpeg: Vec<u8> = vec![
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00, 0x00,
        0x01, 0x00, 0x01, 0x00, 0x00, 0xFF, 0xDB, 0x00, 0x43, 0x00, 1, 127, 127, 127, 127, 127,
        127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127,
        127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127,
        127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127, 127,
        127, 127, 127, 127, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x08, 0x00, 0x08, 0x01, 0x01, 0x11,
        0x00, 0xFF, 0xC4, 0x00, 0x14, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xC4, 0x00, 0x15, 0x10, 0x01, 0x01,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x01, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00, 0x1F, 0xFF, 0xD9,
    ];
    fs::write(src_dir.join("shot_01.jpg"), &flat_jpeg).expect("write shot_01");

    let bin = env!("CARGO_BIN_EXE_zorya-photo");
    let dry_out = Command::new(bin)
        .arg(&src_dir)
        .arg("--layer1-burst-cull")
        .arg("--burst-max-gap-ms")
        .arg("800")
        .arg("--layer1-copy-dir")
        .arg(&out_dir)
        .arg("--layer1-report-json")
        .arg(&report_json)
        .output()
        .expect("run zorya-photo dry-run");
    assert!(
        dry_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&dry_out.stderr)
    );
    assert!(!out_dir.exists(), "dry-run CLI must not create copy dir");
    let parsed: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&report_json).unwrap()).unwrap();
    assert_eq!(parsed["ml_gate"]["enabled"], false);
    assert_eq!(parsed["ml_gate"]["status"], "deferred");
    assert_eq!(parsed["kept_count"], 1);
    assert_eq!(parsed["config"]["dry_run"], true);

    let exec_out = Command::new(bin)
        .arg(&src_dir)
        .arg("--layer1-burst-cull")
        .arg("--layer1-copy-dir")
        .arg(&out_dir)
        .arg("--layer1-execute-copy")
        .output()
        .expect("run zorya-photo execute copy");
    assert!(
        exec_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&exec_out.stderr)
    );
    assert!(out_dir.join("shot_01.jpg").is_file());
    assert_eq!(fs::read(src_dir.join("shot_01.jpg")).unwrap(), flat_jpeg);

    let _ = fs::remove_dir_all(&root);
}
