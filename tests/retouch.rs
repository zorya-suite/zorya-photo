// PT-BR: Testes sintéticos de aceitação para o módulo Zorya Retouch (Incremento 1).
// EN-GB: Synthetic acceptance tests for the Zorya Retouch module (Increment 1).
// AI-CTX: Uses only synthetic RGB buffers and temp directories; zero client or personal data.

use std::path::PathBuf;
use std::process::Command;
use zorya_photo::{
    apply_retouch_to_rgb, decode_bmp_24, encode_bmp_24, evaluate_ai_suggestion_gate,
    plan_skin_retouch_dry_run, render_retouch_report_text, request_ai_suggestion,
    run_single_photo_retouch, undo_retouch_output, validate_env_var_name,
    validate_local_endpoint_url, validate_vault_path, write_retouch_report_json, AiProviderKind,
    AiSuggestionGateConfig, AiSuggestionGateStatus, CredentialSource, RetouchAdjustments,
    RetouchError, RetouchOptions, RetouchSuggestion, RetouchSuggestionProvider,
    RetouchSuggestionRequest, RgbImage, SkinRetouchDryRunPlan, SkinRetouchParams,
    SkinRetouchPipelinePolicy, SkinRetouchStage, SkinRetouchStageStatus, MAX_EXPOSURE_EV,
    MAX_SATURATION_DELTA, MAX_SHARPEN_AMOUNT, MAX_SKIN_SHINE_REDUCTION,
    MAX_SKIN_TEXTURE_PRESERVATION, MAX_SKIN_TONE_EVENNESS, MAX_TEMPERATURE_SHIFT, MAX_TINT_SHIFT,
    MIN_EXPOSURE_EV, MIN_SATURATION_DELTA, MIN_SHARPEN_AMOUNT, MIN_SKIN_SHINE_REDUCTION,
    MIN_SKIN_TEXTURE_PRESERVATION, MIN_SKIN_TONE_EVENNESS, MIN_TEMPERATURE_SHIFT, MIN_TINT_SHIFT,
    RETOUCH_RECIPE_SCHEMA_VERSION, RETOUCH_REPORT_SCHEMA_VERSION,
    RETOUCH_SKIN_DRY_RUN_SCHEMA_VERSION, SELECTIONS_SCHEMA_VERSION,
};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("zorya_retouch_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn synthetic_checkerboard_rgb(width: usize, height: usize) -> RgbImage {
    let mut pixels = Vec::with_capacity(width * height * 3);
    for y in 0..height {
        for x in 0..width {
            let v = if (x + y) % 2 == 0 { 90_u8 } else { 150_u8 };
            pixels.push(v);
            pixels.push(v.saturating_sub(10));
            pixels.push(v.saturating_add(10));
        }
    }
    RgbImage {
        width,
        height,
        pixels,
    }
}

struct MockProvider {
    id: &'static str,
    exposure_ev: f64,
}

impl RetouchSuggestionProvider for MockProvider {
    fn provider_id(&self) -> &str {
        self.id
    }

    fn suggest(
        &self,
        _request: &RetouchSuggestionRequest,
    ) -> Result<RetouchSuggestion, RetouchError> {
        Ok(RetouchSuggestion {
            provider_id: String::from(self.id),
            proposed_adjustments: RetouchAdjustments {
                exposure_ev: self.exposure_ev,
                temperature_shift: 0.2,
                tint_shift: 0.0,
                saturation_delta: 0.05,
                sharpen_amount: 0.1,
            },
            was_clamped: false,
            advisory_only: false,
            rationale: String::from("synthetic test proposal"),
        })
    }
}

