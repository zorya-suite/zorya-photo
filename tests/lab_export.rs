use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use zorya_photo::{
    build_darktable_batch_contract, fnv1a_64, normalize_extension, run_lab_batch_export,
    validate_darktable_batch_contract, validate_darktable_policy, write_darktable_contract,
    DarktableIntegrationPolicy, DarktableOutputFormat, EvaluatedPhoto, LabExportError,
    LabExportMode, LabExportOptions, PhotoCandidate, RejectionReason, SelectionDecision,
    SelectionReport, DARKTABLE_CONTRACT_SCHEMA_VERSION,
};

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "zorya_photo_dt_contract_{label}_{}_{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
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

fn make_candidate(path: PathBuf, ext: Option<&str>, byte_size: u64) -> PhotoCandidate {
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    PhotoCandidate {
        path,
        file_name,
        extension: ext.map(normalize_extension),
        byte_size,
        favorite: false,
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

#[test]
fn offline_dry_run_lab_batch_builds_valid_darktable_contract_without_creating_dirs() {
    let root = TempDir::new("dry_run");
    let src_a = root.path().join("shot_01.jpg");
    let src_rej = root.path().join("notes.txt");
    let lab_out = root.path().join("lab_batch_never_created");
    let dt_out = root.path().join("dt_out_never_created");

    fs::write(&src_a, b"synthetic-frame-01").expect("write synthetic frame");
    fs::write(&src_rej, b"ignore").expect("write rejected file");

    let report = make_report(vec![
        EvaluatedPhoto {
            candidate: make_candidate(src_a.clone(), Some("jpg"), 18),
            decision: SelectionDecision::Keep,
            overridden_rejection_reasons: Vec::new(),
        },
        EvaluatedPhoto {
            candidate: make_candidate(src_rej, Some("txt"), 6),
            decision: SelectionDecision::Reject(vec![RejectionReason::UnsupportedExtension]),
            overridden_rejection_reasons: Vec::new(),
        },
    ]);

    let batch = run_lab_batch_export(
        &report,
        &LabExportOptions {
            output_dir: lab_out.clone(),
            mode: LabExportMode::Copy,
            prefix: Some(String::from("dt_")),
            dry_run: true,
        },
    )
    .expect("run lab dry-run");

    let policy = DarktableIntegrationPolicy::default();
    let contract =
        build_darktable_batch_contract(&batch, &dt_out, DarktableOutputFormat::Tiff, &policy)
            .expect("build contract");

    assert!(!lab_out.exists(), "lab dry-run must not create output dir");
    assert!(
        !dt_out.exists(),
        "contract builder must not create darktable output dir"
    );
    assert_eq!(contract.schema_version, DARKTABLE_CONTRACT_SCHEMA_VERSION);
    assert!(contract.offline_only);
    assert!(!contract.executes_external_binary);
    assert!(contract.source_lab_dry_run);
    assert_eq!(contract.total_jobs, 1);
    assert_eq!(contract.skipped_items, 0);
    assert_eq!(contract.jobs[0].source_path, src_a);
    assert_eq!(
        contract.jobs[0].prepared_input_path,
        lab_out.join("dt_shot_01.jpg")
    );
    assert_eq!(
        contract.jobs[0].expected_output_path,
        dt_out.join("dt_shot_01.tif")
    );
    assert!(contract.jobs[0]
        .planned_args
        .windows(2)
        .any(|p| p[0] == "--library" && p[1] == ":memory:"));
    assert!(contract.jobs[0]
        .planned_args
        .windows(2)
        .any(|p| p[0] == "--out-ext" && p[1] == "tif"));
}

#[test]
fn exported_batch_preserves_checksums_skips_non_ready_and_disambiguates_collisions() {
    let root = TempDir::new("exported_collisions");
    let sub_a = root.path().join("a");
    let sub_b = root.path().join("b");
    let lab_out = root.path().join("lab_out");
    let dt_out = root.path().join("dt_out");
    fs::create_dir_all(&sub_a).expect("create sub_a");
    fs::create_dir_all(&sub_b).expect("create sub_b");
    fs::create_dir_all(&lab_out).expect("create lab_out");

    let file_a = sub_a.join("frame.jpg");
    let file_b = sub_b.join("frame.jpg");
    let file_skipped = sub_a.join("already.jpg");
    let payload_a = b"synthetic-alpha";
    let payload_b = b"synthetic-bravo";

    fs::write(&file_a, payload_a).expect("write file_a");
    fs::write(&file_b, payload_b).expect("write file_b");
    fs::write(&file_skipped, b"synthetic-existing").expect("write file_skipped");
    fs::write(lab_out.join("already.jpg"), b"sentinel").expect("write sentinel");

    let report = make_report(vec![
        EvaluatedPhoto {
            candidate: make_candidate(file_a, Some("jpg"), payload_a.len() as u64),
            decision: SelectionDecision::Keep,
            overridden_rejection_reasons: Vec::new(),
        },
        EvaluatedPhoto {
            candidate: make_candidate(file_b, Some("jpg"), payload_b.len() as u64),
            decision: SelectionDecision::Keep,
            overridden_rejection_reasons: Vec::new(),
        },
        EvaluatedPhoto {
            candidate: make_candidate(file_skipped, Some("jpg"), 18),
            decision: SelectionDecision::Keep,
            overridden_rejection_reasons: Vec::new(),
        },
    ]);

    let batch = run_lab_batch_export(
        &report,
        &LabExportOptions {
            output_dir: lab_out.clone(),
            mode: LabExportMode::Copy,
            prefix: None,
            dry_run: false,
        },
    )
    .expect("run batch export");

    let mut contract = build_darktable_batch_contract(
        &batch,
        &dt_out,
        DarktableOutputFormat::Jpeg,
        &DarktableIntegrationPolicy::default(),
    )
    .expect("build contract");

    assert_eq!(contract.total_jobs, 2);
    assert_eq!(contract.skipped_items, 1);
    assert_eq!(
        contract.jobs[0].input_fnv1a_64.as_deref(),
        Some(format!("{:#018x}", fnv1a_64(payload_a)).as_str())
    );
    assert_eq!(
        contract.jobs[1].input_fnv1a_64.as_deref(),
        Some(format!("{:#018x}", fnv1a_64(payload_b)).as_str())
    );

    // Ensure duplicate output collisions are also caught by the validator.
    contract.jobs[1].expected_output_path = contract.jobs[0].expected_output_path.clone();
    assert!(matches!(
        validate_darktable_batch_contract(&contract),
        Err(LabExportError::InvalidDarktableContract(_))
    ));

    // Confirm atomic write guards on a valid contract.
    let valid_contract = build_darktable_batch_contract(
        &batch,
        &dt_out,
        DarktableOutputFormat::Png,
        &DarktableIntegrationPolicy::default(),
    )
    .expect("rebuild valid contract");
    let contract_path = root.path().join("darktable_contract.json");
    let written = write_darktable_contract(&valid_contract, &contract_path).expect("write json");
    assert_eq!(written, 2);

    let parsed: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&contract_path).unwrap()).expect("parse json");
    assert_eq!(parsed["schema_version"], DARKTABLE_CONTRACT_SCHEMA_VERSION);
    assert_eq!(parsed["offline_only"], true);
    assert_eq!(parsed["executes_external_binary"], false);
    assert_eq!(parsed["output_format"], "png");
    assert_eq!(parsed["total_jobs"], 2);

    assert!(matches!(
        write_darktable_contract(&valid_contract, &contract_path),
        Err(LabExportError::TargetAlreadyExists(_))
    ));
    let missing_parent = root.path().join("missing").join("contract.json");
    assert!(matches!(
        write_darktable_contract(&valid_contract, &missing_parent),
        Err(LabExportError::MissingParentDirectory(_))
    ));
}

