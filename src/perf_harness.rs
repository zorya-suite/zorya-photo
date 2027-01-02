//! Local telemetry harness for measuring wall-clock time, RAM, and VRAM.
//!
//! Designed for offline local runs (e.g., Acer Nitro 5 calibration) with zero
//! network egress, no external crate additions, and honest `unavailable`
//! reporting when a platform sensor is not present.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Schema version for serialized performance harness reports.
pub const PERF_HARNESS_SCHEMA_VERSION: &str = "zorya.perf_harness.v1";

const BYTES_PER_KIB: u64 = 1024;
const BYTES_PER_MIB: u64 = 1024 * 1024;

/// Errors returned by telemetry harness validation, parsing, or output writing.
#[derive(Debug, Error)]
pub enum PerfHarnessError {
    #[error("run_id must not be empty")]
    EmptyRunId,
    #[error("stage name must not be empty")]
    EmptyStageName,
    #[error("invalid max_duration_ms budget: must be finite and non-negative (got {value})")]
    InvalidDurationBudget { value: f64 },
    #[error("malformed nvidia-smi CSV line: {line}")]
    MalformedNvidiaSmiCsv { line: String },
    #[error("VRAM reading overflow while converting MiB to bytes")]
    VramOverflow,
    #[error("VRAM used ({used_bytes} bytes) exceeds total ({total_bytes} bytes)")]
    VramUsedExceedsTotal { used_bytes: u64, total_bytes: u64 },
    #[error("report path already exists (refusing to overwrite): {path}")]
    OutputAlreadyExists { path: PathBuf },
    #[error("failed to serialize telemetry report: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("I/O error writing telemetry report to {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Process memory snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemorySample {
    pub rss_bytes: Option<u64>,
    pub peak_rss_bytes: Option<u64>,
    pub source: String,
}

impl MemorySample {
    /// Returns an explicit unavailable sample when OS memory metrics cannot be read.
    pub fn unavailable() -> Self {
        Self {
            rss_bytes: None,
            peak_rss_bytes: None,
            source: "unavailable".to_string(),
        }
    }
}

/// GPU VRAM snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VramSample {
    pub used_bytes: Option<u64>,
    pub total_bytes: Option<u64>,
    pub source: String,
}

impl VramSample {
    /// Returns an explicit unavailable sample when no GPU probe is configured or available.
    pub fn unavailable() -> Self {
        Self {
            used_bytes: None,
            total_bytes: None,
            source: "unavailable".to_string(),
        }
    }
}

/// Pluggable VRAM probe interface so callers stay offline and subprocess-free by default.
pub trait VramProbe {
    fn sample(&mut self) -> VramSample;
}

/// Default no-op VRAM probe that never spawns external commands.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoopVramProbe;

impl VramProbe for NoopVramProbe {
    fn sample(&mut self) -> VramSample {
        VramSample::unavailable()
    }
}

/// Deterministic VRAM probe for synthetic tests and calibration fixtures.
#[derive(Debug, Clone)]
pub struct StaticVramProbe {
    samples: Vec<VramSample>,
    cursor: usize,
}

impl StaticVramProbe {
    /// Creates a probe returning `samples` in order, repeating the last sample once exhausted.
    pub fn new(samples: Vec<VramSample>) -> Self {
        Self { samples, cursor: 0 }
    }
}

impl VramProbe for StaticVramProbe {
    fn sample(&mut self) -> VramSample {
        if self.samples.is_empty() {
            return VramSample::unavailable();
        }
        let idx = self.cursor.min(self.samples.len() - 1);
        let sample = self.samples[idx].clone();
        if self.cursor + 1 < self.samples.len() {
            self.cursor += 1;
        }
        sample
    }
}

/// Telemetry captured for a single named pipeline stage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TelemetryStage {
    pub name: String,
    pub duration_ms: f64,
    pub items_processed: usize,
    pub throughput_items_per_sec: Option<f64>,
    pub ram_before: MemorySample,
    pub ram_after: MemorySample,
    pub ram_delta_bytes: Option<i64>,
    pub vram_before: VramSample,
    pub vram_after: VramSample,
    pub vram_delta_bytes: Option<i64>,
}

/// Optional upper-bound budgets evaluated when finalizing a harness report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct PerfBudget {
    pub max_duration_ms: Option<f64>,
    pub max_peak_rss_bytes: Option<u64>,
    pub max_vram_used_bytes: Option<u64>,
}