#[test]
fn adjustments_are_neutral_by_default_clamped_and_reject_non_finite() {
    let neutral = RetouchAdjustments::default();
    assert!(neutral.is_neutral());
    let (clamped_neutral, was_clamped) = neutral.clamped().expect("valid neutral");
    assert_eq!(clamped_neutral, neutral);
    assert!(!was_clamped);

    let extreme = RetouchAdjustments {
        exposure_ev: 9.0,
        temperature_shift: -5.0,
        tint_shift: 4.0,
        saturation_delta: -2.0,
        sharpen_amount: 3.0,
    };
    let (clamped, was_clamped) = extreme.clamped().expect("clamp ok");
    assert!(was_clamped);
    assert_eq!(clamped.exposure_ev, MAX_EXPOSURE_EV);
    assert_eq!(clamped.temperature_shift, MIN_TEMPERATURE_SHIFT);
    assert_eq!(clamped.tint_shift, MAX_TINT_SHIFT);
    assert_eq!(clamped.saturation_delta, MIN_SATURATION_DELTA);
    assert_eq!(clamped.sharpen_amount, MAX_SHARPEN_AMOUNT);

    let neg = RetouchAdjustments {
        exposure_ev: -5.0,
        temperature_shift: 5.0,
        tint_shift: -5.0,
        saturation_delta: 5.0,
        sharpen_amount: -1.0,
    };
    let (clamped_neg, was_clamped_neg) = neg.clamped().expect("clamp neg ok");
    assert!(was_clamped_neg);
    assert_eq!(clamped_neg.exposure_ev, MIN_EXPOSURE_EV);
    assert_eq!(clamped_neg.temperature_shift, MAX_TEMPERATURE_SHIFT);
    assert_eq!(clamped_neg.tint_shift, MIN_TINT_SHIFT);
    assert_eq!(clamped_neg.saturation_delta, MAX_SATURATION_DELTA);
    assert_eq!(clamped_neg.sharpen_amount, MIN_SHARPEN_AMOUNT);

    let bad = RetouchAdjustments {
        exposure_ev: f64::NAN,
        ..Default::default()
    };
    assert!(matches!(
        bad.clamped(),
        Err(RetouchError::InvalidAdjustment(_))
    ));
}

#[test]
fn bmp_round_trip_and_neutral_retouch_preserve_pixels() {
    let img = synthetic_checkerboard_rgb(7, 5);
    let bytes = encode_bmp_24(&img).expect("encode bmp");
    let decoded = decode_bmp_24(&bytes).expect("decode bmp");
    assert_eq!(decoded, img);

    let untouched = apply_retouch_to_rgb(&img, &RetouchAdjustments::default());
    assert_eq!(untouched, img);
}

