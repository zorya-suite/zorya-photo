use zorya_photo::{
    dispatch_colab_job, evaluate_colab_consent, is_colab_offload_feature_enabled,
    validate_colab_config, validate_colab_control_csv, validate_colab_manifest,
    validate_safe_relative_path, BatchEgressAuthorization, ColabConsentRecord, ColabJobInputItem,
    ColabJobManifest, ColabOffloadConfig, ColabOffloadError, ColabReceiptStatus, ColabTaskKind,
    ColabWorker, ContentClassification, DisabledColabWorker, DryRunColabWorker,
    COLAB_OFFLOAD_SCHEMA_VERSION,
};

const VALID_SHA256: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn valid_config() -> ColabOffloadConfig {
    ColabOffloadConfig {
        enabled: true,
        endpoint_url: "https://colab-worker.example.invalid/v1".to_string(),
        auth_token_env_var: Some("ZORYA_COLAB_TOKEN".to_string()),
        ephemeral_no_retention: true,
        max_batch_items: 10,
        max_payload_bytes: 10_000,
        job_timeout_secs: 600,
    }
}

fn synthetic_manifest() -> ColabJobManifest {
    ColabJobManifest {
        schema_version: COLAB_OFFLOAD_SCHEMA_VERSION.to_string(),
        job_id: "job-synth-001".to_string(),
        batch_id: "batch-synth-001".to_string(),
        task: ColabTaskKind::SyntheticBenchmark,
        items: vec![ColabJobInputItem {
            relative_path: "frames/synth_001.jpg".to_string(),
            byte_size: 1_024,
            sha256_hex: VALID_SHA256.to_string(),
            content_class: ContentClassification::Synthetic,
        }],
        synthetic_only: true,
        dry_run: true,
    }
}

fn restricted_consent(batch_id: &str, expires_at: Option<u64>) -> ColabConsentRecord {
    ColabConsentRecord {
        authorization: BatchEgressAuthorization {
            batch_id: batch_id.to_string(),
            explicit_operator_opt_in: true,
            allowed_content_classes: vec![ContentClassification::ClientPhoto],
        },
        acknowledge_third_party_cloud: true,
        target_runtime_label: "colab-t4".to_string(),
        expires_at_unix_secs: expires_at,
    }
}

#[test]
fn defaults_fail_closed_and_redact_debug() {
    let default_cfg = ColabOffloadConfig::default();
    assert!(!default_cfg.enabled);
    assert!(!default_cfg.ephemeral_no_retention);
    assert!(default_cfg.auth_token_env_var.is_none());

    let leaky = ColabOffloadConfig {
        endpoint_url: "https://user:pass@colab.example.invalid/?token=secret123".to_string(),
        auth_token_env_var: Some("sk-not-a-var-name".to_string()),
        ..valid_config()
    };
    let dbg = format!("{leaky:?}");
    assert!(!dbg.contains("secret123"));
    assert!(!dbg.contains("user:pass"));
    assert!(!dbg.contains("sk-not-a-var-name"));
    assert!(dbg.contains("[REDACTED_URL]"));
    assert!(dbg.contains("[REDACTED]"));
}

#[test]
fn config_validation_rejects_insecure_urls_secrets_and_zero_limits() {
    let cfg = valid_config();
    assert!(validate_colab_config(&cfg).is_ok());

    let http_non_loopback = ColabOffloadConfig {
        endpoint_url: "http://colab.example.invalid".to_string(),
        ..cfg.clone()
    };
    assert!(matches!(
        validate_colab_config(&http_non_loopback),
        Err(ColabOffloadError::InvalidEndpoint(_))
    ));

    let with_query = ColabOffloadConfig {
        endpoint_url: "https://colab.example.invalid/run?foo=bar".to_string(),
        ..cfg.clone()
    };
    assert!(matches!(
        validate_colab_config(&with_query),
        Err(ColabOffloadError::InvalidEndpoint(_))
    ));

    let raw_key = ColabOffloadConfig {
        auth_token_env_var: Some("sk-test-raw-key".to_string()),
        ..cfg.clone()
    };
    assert!(matches!(
        validate_colab_config(&raw_key),
        Err(ColabOffloadError::InvalidConfig(_))
    ));

    let zero_items = ColabOffloadConfig {
        max_batch_items: 0,
        ..cfg.clone()
    };
    assert!(matches!(
        validate_colab_config(&zero_items),
        Err(ColabOffloadError::InvalidConfig(_))
    ));

    let zero_bytes = ColabOffloadConfig {
        max_payload_bytes: 0,
        ..cfg.clone()
    };
    assert!(matches!(
        validate_colab_config(&zero_bytes),
        Err(ColabOffloadError::InvalidConfig(_))
    ));

    let zero_timeout = ColabOffloadConfig {
        job_timeout_secs: 0,
        ..cfg
    };
    assert!(matches!(
        validate_colab_config(&zero_timeout),
        Err(ColabOffloadError::InvalidConfig(_))
    ));
}