impl PerfBudget {
    /// Validates that floating-point thresholds are finite and non-negative.
    pub fn validate(&self) -> Result<(), PerfHarnessError> {
        if let Some(max_ms) = self.max_duration_ms {
            if !max_ms.is_finite() || max_ms < 0.0 {
                return Err(PerfHarnessError::InvalidDurationBudget { value: max_ms });
            }
        }
        Ok(())
    }
}

/// Budget evaluation outcome for a finished telemetry run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum BudgetStatus {
    NotConfigured,
    Pass,
    Fail { violations: Vec<String> },
}

/// Serialized telemetry report produced by [`LocalPerfHarness`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerfHarnessReport {
    pub schema_version: String,
    pub run_id: String,
    pub host_os: String,
    pub host_arch: String,
    pub network_egress: bool,
    pub stages: Vec<TelemetryStage>,
    pub total_duration_ms: f64,
    pub peak_rss_bytes: Option<u64>,
    pub peak_vram_used_bytes: Option<u64>,
    pub budget_status: BudgetStatus,
}

/// Local telemetry harness that records time, RAM, and VRAM across named stages.
pub struct LocalPerfHarness<P: VramProbe = NoopVramProbe> {
    run_id: String,
    vram_probe: P,
    stages: Vec<TelemetryStage>,
}

impl LocalPerfHarness<NoopVramProbe> {
    /// Creates a harness with the default no-op VRAM probe (no subprocesses spawned).
    pub fn new(run_id: impl Into<String>) -> Result<Self, PerfHarnessError> {
        Self::with_vram_probe(run_id, NoopVramProbe)
    }
}

impl<P: VramProbe> LocalPerfHarness<P> {
    /// Creates a harness using a caller-supplied [`VramProbe`].
    pub fn with_vram_probe(
        run_id: impl Into<String>,
        vram_probe: P,
    ) -> Result<Self, PerfHarnessError> {
        let run_id = run_id.into();
        if run_id.trim().is_empty() {
            return Err(PerfHarnessError::EmptyRunId);
        }
        Ok(Self {
            run_id,
            vram_probe,
            stages: Vec::new(),
        })
    }

    /// Runs `f`, capturing wall-clock duration, RAM, and VRAM before and after execution.
    ///
    /// Note: if `f` returns an error, the stage is still recorded so callers retain telemetry
    /// for failed runs before propagating the error.
    pub fn measure_stage<T, E, F>(
        &mut self,
        name: impl Into<String>,
        items_processed: usize,
        f: F,
    ) -> Result<Result<T, E>, PerfHarnessError>
    where
        F: FnOnce() -> Result<T, E>,
    {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(PerfHarnessError::EmptyStageName);
        }

        let ram_before = sample_process_memory();
        let vram_before = self.vram_probe.sample();
        let start = Instant::now();
        let result = f();
        let duration_ms = start.elapsed().as_secs_f64() * 1000.0;
        let ram_after = sample_process_memory();
        let vram_after = self.vram_probe.sample();

        let throughput_items_per_sec = if items_processed > 0 && duration_ms > 0.0 {
            Some(items_processed as f64 / (duration_ms / 1000.0))
        } else {
            None
        };

        let ram_delta_bytes = signed_delta(ram_before.rss_bytes, ram_after.rss_bytes);
        let vram_delta_bytes = signed_delta(vram_before.used_bytes, vram_after.used_bytes);

        self.stages.push(TelemetryStage {
            name,
            duration_ms,
            items_processed,
            throughput_items_per_sec,
            ram_before,
            ram_after,
            ram_delta_bytes,
            vram_before,
            vram_after,
            vram_delta_bytes,
        });

