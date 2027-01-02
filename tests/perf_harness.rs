use std::fs;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use zorya_photo::{
    parse_nvidia_smi_csv, parse_proc_self_status, render_perf_report_text, write_perf_report_json,
    BudgetStatus, LocalPerfHarness, PerfBudget, PerfHarnessError, PerfHarnessReport,
    StaticVramProbe, VramSample, PERF_HARNESS_SCHEMA_VERSION,
};

fn unique_temp_path(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock after epoch")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "zorya_perf_harness_{label}_{}_{nanos}.json",
        std::process::id()
    ))
}

#[test]
fn rejects_empty_run_id_and_stage_name() {
    assert!(matches!(
        LocalPerfHarness::new("   "),
        Err(PerfHarnessError::EmptyRunId)
    ));

    let mut harness = LocalPerfHarness::new("synthetic-empty-stage").expect("valid run id");
    let err = harness
        .measure_stage("", 1, || Ok::<_, ()>(()))
        .expect_err("empty stage name must fail");
    assert!(matches!(err, PerfHarnessError::EmptyStageName));
}

#[test]
fn captures_timing_ram_vram_and_propagates_stage_error() {
    let probe = StaticVramProbe::new(vec![
        VramSample {
            used_bytes: Some(512 * 1024 * 1024),
            total_bytes: Some(4096 * 1024 * 1024),
            source: "synthetic_probe".to_string(),
        },
        VramSample {
            used_bytes: Some(768 * 1024 * 1024),
            total_bytes: Some(4096 * 1024 * 1024),
            source: "synthetic_probe".to_string(),
        },
        VramSample {
            used_bytes: Some(768 * 1024 * 1024),
            total_bytes: Some(4096 * 1024 * 1024),
            source: "synthetic_probe".to_string(),
        },
        VramSample {
            used_bytes: Some(640 * 1024 * 1024),
            total_bytes: Some(4096 * 1024 * 1024),
            source: "synthetic_probe".to_string(),
        },
    ]);

    let mut harness =
        LocalPerfHarness::with_vram_probe("synthetic-nitro-run", probe).expect("valid harness");

    let stage1 = harness
        .measure_stage("decode_batch", 10, || {
            std::thread::sleep(Duration::from_millis(5));
            Ok::<usize, &'static str>(10)
        })
        .expect("harness valid")
        .expect("stage ok");
    assert_eq!(stage1, 10);

    let stage2 = harness
        .measure_stage("intentional_fail", 0, || Err::<(), &'static str>("boom"))
        .expect("harness valid");
    assert_eq!(stage2, Err("boom"));

    let report = harness.finish(None).expect("report built");
    assert_eq!(report.schema_version, PERF_HARNESS_SCHEMA_VERSION);
    assert!(!report.network_egress);
    assert_eq!(report.stages.len(), 2);
    assert!(report.total_duration_ms >= report.stages[0].duration_ms);
    assert!(report.stages[0].throughput_items_per_sec.is_some());
    assert_eq!(report.stages[0].vram_delta_bytes, Some(256 * 1024 * 1024));
    assert_eq!(report.stages[1].vram_delta_bytes, Some(-128 * 1024 * 1024));
    assert_eq!(report.peak_vram_used_bytes, Some(768 * 1024 * 1024));
    assert_eq!(report.budget_status, BudgetStatus::NotConfigured);

    let text = render_perf_report_text(&report);
    assert!(text.contains("run_id=synthetic-nitro-run"));
    assert!(text.contains("network_egress=false"));
    assert!(text.contains("stage=decode_batch"));
    assert!(text.contains("stage=intentional_fail"));
}

#[test]
fn noop_vram_probe_reports_unavailable_honestly() {
    let mut harness = LocalPerfHarness::new("synthetic-noop-vram").expect("valid harness");
    let _ = harness
        .measure_stage("noop_stage", 1, || Ok::<_, ()>(()))
        .expect("harness valid");

    let report = harness
        .finish(Some(&PerfBudget {
            max_duration_ms: Some(10_000.0),
            max_peak_rss_bytes: None,
            max_vram_used_bytes: Some(1024),
        }))
        .expect("finish ok");

    assert_eq!(report.stages[0].vram_before.source, "unavailable");
    assert_eq!(report.stages[0].vram_delta_bytes, None);
    assert_eq!(report.peak_vram_used_bytes, None);
    match report.budget_status {
        BudgetStatus::Fail { violations } => {
            assert_eq!(violations.len(), 1);
            assert!(violations[0].contains("unavailable"));
        }
        other => panic!("expected Fail budget status, got {other:?}"),
    }
}

#[test]
fn validates_budget_bounds_and_pass_fail() {
    let mut harness = LocalPerfHarness::new("synthetic-bad-budget").expect("valid harness");
    let _ = harness
        .measure_stage("work", 1, || Ok::<_, ()>(()))
        .expect("harness valid");
    let err = harness
        .finish(Some(&PerfBudget {
            max_duration_ms: Some(-1.0),
            ..PerfBudget::default()
        }))
        .expect_err("negative budget must fail");
    assert!(matches!(
        err,
        PerfHarnessError::InvalidDurationBudget { .. }
    ));

    let mut pass_harness = LocalPerfHarness::new("synthetic-pass-budget").expect("valid harness");
    let _ = pass_harness
        .measure_stage("work", 1, || Ok::<_, ()>(()))
        .expect("harness valid");
    let report = pass_harness
        .finish(Some(&PerfBudget {
            max_duration_ms: Some(60_000.0),
            max_peak_rss_bytes: Some(u64::MAX),
            max_vram_used_bytes: None,
        }))
        .expect("finish ok");
    assert_eq!(report.budget_status, BudgetStatus::Pass);
}

#[test]
fn parses_proc_self_status_and_nvidia_smi_csv() {
    let proc_sample = "Name:\tzorya-photo\nVmHWM:\t   2048 kB\nVmRSS:\t   1024 kB\n";
    let mem = parse_proc_self_status(proc_sample);
    assert_eq!(mem.source, "proc_self_status");
    assert_eq!(mem.rss_bytes, Some(1024 * 1024));
    assert_eq!(mem.peak_rss_bytes, Some(2048 * 1024));

    let missing = parse_proc_self_status("Name:\tzorya-photo\nThreads:\t1\n");
    assert_eq!(missing.source, "unavailable");

    let vram = parse_nvidia_smi_csv(" 1536 , 4096 ").expect("valid csv");
    assert_eq!(vram.source, "nvidia_smi_csv");
    assert_eq!(vram.used_bytes, Some(1536 * 1024 * 1024));
    assert_eq!(vram.total_bytes, Some(4096 * 1024 * 1024));

    assert!(matches!(
        parse_nvidia_smi_csv("bad"),
        Err(PerfHarnessError::MalformedNvidiaSmiCsv { .. })
    ));
    assert!(matches!(
        parse_nvidia_smi_csv("5000, 4096"),
        Err(PerfHarnessError::VramUsedExceedsTotal { .. })
    ));
    assert!(matches!(
        parse_nvidia_smi_csv("18446744073709551615, 18446744073709551615"),
        Err(PerfHarnessError::VramOverflow)
    ));
}

fn assert_f64_close(actual: f64, expected: f64, field: &str) {
    assert!(
        actual.is_finite() && expected.is_finite(),
        "{field} must be finite (actual={actual}, expected={expected})"
    );
    let tol = 1e-12_f64 * actual.abs().max(expected.abs()).max(1e-6);
    assert!(
        (actual - expected).abs() <= tol,
        "{field} mismatch after JSON round-trip: actual={actual:?}, expected={expected:?}, tol={tol:?}"
    );
}

#[test]
fn writes_json_report_atomically_without_overwriting() {
    let path = unique_temp_path("write_no_overwrite");
    let mut harness = LocalPerfHarness::new("synthetic-json-io").expect("valid harness");
    let _ = harness
        .measure_stage("noop", 2, || Ok::<_, ()>(()))
        .expect("harness valid");
    let report = harness.finish(None).expect("finish ok");

    write_perf_report_json(&path, &report).expect("initial write succeeds");
    let second = write_perf_report_json(&path, &report);
    assert!(matches!(
        second,
        Err(PerfHarnessError::OutputAlreadyExists { .. })
    ));

    let raw = fs::read_to_string(&path).expect("read written json");
    let decoded: PerfHarnessReport = serde_json::from_str(&raw).expect("valid json round-trip");

    // serde_json float round-trips can differ by 1 ULP on sub-millisecond durations.
    assert_eq!(decoded.schema_version, report.schema_version);
    assert_eq!(decoded.run_id, report.run_id);
    assert_eq!(decoded.host_os, report.host_os);
    assert_eq!(decoded.host_arch, report.host_arch);
    assert_eq!(decoded.network_egress, report.network_egress);
    assert_eq!(decoded.peak_rss_bytes, report.peak_rss_bytes);
    assert_eq!(decoded.peak_vram_used_bytes, report.peak_vram_used_bytes);
    assert_eq!(decoded.budget_status, report.budget_status);
    assert_f64_close(
        decoded.total_duration_ms,
        report.total_duration_ms,
        "total_duration_ms",
    );

    assert_eq!(decoded.stages.len(), report.stages.len());
    for (idx, (actual, expected)) in decoded.stages.iter().zip(report.stages.iter()).enumerate() {
        assert_eq!(actual.name, expected.name);
        assert_eq!(actual.items_processed, expected.items_processed);
        assert_eq!(actual.ram_before, expected.ram_before);
        assert_eq!(actual.ram_after, expected.ram_after);
        assert_eq!(actual.ram_delta_bytes, expected.ram_delta_bytes);
        assert_eq!(actual.vram_before, expected.vram_before);
        assert_eq!(actual.vram_after, expected.vram_after);
        assert_eq!(actual.vram_delta_bytes, expected.vram_delta_bytes);
        assert_f64_close(
            actual.duration_ms,
            expected.duration_ms,
            &format!("stages[{idx}].duration_ms"),
        );
        match (
            actual.throughput_items_per_sec,
            expected.throughput_items_per_sec,
        ) {
            (Some(a), Some(e)) => {
                assert_f64_close(a, e, &format!("stages[{idx}].throughput_items_per_sec"))
            }
            (None, None) => {}
            (a, e) => panic!(
                "stages[{idx}].throughput_items_per_sec mismatch: actual={a:?}, expected={e:?}"
            ),
        }
    }

    let _ = fs::remove_file(&path);
}