#[test]
fn single_photo_retouch_writes_copy_recipe_report_and_supports_undo() {
    let dir = temp_dir("flow");
    let src_path = dir.join("sample.bmp");
    let out_dir = dir.join("out");
    let report_path = dir.join("report.json");

    let img = synthetic_checkerboard_rgb(8, 8);
    let original_bytes = encode_bmp_24(&img).expect("encode synthetic bmp");
    std::fs::write(&src_path, &original_bytes).expect("write source bmp");

    // Refuses directory input (no batch processing).
    let dir_err = run_single_photo_retouch(&dir, &RetouchOptions::default())
        .expect_err("directory must be rejected");
    assert!(matches!(dir_err, RetouchError::NotASinglePhotoFile(_)));

    let opts = RetouchOptions {
        output_dir: Some(out_dir.clone()),
        adjustments: RetouchAdjustments {
            exposure_ev: 0.5,
            temperature_shift: 0.2,
            tint_shift: 0.0,
            saturation_delta: 0.1,
            sharpen_amount: 0.2,
        },
        selection_id: Some(String::from("sel-0001")),
        ai_gate: AiSuggestionGateConfig::default(),
    };

    let report = run_single_photo_retouch(&src_path, &opts).expect("retouch ok");
    assert_eq!(report.schema_version, RETOUCH_REPORT_SCHEMA_VERSION);
    assert!(!report.dry_run);
    assert!(report.original_file_untouched);
    assert!(report.before_after.delta.mean_luma_delta > 0.0);
    assert_eq!(report.recipe.schema_version, RETOUCH_RECIPE_SCHEMA_VERSION);
    assert_eq!(report.recipe.selection_id.as_deref(), Some("sel-0001"));
    assert_eq!(
        report.recipe.selections_schema_version.as_deref(),
        Some(SELECTIONS_SCHEMA_VERSION)
    );
    assert!(report.policy.single_photo_only);
    assert!(!report.policy.batch_processing_allowed);
    assert!(!report.policy.copied_presets_allowed);
    assert!(!report.policy.generative_alterations_allowed);
    assert!(!report.policy.face_eye_hand_alterations_allowed);
    assert_eq!(
        report.ai_suggestion_gate.status,
        AiSuggestionGateStatus::DisabledByDefault
    );

    // Original file is byte-for-byte unchanged.
    assert_eq!(std::fs::read(&src_path).expect("read src"), original_bytes);

    // Overwrite is refused.
    assert!(matches!(
        run_single_photo_retouch(&src_path, &opts),
        Err(RetouchError::OutputAlreadyExists(_))
    ));

    write_retouch_report_json(&report, &report_path).expect("write report");
    assert!(matches!(
        write_retouch_report_json(&report, &report_path),
        Err(RetouchError::OutputAlreadyExists(_))
    ));
    let text = render_retouch_report_text(&report);
    assert!(text.contains("Zorya Retouch Report"));
    assert!(text.contains("originals_untouched=true"));

    // Undo stack works in-memory.
    let mut recipe_copy = report.recipe.clone();
    assert!(recipe_copy.undo_last_step());
    assert!(recipe_copy.reverted);
    assert!(recipe_copy.applied_adjustments.is_neutral());

    // Undo output removes only generated copy and leaves original untouched.
    let recipe_path = out_dir.join(report.recipe_filename.expect("recipe filename"));
    let copy_path = out_dir.join(report.output_copy_filename.expect("copy filename"));
    assert!(copy_path.exists());
    let undo_report = undo_retouch_output(&recipe_path, &src_path).expect("undo ok");
    assert!(undo_report.copy_removed);
    assert!(undo_report.original_file_untouched);
    assert!(!copy_path.exists());
    assert_eq!(
        std::fs::read(&src_path).expect("src intact"),
        original_bytes
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ai_gate_validates_credentials_and_blocks_upload() {
    assert!(validate_env_var_name("ZORYA_AI_KEY").is_ok());
    assert!(validate_env_var_name("sk-123456").is_err());
    assert!(validate_env_var_name("AIzaSyFake").is_err());
    assert!(validate_env_var_name("lowercase").is_err());

    assert!(validate_local_endpoint_url("http://127.0.0.1:11434").is_ok());
    assert!(validate_local_endpoint_url("http://localhost:8080").is_ok());
    assert!(validate_local_endpoint_url("https://example.com").is_err());

    assert!(validate_vault_path(&PathBuf::from("/home/user/.config/zorya.key")).is_ok());
    assert!(validate_vault_path(&PathBuf::from("relative/path.key")).is_err());
    assert!(validate_vault_path(&PathBuf::from("/repo/.git/secret")).is_err());

    let default_gate = evaluate_ai_suggestion_gate(&AiSuggestionGateConfig::default(), |_| None);
    assert!(!default_gate.enabled);
    assert_eq!(
        default_gate.status,
        AiSuggestionGateStatus::DisabledByDefault
    );

    let upload_cfg = AiSuggestionGateConfig {
        enabled: true,
        provider: AiProviderKind::OpenAiCompatible,
        endpoint_url: None,
        credential_source: CredentialSource::EnvVar(String::from("ZORYA_AI_KEY")),
        allow_photo_upload: true,
    };
    let upload_gate = evaluate_ai_suggestion_gate(&upload_cfg, |_| Some(String::from("dummy")));
    assert_eq!(
        upload_gate.status,
        AiSuggestionGateStatus::BlockedPhotoUploadForbidden
    );

    let stats =
        zorya_photo::compute_photometric_stats(&[100_u8; 4 * 4 * 3], 4, 4).expect("stats computed");
    let req = RetouchSuggestionRequest {
        source_filename: String::from("sample.bmp"),
        photometric_stats: stats,
    };
    let provider = MockProvider {
        id: "mock-local",
        exposure_ev: 3.5,
    };

    // Disabled returns Ok(None).
    assert!(
        request_ai_suggestion(&AiSuggestionGateConfig::default(), &provider, &req, |_| {
            None
        })
        .expect("disabled ok")
        .is_none()
    );

    // Upload forbidden returns policy error.
    assert!(matches!(
        request_ai_suggestion(&upload_cfg, &provider, &req, |_| Some(String::from(
            "dummy"
        ))),
        Err(RetouchError::AiPolicyViolation(_))
    ));

    let local_cfg = AiSuggestionGateConfig {
        enabled: true,
        provider: AiProviderKind::LocalEndpoint,
        endpoint_url: Some(String::from("http://127.0.0.1:11434")),
        credential_source: CredentialSource::None,
        allow_photo_upload: false,
    };
    let local_res = request_ai_suggestion(&local_cfg, &provider, &req, |_| None);

    #[cfg(not(feature = "retouch-ai-suggestions"))]
    assert!(matches!(
        local_res,
        Err(RetouchError::AiFeatureGateDisabled)
    ));

    #[cfg(feature = "retouch-ai-suggestions")]
    {
        let suggestion = local_res.expect("local ok").expect("some suggestion");
        assert!(suggestion.was_clamped);
        assert!(suggestion.advisory_only);
        assert_eq!(suggestion.proposed_adjustments.exposure_ev, MAX_EXPOSURE_EV);

        let secret = "FAKE-UNIT-TEST-TOKEN-NOT-REAL";
        let env_cfg = AiSuggestionGateConfig {
            enabled: true,
            provider: AiProviderKind::GeminiCompatible,
            endpoint_url: None,
            credential_source: CredentialSource::EnvVar(String::from("ZORYA_AI_KEY")),
            allow_photo_upload: false,
        };
        let summary = evaluate_ai_suggestion_gate(&env_cfg, |k| {
            if k == "ZORYA_AI_KEY" {
                Some(String::from(secret))
            } else {
                None
            }
        });
        assert_eq!(summary.status, AiSuggestionGateStatus::ReadyUserCredential);
        let summary_json = serde_json::to_string(&summary).expect("serialize summary");
        assert!(!summary_json.contains(secret));
    }
}

#[test]
fn cli_retouch_end_to_end_and_undo() {
    let dir = temp_dir("cli");
    let src_path = dir.join("cli_sample.bmp");
    let out_dir = dir.join("out");
    let report_path = dir.join("cli_report.json");

    let img = synthetic_checkerboard_rgb(8, 8);
    let original_bytes = encode_bmp_24(&img).expect("encode bmp");
    std::fs::write(&src_path, &original_bytes).expect("write bmp");

    let bin = env!("CARGO_BIN_EXE_zorya-photo");

    // Directory input must fail.
    let dir_status = Command::new(bin)
        .arg(&dir)
        .arg("--retouch")
        .output()
        .expect("run cli");
    assert!(!dir_status.status.success());

    // Flag without --retouch must fail.
    let flag_status = Command::new(bin)
        .arg(&src_path)
        .arg("--retouch-exposure")
        .arg("0.2")
        .output()
        .expect("run cli");
    assert!(!flag_status.status.success());

    // Dry-run succeeds without creating output dir.
    let dry_out = Command::new(bin)
        .arg(&src_path)
        .arg("--retouch")
        .arg("--retouch-exposure")
        .arg("0.3")
        .arg("--json")
        .output()
        .expect("run cli dry-run");
    assert!(dry_out.status.success());
    assert!(!out_dir.exists());

    // Write copy + recipe + report.
    let run_out = Command::new(bin)
        .arg(&src_path)
        .arg("--retouch")
        .arg("--retouch-output-dir")
        .arg(&out_dir)
        .arg("--retouch-exposure")
        .arg("0.4")
        .arg("--retouch-selection-id")
        .arg("sel-cli-1")
        .arg("--retouch-report-json")
        .arg(&report_path)
        .output()
        .expect("run cli write");
    assert!(run_out.status.success());
    let copy_path = out_dir.join("cli_sample.retouch.bmp");
    let recipe_path = out_dir.join("cli_sample.retouch.recipe.json");
    assert!(copy_path.exists());
    assert!(recipe_path.exists());
    assert!(report_path.exists());

    // Undo removes generated copy and keeps original intact.
    let undo_out = Command::new(bin)
        .arg(&src_path)
        .arg("--retouch-undo")
        .arg(&recipe_path)
        .output()
        .expect("run cli undo");
    assert!(undo_out.status.success());
    assert!(!copy_path.exists());
    assert_eq!(
        std::fs::read(&src_path).expect("src intact"),
        original_bytes
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn skin_retouch_params_default_neutral_clamp_and_reject_non_finite() {
    let neutral = SkinRetouchParams::default();
    assert!(neutral.is_neutral());
    let (clamped_neutral, was_clamped) = neutral.clamped().expect("valid neutral skin params");
    assert_eq!(clamped_neutral, neutral);
    assert!(!was_clamped);
    assert_eq!(clamped_neutral.tone_evenness, MIN_SKIN_TONE_EVENNESS);
    assert_eq!(
        clamped_neutral.texture_preservation,
        MAX_SKIN_TEXTURE_PRESERVATION
    );
    assert_eq!(clamped_neutral.shine_reduction, MIN_SKIN_SHINE_REDUCTION);

    let over = SkinRetouchParams {
        tone_evenness: 0.90,
        texture_preservation: 0.10,
        shine_reduction: 0.85,
    };
    let (clamped_over, was_clamped_over) = over.clamped().expect("clamp over ok");
    assert!(was_clamped_over);
    assert_eq!(clamped_over.tone_evenness, MAX_SKIN_TONE_EVENNESS);
    assert_eq!(
        clamped_over.texture_preservation,
        MIN_SKIN_TEXTURE_PRESERVATION
    );
    assert_eq!(clamped_over.shine_reduction, MAX_SKIN_SHINE_REDUCTION);

    let under = SkinRetouchParams {
        tone_evenness: -0.5,
        texture_preservation: 2.0,
        shine_reduction: -0.3,
    };
    let (clamped_under, was_clamped_under) = under.clamped().expect("clamp under ok");
    assert!(was_clamped_under);
    assert_eq!(clamped_under.tone_evenness, MIN_SKIN_TONE_EVENNESS);
    assert_eq!(
        clamped_under.texture_preservation,
        MAX_SKIN_TEXTURE_PRESERVATION
    );
    assert_eq!(clamped_under.shine_reduction, MIN_SKIN_SHINE_REDUCTION);

    for bad in [
        SkinRetouchParams {
            tone_evenness: f64::NAN,
            ..Default::default()
        },
        SkinRetouchParams {
            texture_preservation: f64::INFINITY,
            ..Default::default()
        },
        SkinRetouchParams {
            shine_reduction: f64::NEG_INFINITY,
            ..Default::default()
        },
    ] {
        assert!(matches!(
            bad.clamped(),
            Err(RetouchError::InvalidAdjustment(_))
        ));
    }
}

#[test]
fn skin_retouch_pipeline_policy_fails_closed_on_any_unsafe_flag() {
    let default_policy = SkinRetouchPipelinePolicy::default();
    assert!(default_policy.validate().is_ok());
    assert!(default_policy.dry_run_only);
    assert!(default_policy.single_photo_only);
    assert!(default_policy.preserves_natural_texture);
    assert!(!default_policy.generative_smoothing_allowed);
    assert!(!default_policy.face_geometry_changes_allowed);
    assert!(!default_policy.biometric_identity_changes_allowed);
    assert!(!default_policy.writes_pixels_or_files);
    assert!(default_policy.original_file_untouched);

    let invalid_policies = [
        SkinRetouchPipelinePolicy {
            dry_run_only: false,
            ..Default::default()
        },
        SkinRetouchPipelinePolicy {
            single_photo_only: false,
            ..Default::default()
        },
        SkinRetouchPipelinePolicy {
            preserves_natural_texture: false,
            ..Default::default()
        },
        SkinRetouchPipelinePolicy {
            generative_smoothing_allowed: true,
            ..Default::default()
        },
        SkinRetouchPipelinePolicy {
            face_geometry_changes_allowed: true,
            ..Default::default()
        },
        SkinRetouchPipelinePolicy {
            biometric_identity_changes_allowed: true,
            ..Default::default()
        },
        SkinRetouchPipelinePolicy {
            writes_pixels_or_files: true,
            ..Default::default()
        },
        SkinRetouchPipelinePolicy {
            original_file_untouched: false,
            ..Default::default()
        },
    ];
    for policy in invalid_policies {
        assert!(matches!(
            policy.validate(),
            Err(RetouchError::InvalidAdjustment(_))
        ));
    }
}

#[test]
fn skin_retouch_dry_run_plan_is_deterministic_validates_inputs_and_round_trips_json() {
    let synthetic_sha_upper = "0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF0123456789ABCDEF";
    let synthetic_sha_lower = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
    let policy = SkinRetouchPipelinePolicy::default();

    // Rejects invalid filenames and SHA-256 values.
    for bad_name in ["", "   ", "../portrait.bmp", "sub/portrait.bmp", "a\\b.bmp"] {
        assert!(matches!(
            plan_skin_retouch_dry_run(
                bad_name,
                synthetic_sha_lower,
                &SkinRetouchParams::default(),
                &policy
            ),
            Err(RetouchError::InvalidAdjustment(_))
        ));
    }
    for bad_sha in [
        "",
        "not-a-sha256",
        "0123456789abcdef",
        "zzzz456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
    ] {
        assert!(matches!(
            plan_skin_retouch_dry_run(
                "synthetic_portrait.bmp",
                bad_sha,
                &SkinRetouchParams::default(),
                &policy
            ),
            Err(RetouchError::InvalidAdjustment(_))
        ));
    }

    // Neutral plan marks tone and shine stages as skipped_neutral.
    let neutral_plan = plan_skin_retouch_dry_run(
        "synthetic_portrait.bmp",
        synthetic_sha_upper,
        &SkinRetouchParams::default(),
        &policy,
    )
    .expect("neutral dry-run plan ok");
    assert_eq!(
        neutral_plan.schema_version,
        RETOUCH_SKIN_DRY_RUN_SCHEMA_VERSION
    );
    assert!(neutral_plan.dry_run);
    assert!(!neutral_plan.pixels_modified);
    assert!(!neutral_plan.files_written);
    assert!(!neutral_plan.was_clamped);
    assert_eq!(neutral_plan.source_sha256, synthetic_sha_lower);
    assert_eq!(neutral_plan.stages.len(), 6);
    assert_eq!(
        neutral_plan.stages[0].stage,
        SkinRetouchStage::ValidateInputAndPolicy
    );
    assert_eq!(
        neutral_plan.stages[2].status,
        SkinRetouchStageStatus::SkippedNeutral
    );
    assert_eq!(
        neutral_plan.stages[3].status,
        SkinRetouchStageStatus::PlannedDryRun
    );
    assert_eq!(
        neutral_plan.stages[4].status,
        SkinRetouchStageStatus::SkippedNeutral
    );
    assert_eq!(
        neutral_plan.stages[5].stage,
        SkinRetouchStage::EmitDryRunPlan
    );

    // Deterministic plan_id regardless of SHA-256 hex casing.
    let active_params = SkinRetouchParams {
        tone_evenness: 0.40,
        texture_preservation: 0.65,
        shine_reduction: 0.15,
    };
    let plan_a = plan_skin_retouch_dry_run(
        "synthetic_portrait.bmp",
        synthetic_sha_upper,
        &active_params,
        &policy,
    )
    .expect("active plan a ok");
    let plan_b = plan_skin_retouch_dry_run(
        "synthetic_portrait.bmp",
        synthetic_sha_lower,
        &active_params,
        &policy,
    )
    .expect("active plan b ok");
    assert_eq!(plan_a.plan_id, plan_b.plan_id);
    assert!(plan_a.was_clamped);
    assert_eq!(plan_a.applied_params.tone_evenness, MAX_SKIN_TONE_EVENNESS);
    assert_eq!(
        plan_a.applied_params.texture_preservation,
        MIN_SKIN_TEXTURE_PRESERVATION
    );
    assert_eq!(plan_a.applied_params.shine_reduction, 0.15);
    assert_eq!(
        plan_a.stages[2].status,
        SkinRetouchStageStatus::PlannedDryRun
    );
    assert_eq!(
        plan_a.stages[4].status,
        SkinRetouchStageStatus::PlannedDryRun
    );

    let json = serde_json::to_string_pretty(&plan_a).expect("serialize dry-run plan");
    let decoded: SkinRetouchDryRunPlan =
        serde_json::from_str(&json).expect("deserialize dry-run plan");
    assert_eq!(decoded, plan_a);
}