        Ok(result)
    }

    /// Finalizes the run into a [`PerfHarnessReport`], optionally checking against `budget`.
    pub fn finish(
        self,
        budget: Option<&PerfBudget>,
    ) -> Result<PerfHarnessReport, PerfHarnessError> {
        let total_duration_ms = self.stages.iter().map(|s| s.duration_ms).sum();
        let peak_rss_bytes = self
            .stages
            .iter()
            .flat_map(|s| {
                [
                    s.ram_before.peak_rss_bytes,
                    s.ram_after.peak_rss_bytes,
                    s.ram_before.rss_bytes,
                    s.ram_after.rss_bytes,
                ]
            })
            .flatten()
            .max();
        let peak_vram_used_bytes = self
            .stages
            .iter()
            .flat_map(|s| [s.vram_before.used_bytes, s.vram_after.used_bytes])
            .flatten()
            .max();

        let budget_status = match budget {
            None => BudgetStatus::NotConfigured,
            Some(b) => {
                b.validate()?;
                evaluate_budget(b, total_duration_ms, peak_rss_bytes, peak_vram_used_bytes)
            }
        };

        Ok(PerfHarnessReport {
            schema_version: PERF_HARNESS_SCHEMA_VERSION.to_string(),
            run_id: self.run_id,
            host_os: std::env::consts::OS.to_string(),
            host_arch: std::env::consts::ARCH.to_string(),
            network_egress: false,
            stages: self.stages,
            total_duration_ms,
            peak_rss_bytes,
            peak_vram_used_bytes,
            budget_status,
        })
    }
}

/// Samples current process RSS and peak RSS (HWM) when supported by the host OS.
pub fn sample_process_memory() -> MemorySample {
    #[cfg(target_os = "linux")]
    {
        if let Ok(contents) = fs::read_to_string("/proc/self/status") {
            return parse_proc_self_status(&contents);
        }
        MemorySample::unavailable()
    }
    #[cfg(not(target_os = "linux"))]
    {
        MemorySample::unavailable()
    }
}

/// Parses Linux `/proc/self/status` text for `VmRSS` and `VmHWM` values (in KiB).
pub fn parse_proc_self_status(contents: &str) -> MemorySample {
    let mut rss_bytes = None;
    let mut peak_rss_bytes = None;

    for line in contents.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            rss_bytes = parse_proc_kib_value(rest);
        } else if let Some(rest) = line.strip_prefix("VmHWM:") {
            peak_rss_bytes = parse_proc_kib_value(rest);
        }
    }

    if rss_bytes.is_none() && peak_rss_bytes.is_none() {
        return MemorySample::unavailable();
    }

    MemorySample {
        rss_bytes,
        peak_rss_bytes,
        source: "proc_self_status".to_string(),
    }
}

/// Parses a single `nvidia-smi --query-gpu=memory.used,memory.total --format=csv,noheader,nounits` line.
pub fn parse_nvidia_smi_csv(line: &str) -> Result<VramSample, PerfHarnessError> {
    let trimmed = line.trim();
    let mut parts = trimmed.split(',');
    let used_str = parts
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| PerfHarnessError::MalformedNvidiaSmiCsv {
            line: trimmed.to_string(),
        })?;
    let total_str = parts
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| PerfHarnessError::MalformedNvidiaSmiCsv {
            line: trimmed.to_string(),
        })?;
    if parts.next().is_some() {
        return Err(PerfHarnessError::MalformedNvidiaSmiCsv {
            line: trimmed.to_string(),
        });
    }

    let used_mib: u64 = used_str
        .parse()
        .map_err(|_| PerfHarnessError::MalformedNvidiaSmiCsv {
            line: trimmed.to_string(),
        })?;
    let total_mib: u64 =
        total_str
            .parse()
            .map_err(|_| PerfHarnessError::MalformedNvidiaSmiCsv {
                line: trimmed.to_string(),
            })?;

    let used_bytes = used_mib
        .checked_mul(BYTES_PER_MIB)
        .ok_or(PerfHarnessError::VramOverflow)?;
    let total_bytes = total_mib
        .checked_mul(BYTES_PER_MIB)
        .ok_or(PerfHarnessError::VramOverflow)?;

    if used_bytes > total_bytes {
        return Err(PerfHarnessError::VramUsedExceedsTotal {
            used_bytes,
            total_bytes,
        });
    }

    Ok(VramSample {
        used_bytes: Some(used_bytes),
        total_bytes: Some(total_bytes),
        source: "nvidia_smi_csv".to_string(),
    })
}