#[test]
fn relative_path_validation_blocks_traversal_and_absolute_paths() {
    assert!(validate_safe_relative_path("frames/synth_001.jpg").is_ok());
    assert!(validate_safe_relative_path("a/b/c.bin").is_ok());

    for bad in [
        "",
        "/etc/passwd",
        "frames/",
        "../secret.jpg",
        "frames/../secret.jpg",
        "frames/./a.jpg",
        "frames//a.jpg",
        "frames\\a.jpg",
        "C:/Windows/System32",
        "frames/a\0.jpg",
    ] {
        assert!(
            matches!(
                validate_safe_relative_path(bad),
                Err(ColabOffloadError::InvalidRelativePath(_))
            ),
            "expected rejection for path {bad:?}"
        );
    }
}

#[test]
fn manifest_validation_enforces_schema_uniqueness_checksum_and_limits() {
    let cfg = valid_config();
    let manifest = synthetic_manifest();
    assert_eq!(validate_colab_manifest(&manifest, &cfg), Ok(1_024));

    let roundtrip: ColabJobManifest =
        serde_json::from_str(&serde_json::to_string(&manifest).expect("serialize"))
            .expect("deserialize");
    assert_eq!(roundtrip, manifest);

    let bad_schema = ColabJobManifest {
        schema_version: "unknown.v0".to_string(),
        ..manifest.clone()
    };
    assert!(matches!(
        validate_colab_manifest(&bad_schema, &cfg),
        Err(ColabOffloadError::InvalidManifest(_))
    ));

    let dup_path = ColabJobManifest {
        items: vec![manifest.items[0].clone(), manifest.items[0].clone()],
        ..manifest.clone()
    };
    assert!(matches!(
        validate_colab_manifest(&dup_path, &cfg),
        Err(ColabOffloadError::InvalidManifest(_))
    ));

    let bad_checksum = ColabJobManifest {
        items: vec![ColabJobInputItem {
            sha256_hex: "not-a-sha256".to_string(),
            ..manifest.items[0].clone()
        }],
        ..manifest.clone()
    };
    assert_eq!(
        validate_colab_manifest(&bad_checksum, &cfg),
        Err(ColabOffloadError::InvalidChecksum)
    );

    let too_many = ColabOffloadConfig {
        max_batch_items: 1,
        ..cfg.clone()
    };
    let two_items = ColabJobManifest {
        items: vec![
            manifest.items[0].clone(),
            ColabJobInputItem {
                relative_path: "frames/synth_002.jpg".to_string(),
                ..manifest.items[0].clone()
            },
        ],
        ..manifest.clone()
    };
    assert_eq!(
        validate_colab_manifest(&two_items, &too_many),
        Err(ColabOffloadError::BatchTooLarge {
            items: 2,
            max_items: 1
        })
    );

    let too_large = ColabJobManifest {
        items: vec![ColabJobInputItem {
            byte_size: cfg.max_payload_bytes + 1,
            ..manifest.items[0].clone()
        }],
        ..manifest.clone()
    };
    assert_eq!(
        validate_colab_manifest(&too_large, &cfg),
        Err(ColabOffloadError::PayloadTooLarge {
            bytes: cfg.max_payload_bytes + 1,
            max_bytes: cfg.max_payload_bytes
        })
    );

    let inconsistent_synth = ColabJobManifest {
        items: vec![ColabJobInputItem {
            content_class: ContentClassification::Public,
            ..manifest.items[0].clone()
        }],
        synthetic_only: true,
        ..manifest
    };
    assert!(matches!(
        validate_colab_manifest(&inconsistent_synth, &cfg),
        Err(ColabOffloadError::InvalidManifest(_))
    ));
}