#[test]
fn policy_and_validator_reject_unsafe_flags_paths_and_mutations() {
    assert!(matches!(
        validate_darktable_policy(&DarktableIntegrationPolicy {
            allow_network: true,
            ..Default::default()
        }),
        Err(LabExportError::InvalidDarktablePolicy(_))
    ));
    assert!(matches!(
        validate_darktable_policy(&DarktableIntegrationPolicy {
            allow_overwrite: true,
            ..Default::default()
        }),
        Err(LabExportError::InvalidDarktablePolicy(_))
    ));
    assert!(matches!(
        validate_darktable_policy(&DarktableIntegrationPolicy {
            execute_binary: true,
            ..Default::default()
        }),
        Err(LabExportError::InvalidDarktablePolicy(_))
    ));

    let root = TempDir::new("unsafe_paths");
    let src = root.path().join("photo.jpg");
    fs::write(&src, b"synthetic").expect("write photo");

    let report = make_report(vec![EvaluatedPhoto {
        candidate: make_candidate(src, Some("jpg"), 9),
        decision: SelectionDecision::Keep,
        overridden_rejection_reasons: Vec::new(),
    }]);
    let batch = run_lab_batch_export(
        &report,
        &LabExportOptions {
            output_dir: root.path().join("lab_out"),
            mode: LabExportMode::Copy,
            prefix: None,
            dry_run: true,
        },
    )
    .expect("run dry run");

    let policy = DarktableIntegrationPolicy::default();
    assert!(matches!(
        build_darktable_batch_contract(
            &batch,
            Path::new("safe/../escape"),
            DarktableOutputFormat::Jpeg,
            &policy
        ),
        Err(LabExportError::UnsafeDarktablePath(_))
    ));
    assert!(matches!(
        build_darktable_batch_contract(
            &batch,
            Path::new("/tmp/catalog.lrcat"),
            DarktableOutputFormat::Jpeg,
            &policy
        ),
        Err(LabExportError::UnsafeDarktablePath(_))
    ));
    assert!(matches!(
        build_darktable_batch_contract(
            &batch,
            Path::new("/tmp/darktable/library.db"),
            DarktableOutputFormat::Jpeg,
            &policy
        ),
        Err(LabExportError::UnsafeDarktablePath(_))
    ));

    let valid = build_darktable_batch_contract(
        &batch,
        &root.path().join("dt_out"),
        DarktableOutputFormat::Jpeg,
        &policy,
    )
    .expect("build valid contract");

    let mut bad_schema = valid.clone();
    bad_schema.schema_version = String::from("wrong.version");
    assert!(matches!(
        validate_darktable_batch_contract(&bad_schema),
        Err(LabExportError::InvalidDarktableContract(_))
    ));

    let mut bad_exec = valid.clone();
    bad_exec.executes_external_binary = true;
    assert!(matches!(
        validate_darktable_batch_contract(&bad_exec),
        Err(LabExportError::InvalidDarktableContract(_))
    ));

    let mut bad_overwrite = valid.clone();
    bad_overwrite.jobs[0].expected_output_path = bad_overwrite.jobs[0].prepared_input_path.clone();
    assert!(matches!(
        validate_darktable_batch_contract(&bad_overwrite),
        Err(LabExportError::InvalidDarktableContract(_))
    ));

    let mut bad_library = valid;
    bad_library.jobs[0].planned_args.retain(|a| a != ":memory:");
    assert!(matches!(
        validate_darktable_batch_contract(&bad_library),
        Err(LabExportError::InvalidDarktableContract(_))
    ));
}