/// Renders a concise plain-text summary suitable for local terminal inspection.
pub fn render_perf_report_text(report: &PerfHarnessReport) -> String {
    let mut out = String::new();
    out.push_str(&format!(
        "run_id={} schema={} os={} arch={} network_egress={}\n",
        report.run_id,
        report.schema_version,
        report.host_os,
        report.host_arch,
        report.network_egress
    ));
    out.push_str(&format!(
        "total_duration_ms={:.3} peak_rss_bytes={} peak_vram_used_bytes={}\n",
        report.total_duration_ms,
        format_opt_u64(report.peak_rss_bytes),
        format_opt_u64(report.peak_vram_used_bytes)
    ));
    for stage in &report.stages {
        out.push_str(&format!(
            "- stage={} duration_ms={:.3} items={} ram_delta_bytes={} vram_delta_bytes={}\n",
            stage.name,
            stage.duration_ms,
            stage.items_processed,
            format_opt_i64(stage.ram_delta_bytes),
            format_opt_i64(stage.vram_delta_bytes)
        ));
    }
    match &report.budget_status {
        BudgetStatus::NotConfigured => out.push_str("budget=not_configured\n"),
        BudgetStatus::Pass => out.push_str("budget=pass\n"),
        BudgetStatus::Fail { violations } => {
            out.push_str(&format!(
                "budget=fail violations={}\n",
                violations.join("; ")
            ));
        }
    }
    out
}

/// Writes `report` as pretty JSON without overwriting an existing file.
pub fn write_perf_report_json(
    path: &Path,
    report: &PerfHarnessReport,
) -> Result<(), PerfHarnessError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|source| PerfHarnessError::Io {
                path: path.to_path_buf(),
                source,
            })?;
        }
    }

    let json = serde_json::to_string_pretty(report)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|source| {
            if source.kind() == std::io::ErrorKind::AlreadyExists {
                PerfHarnessError::OutputAlreadyExists {
                    path: path.to_path_buf(),
                }
            } else {
                PerfHarnessError::Io {
                    path: path.to_path_buf(),
                    source,
                }
            }
        })?;

    file.write_all(json.as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.sync_all())
        .map_err(|source| PerfHarnessError::Io {
            path: path.to_path_buf(),
            source,
        })?;

    Ok(())
}

fn parse_proc_kib_value(field: &str) -> Option<u64> {
    let mut tokens = field.split_whitespace();
    let num: u64 = tokens.next()?.parse().ok()?;
    let unit = tokens.next().unwrap_or("kB");
    if !unit.eq_ignore_ascii_case("kB") {
        return None;
    }
    num.checked_mul(BYTES_PER_KIB)
}

fn signed_delta(before: Option<u64>, after: Option<u64>) -> Option<i64> {
    let (b, a) = (before?, after?);
    let diff = i128::from(a) - i128::from(b);
    i64::try_from(diff).ok()
}

fn evaluate_budget(
    budget: &PerfBudget,
    total_duration_ms: f64,
    peak_rss_bytes: Option<u64>,
    peak_vram_used_bytes: Option<u64>,
) -> BudgetStatus {
    let mut violations = Vec::new();

    if let Some(max_ms) = budget.max_duration_ms {
        if total_duration_ms > max_ms {
            violations.push(format!(
                "total_duration_ms {total_duration_ms:.3} exceeded budget {max_ms:.3}"
            ));
        }
    }

    if let Some(max_rss) = budget.max_peak_rss_bytes {
        match peak_rss_bytes {
            Some(rss) if rss > max_rss => {
                violations.push(format!("peak_rss_bytes {rss} exceeded budget {max_rss}"));
            }
            None => violations.push(format!(
                "peak_rss_bytes unavailable to verify budget {max_rss}"
            )),
            _ => {}
        }
    }

    if let Some(max_vram) = budget.max_vram_used_bytes {
        match peak_vram_used_bytes {
            Some(vram) if vram > max_vram => {
                violations.push(format!(
                    "peak_vram_used_bytes {vram} exceeded budget {max_vram}"
                ));
            }
            None => violations.push(format!(
                "peak_vram_used_bytes unavailable to verify budget {max_vram}"
            )),
            _ => {}
        }
    }

    if violations.is_empty() {
        BudgetStatus::Pass
    } else {
        BudgetStatus::Fail { violations }
    }
}

fn format_opt_u64(value: Option<u64>) -> String {
    value
        .map(|v| v.to_string())
        .unwrap_or_else(|| "unavailable".to_string())
}

fn format_opt_i64(value: Option<i64>) -> String {
    value
        .map(|v| v.to_string())
        .unwrap_or_else(|| "unavailable".to_string())
}