#[test]
fn consent_blocks_restricted_content_unless_all_guards_pass() {
    let cfg = valid_config();
    let restricted_manifest = ColabJobManifest {
        synthetic_only: false,
        items: vec![ColabJobInputItem {
            relative_path: "frames/restricted_marker.bin".to_string(),
            byte_size: 256,
            sha256_hex: VALID_SHA256.to_string(),
            content_class: ContentClassification::ClientPhoto,
        }],
        ..synthetic_manifest()
    };

    // Missing consent record
    assert!(matches!(
        evaluate_colab_consent(&cfg, &restricted_manifest, None, 1_000),
        Err(ColabOffloadError::ConsentDenied { .. })
    ));

    // Retention enabled (ephemeral_no_retention == false)
    let retaining_cfg = ColabOffloadConfig {
        ephemeral_no_retention: false,
        ..cfg.clone()
    };
    let valid_consent = restricted_consent("batch-synth-001", Some(2_000));
    assert!(matches!(
        evaluate_colab_consent(
            &retaining_cfg,
            &restricted_manifest,
            Some(&valid_consent),
            1_000
        ),
        Err(ColabOffloadError::ConsentDenied { .. })
    ));

    // Missing third-party cloud acknowledgment
    let no_ack = ColabConsentRecord {
        acknowledge_third_party_cloud: false,
        ..valid_consent.clone()
    };
    assert!(matches!(
        evaluate_colab_consent(&cfg, &restricted_manifest, Some(&no_ack), 1_000),
        Err(ColabOffloadError::ConsentDenied { .. })
    ));

    // Expired consent
    assert_eq!(
        evaluate_colab_consent(&cfg, &restricted_manifest, Some(&valid_consent), 2_000),
        Err(ColabOffloadError::ConsentExpired {
            now_unix_secs: 2_000,
            expires_at_unix_secs: 2_000
        })
    );

    // Mismatched batch_id
    let wrong_batch = restricted_consent("other-batch", Some(2_000));
    assert!(matches!(
        evaluate_colab_consent(&cfg, &restricted_manifest, Some(&wrong_batch), 1_000),
        Err(ColabOffloadError::InvalidConsent(_))
    ));

    // All explicit conditions met
    assert!(
        evaluate_colab_consent(&cfg, &restricted_manifest, Some(&valid_consent), 1_000).is_ok()
    );
}

#[test]
fn dispatch_and_workers_respect_compile_and_runtime_gates() {
    let cfg = valid_config();
    let manifest = synthetic_manifest();

    let disabled_err = DisabledColabWorker
        .submit_job(&cfg, &manifest, None, 1_000)
        .expect_err("disabled worker must fail closed");

    let dispatch_res = dispatch_colab_job(&DryRunColabWorker, &cfg, &manifest, None, 1_000);

    if is_colab_offload_feature_enabled() {
        assert_eq!(disabled_err, ColabOffloadError::RuntimeDisabled);

        let receipt = dispatch_res.expect("dry-run dispatch succeeds with feature enabled");
        assert_eq!(receipt.status, ColabReceiptStatus::DryRunApproved);
        assert!(!receipt.remote_dispatched);
        assert!(receipt.synthetic_only);
        assert_eq!(receipt.items_accepted, 1);
        assert_eq!(receipt.total_bytes, 1_024);

        let runtime_off = ColabOffloadConfig {
            enabled: false,
            ..cfg.clone()
        };
        assert_eq!(
            dispatch_colab_job(&DryRunColabWorker, &runtime_off, &manifest, None, 1_000),
            Err(ColabOffloadError::RuntimeDisabled)
        );

        let non_dry = ColabJobManifest {
            dry_run: false,
            ..manifest
        };
        assert!(matches!(
            dispatch_colab_job(&DryRunColabWorker, &cfg, &non_dry, None, 1_000),
            Err(ColabOffloadError::InvalidManifest(_))
        ));
    } else {
        assert_eq!(disabled_err, ColabOffloadError::FeatureGateDisabled);
        assert_eq!(dispatch_res, Err(ColabOffloadError::FeatureGateDisabled));
    }
}

#[test]
fn control_csv_validation_fails_closed_on_invalid_paths_and_malformed_input() {
    let valid_csv =
        "id,relative_path,note\n1,frames/synth_001.jpg,ok\n2,\"frames/synth_002.jpg\",ok\n";
    let paths = validate_colab_control_csv(valid_csv).expect("valid synthetic control CSV");
    assert_eq!(
        paths,
        vec![
            "frames/synth_001.jpg".to_string(),
            "frames/synth_002.jpg".to_string(),
        ]
    );

    // Invalid path after a valid row must abort fail-closed without partial output.
    for bad_path in [
        "",
        "/etc/passwd",
        "../secret.jpg",
        "frames/../escape.jpg",
        "frames/./dot.jpg",
        "frames//double.jpg",
        "frames/",
        "frames\\backslash.jpg",
        "C:/Windows/System32",
        "frames/bad\0name.jpg",
    ] {
        let csv = format!("id,relative_path\n1,frames/synth_001.jpg\n2,{bad_path}\n");
        let err = validate_colab_control_csv(&csv)
            .expect_err(&format!("expected fail-closed error for {bad_path:?}"));
        assert!(
            matches!(err, ColabOffloadError::InvalidRelativePath(_)),
            "expected InvalidRelativePath for {bad_path:?}, got {err:?}"
        );
    }

    // Empty CSV, missing header column, header-only, missing row column, duplicate path.
    for bad_csv in [
        "",
        "   \n\t\n",
        "id,path\n1,frames/synth_001.jpg\n",
        "id,relative_path\n",
        "id,relative_path\n1\n",
        "id,relative_path\n1,frames/synth_001.jpg\n2,frames/synth_001.jpg\n",
    ] {
        assert!(
            matches!(
                validate_colab_control_csv(bad_csv),
                Err(ColabOffloadError::InvalidManifest(_))
            ),
            "expected InvalidManifest for malformed CSV {bad_csv:?}"
        );
    }
}
