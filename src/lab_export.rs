use crate::model::SelectionReport;
use crate::raw_meta::{extract_raw_metadata_from_file, fnv1a_64};
use serde::Serialize;
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use thiserror::Error;

static LAB_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

// PT-BR: Versão estável do esquema do contrato offline de integração com darktable.
// EN-GB: Stable schema version for the offline darktable integration contract.
// AI-CTX: Checked by validate_darktable_batch_contract to reject incompatible payloads.
pub const DARKTABLE_CONTRACT_SCHEMA_VERSION: &str = "zorya.lab.darktable.v1";

// PT-BR: Modo de exportação em lote não destrutiva do v0.2 Lab.
// EN-GB: Non-destructive batch export mode for v0.2 Lab.
// AI-CTX: Copy preserves exact source bytes; PreviewJpeg extracts embedded RAW previews or copies JPEGs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LabExportMode {
    #[default]
    Copy,
    PreviewJpeg,
}

impl LabExportMode {
    // PT-BR: Retorna o nome canônico em texto para logs e mensagens de CLI.
    // EN-GB: Returns the canonical string label for logs and CLI messages.
    // AI-CTX: Matches clap ValueEnum spelling for consistent user diagnostics.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Copy => "copy",
            Self::PreviewJpeg => "preview-jpeg",
        }
    }
}

// PT-BR: Opções de configuração para uma execução de exportação em lote do v0.2 Lab.
// EN-GB: Configuration options for a v0.2 Lab batch export run.
// AI-CTX: Passed to run_lab_batch_export; dry_run prevents creating output_dir or writing files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabExportOptions {
    pub output_dir: PathBuf,
    pub mode: LabExportMode,
    pub prefix: Option<String>,
    pub dry_run: bool,
}

// PT-BR: Estado final de cada candidato mantido processado pelo lote do Lab.
// EN-GB: Final status for each kept candidate processed by the Lab batch.
// AI-CTX: Guarantees total_kept equals the sum of all status counters in LabBatchReport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LabExportStatus {
    Exported,
    Planned,
    SkippedExisting,
    SkippedNoPreview,
    Error,
}

// PT-BR: Registro individual de resultado e integridade para um item do lote do Lab.
// EN-GB: Per-item result and integrity record for a Lab batch export entry.
// AI-CTX: Includes FNV-1a 64-bit hex checksum when bytes are written during a non-dry-run export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LabBatchItem {
    pub source_path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub destination_path: Option<PathBuf>,
    pub status: LabExportStatus,
    pub bytes_written: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fnv1a_64: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

// PT-BR: Relatório determinístico consolidado de uma execução de exportação em lote do Lab.
// EN-GB: Deterministic summary report of a Lab batch export run.
// AI-CTX: Serialised verbatim by write_lab_manifest without altering v0.1 SelectionReport JSON.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LabBatchReport {
    pub mode: LabExportMode,
    pub dry_run: bool,
    pub output_dir: PathBuf,
    pub total_kept: usize,
    pub exported: usize,
    pub planned: usize,
    pub skipped_existing: usize,
    pub skipped_no_preview: usize,
    pub errors: usize,
    pub items: Vec<LabBatchItem>,
}

// PT-BR: Formato de saída planejado para o contrato offline de integração com darktable.
// EN-GB: Planned output format for the offline darktable integration contract.
// AI-CTX: Declarative only; no external darktable binary is invoked by this module.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DarktableOutputFormat {
    #[default]
    Jpeg,
    Tiff,
    Png,
}

impl DarktableOutputFormat {
    // PT-BR: Retorna a extensão de arquivo correspondente ao formato planejado.
    // EN-GB: Returns the file extension matching the planned output format.
    // AI-CTX: Passed both to filename planning and declarative `--out-ext` arguments.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Jpeg => "jpg",
            Self::Tiff => "tif",
            Self::Png => "png",
        }
    }
}

// PT-BR: Política conservadora offline para preparar contratos de lote do darktable sem execução externa.
// EN-GB: Conservative offline policy for preparing darktable batch contracts without external execution.
// AI-CTX: Enforces offline-only, non-overwriting, and non-executing invariants.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct DarktableIntegrationPolicy {
    pub allow_network: bool,
    pub allow_overwrite: bool,
    pub execute_binary: bool,
}

// PT-BR: Especificação declarativa de um job offline para integração futura com darktable-cli.
// EN-GB: Declarative specification for an offline job targeting future darktable-cli integration.
// AI-CTX: References prepared Lab batch paths and uses `--library :memory:` to avoid touching catalogs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DarktableJobSpec {
    pub index: usize,
    pub source_path: PathBuf,
    pub prepared_input_path: PathBuf,
    pub expected_output_path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_fnv1a_64: Option<String>,
    pub output_format: DarktableOutputFormat,
    pub planned_args: Vec<String>,
}

// PT-BR: Contrato determinístico offline que liga um LabBatchReport a uma etapa futura no darktable.
// EN-GB: Deterministic offline contract bridging a LabBatchReport to a future darktable stage.
// AI-CTX: Guaranteed non-destructive, offline-only, and free of external process execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DarktableBatchContract {
    pub schema_version: String,
    pub offline_only: bool,
    pub executes_external_binary: bool,
    pub source_lab_mode: LabExportMode,
    pub source_lab_dry_run: bool,
    pub darktable_output_dir: PathBuf,
    pub output_format: DarktableOutputFormat,
    pub policy: DarktableIntegrationPolicy,
    pub total_jobs: usize,
    pub skipped_items: usize,
    pub jobs: Vec<DarktableJobSpec>,
}

// PT-BR: Erros estruturados retornados pela validação, exportação ou gravação do manifesto do Lab.
// EN-GB: Structured errors returned by Lab validation, export, or manifest writing.
// AI-CTX: Mirrors CsvExportError/PicksExportError to keep non-destructive guards consistent across crates.
#[derive(Debug, Error)]
pub enum LabExportError {
    #[error("invalid lab export prefix '{0}': must not contain '/', '\\', '..', or null bytes")]
    InvalidPrefix(String),

    #[error("invalid lab manifest output path: {0}")]
    InvalidOutputPath(PathBuf),

    #[error("lab manifest parent directory does not exist: {0}")]
    MissingParentDirectory(PathBuf),

    #[error("refusing to overwrite existing lab manifest file: {0}")]
    TargetAlreadyExists(PathBuf),

    #[error("invalid darktable integration policy: {0}")]
    InvalidDarktablePolicy(String),

    #[error("invalid darktable batch contract: {0}")]
    InvalidDarktableContract(String),

    #[error("unsafe darktable path rejected: {0}")]
    UnsafeDarktablePath(PathBuf),

    #[error("I/O error accessing {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("failed to serialize lab manifest JSON: {source}")]
    Serialize {
        #[source]
        source: serde_json::Error,
    },
}

// PT-BR: Valida que o prefixo opcional não permita path traversal nem separadores de diretório.
// EN-GB: Validates that an optional prefix cannot introduce path traversal or directory separators.
// AI-CTX: Rejects '/', '\\', "..", and '\0' before creating any directories or files.
pub fn validate_lab_prefix(prefix: &str) -> Result<(), LabExportError> {
    if prefix.contains('/')
        || prefix.contains('\\')
        || prefix.contains("..")
        || prefix.contains('\0')
    {
        return Err(LabExportError::InvalidPrefix(prefix.to_string()));
    }
    Ok(())
}

// PT-BR: Calcula o nome de destino determinístico aplicando prefixo, modo e sufixo de colisão.
// EN-GB: Computes a deterministic destination filename applying prefix, mode, and collision suffix.
// AI-CTX: Uses 1-based human suffix starting at _2 when collision_index >= 1 to keep names stable.
pub fn plan_lab_export_filename(
    source_path: &Path,
    mode: LabExportMode,
    prefix: Option<&str>,
    collision_index: usize,
) -> Option<String> {
    let stem = source_path.file_stem()?.to_str()?;
    let pfx = prefix.unwrap_or("");
    let suffix = if collision_index == 0 {
        String::new()
    } else {
        format!("_{}", collision_index + 1)
    };

    match mode {
        LabExportMode::Copy => match source_path.extension().and_then(|e| e.to_str()) {
            Some(ext) if !ext.is_empty() => Some(format!("{pfx}{stem}{suffix}.{ext}")),
            _ => Some(format!("{pfx}{stem}{suffix}")),
        },
        LabExportMode::PreviewJpeg => Some(format!("{pfx}{stem}_preview{suffix}.jpg")),
    }
}

// PT-BR: Grava bytes de forma atômica em um arquivo novo no mesmo diretório de destino, sem sobrescrever.
// EN-GB: Atomically writes bytes to a new file in the target directory without ever overwriting.
// AI-CTX: Uses create_new(true) temp file + write_all + flush + sync_all + re-check + rename; cleans temp on error.
fn write_bytes_atomic_no_overwrite(dest_path: &Path, bytes: &[u8]) -> Result<(), LabExportError> {
    let file_name = dest_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| LabExportError::InvalidOutputPath(dest_path.to_path_buf()))?;
    let parent = match dest_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };

    let seq = LAB_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!("{file_name}.tmp.{}.{seq}", std::process::id()));

    let result = (|| -> Result<(), LabExportError> {
        let mut tmp_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|source| LabExportError::Io {
                path: tmp_path.clone(),
                source,
            })?;

        tmp_file
            .write_all(bytes)
            .map_err(|source| LabExportError::Io {
                path: tmp_path.clone(),
                source,
            })?;
        tmp_file.flush().map_err(|source| LabExportError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        tmp_file.sync_all().map_err(|source| LabExportError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        drop(tmp_file);

        // PT-BR: Revalida antes do rename para evitar sobrescrita concorrente.
        // EN-GB: Re-checks before rename so a concurrently created target is not overwritten.
        // AI-CTX: Best-effort TOCTOU guard matching write_selection_csv and write_picks_list.
        if dest_path.exists() {
            return Err(LabExportError::TargetAlreadyExists(dest_path.to_path_buf()));
        }

        fs::rename(&tmp_path, dest_path).map_err(|source| LabExportError::Io {
            path: dest_path.to_path_buf(),
            source,
        })?;

        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }

    result
}

// PT-BR: Executa a exportação em lote não destrutiva apenas para candidatos `Keep` na ordem final do relatório.
// EN-GB: Runs non-destructive batch export for `Keep` candidates only in final report order.
// AI-CTX: Source files are read-only; pre-existing destinations are skipped; dry_run creates no directories.
pub fn run_lab_batch_export(
    report: &SelectionReport,
    options: &LabExportOptions,
) -> Result<LabBatchReport, LabExportError> {
    if let Some(prefix) = options.prefix.as_deref() {
        validate_lab_prefix(prefix)?;
    }

    if !options.dry_run {
        fs::create_dir_all(&options.output_dir).map_err(|source| LabExportError::Io {
            path: options.output_dir.clone(),
            source,
        })?;
    }

    let mut batch_report = LabBatchReport {
        mode: options.mode,
        dry_run: options.dry_run,
        output_dir: options.output_dir.clone(),
        total_kept: 0,
        exported: 0,
        planned: 0,
        skipped_existing: 0,
        skipped_no_preview: 0,
        errors: 0,
        items: Vec::new(),
    };

    let mut used_names: HashSet<String> = HashSet::new();

    for item in report.items.iter().filter(|i| i.decision.is_keep()) {
        batch_report.total_kept += 1;
        let source_path = &item.candidate.path;

        if options.mode == LabExportMode::PreviewJpeg {
            let is_jpeg = matches!(item.candidate.extension.as_deref(), Some("jpg" | "jpeg"));
            if item.candidate.embedded_preview.is_none() && !is_jpeg {
                batch_report.skipped_no_preview += 1;
                batch_report.items.push(LabBatchItem {
                    source_path: source_path.clone(),
                    destination_path: None,
                    status: LabExportStatus::SkippedNoPreview,
                    bytes_written: 0,
                    fnv1a_64: None,
                    error: None,
                });
                continue;
            }
        }

        // PT-BR: Resolve colisões de nome dentro do lote de forma case-insensitive e determinística.
        // EN-GB: Resolves in-batch filename collisions case-insensitively and deterministically.
        // AI-CTX: Preserves cross-platform safety when recursive scans contain identical basenames.
        let mut collision_index = 0usize;
        let maybe_filename = loop {
            let Some(candidate_name) = plan_lab_export_filename(
                source_path,
                options.mode,
                options.prefix.as_deref(),
                collision_index,
            ) else {
                break None;
            };
            let key = candidate_name.to_ascii_lowercase();
            if used_names.insert(key) {
                break Some(candidate_name);
            }
            collision_index += 1;
        };
        let Some(filename) = maybe_filename else {
            batch_report.errors += 1;
            batch_report.items.push(LabBatchItem {
                source_path: source_path.clone(),
                destination_path: None,
                status: LabExportStatus::Error,
                bytes_written: 0,
                fnv1a_64: None,
                error: Some(String::from("unable to derive valid UTF-8 output filename")),
            });
            continue;
        };

        let dest_path = options.output_dir.join(&filename);
        if dest_path == *source_path || dest_path.exists() {
            batch_report.skipped_existing += 1;
            batch_report.items.push(LabBatchItem {
                source_path: source_path.clone(),
                destination_path: Some(dest_path),
                status: LabExportStatus::SkippedExisting,
                bytes_written: 0,
                fnv1a_64: None,
                error: None,
            });
            continue;
        }

        if options.dry_run {
            batch_report.planned += 1;
            batch_report.items.push(LabBatchItem {
                source_path: source_path.clone(),
                destination_path: Some(dest_path),
                status: LabExportStatus::Planned,
                bytes_written: 0,
                fnv1a_64: None,
                error: None,
            });
            continue;
        }

        let payload_result: Result<Option<Vec<u8>>, String> = match options.mode {
            LabExportMode::Copy => fs::read(source_path)
                .map(Some)
                .map_err(|err| format!("failed to read source file: {err}")),
            LabExportMode::PreviewJpeg => {
                if item.candidate.embedded_preview.is_some() {
                    extract_raw_metadata_from_file(source_path)
                        .map(|meta| meta.jpeg_preview.map(|p| p.bytes))
                        .map_err(|err| format!("failed to extract embedded preview: {err}"))
                } else {
                    fs::read(source_path)
                        .map(Some)
                        .map_err(|err| format!("failed to read JPEG source file: {err}"))
                }
            }
        };

        let bytes = match payload_result {
            Ok(Some(data)) => data,
            Ok(None) => {
                batch_report.skipped_no_preview += 1;
                batch_report.items.push(LabBatchItem {
                    source_path: source_path.clone(),
                    destination_path: Some(dest_path),
                    status: LabExportStatus::SkippedNoPreview,
                    bytes_written: 0,
                    fnv1a_64: None,
                    error: None,
                });
                continue;
            }
            Err(message) => {
                batch_report.errors += 1;
                batch_report.items.push(LabBatchItem {
                    source_path: source_path.clone(),
                    destination_path: Some(dest_path),
                    status: LabExportStatus::Error,
                    bytes_written: 0,
                    fnv1a_64: None,
                    error: Some(message),
                });
                continue;
            }
        };

        match write_bytes_atomic_no_overwrite(&dest_path, &bytes) {
            Ok(()) => {
                let checksum = format!("{:#018x}", fnv1a_64(&bytes));
                batch_report.exported += 1;
                batch_report.items.push(LabBatchItem {
                    source_path: source_path.clone(),
                    destination_path: Some(dest_path),
                    status: LabExportStatus::Exported,
                    bytes_written: bytes.len() as u64,
                    fnv1a_64: Some(checksum),
                    error: None,
                });
            }
            Err(LabExportError::TargetAlreadyExists(_)) => {
                batch_report.skipped_existing += 1;
                batch_report.items.push(LabBatchItem {
                    source_path: source_path.clone(),
                    destination_path: Some(dest_path),
                    status: LabExportStatus::SkippedExisting,
                    bytes_written: 0,
                    fnv1a_64: None,
                    error: None,
                });
            }
            Err(err) => {
                batch_report.errors += 1;
                batch_report.items.push(LabBatchItem {
                    source_path: source_path.clone(),
                    destination_path: Some(dest_path),
                    status: LabExportStatus::Error,
                    bytes_written: 0,
                    fnv1a_64: None,
                    error: Some(err.to_string()),
                });
            }
        }
    }

    Ok(batch_report)
}

// PT-BR: Grava o manifesto JSON do lote de forma atômica, exigindo diretório pai existente e recusando sobrescrita.
// EN-GB: Atomically writes the Lab batch JSON manifest, requiring an existing parent directory and refusing to overwrite.
// AI-CTX: Returns the number of items recorded in the manifest; mirrors CSV and picks atomic guards.
pub fn write_lab_manifest(
    report: &LabBatchReport,
    output_path: &Path,
) -> Result<usize, LabExportError> {
    let _file_name = output_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| LabExportError::InvalidOutputPath(output_path.to_path_buf()))?;

    let parent = match output_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };

    if !parent.is_dir() {
        return Err(LabExportError::MissingParentDirectory(parent.to_path_buf()));
    }

    if output_path.exists() {
        return Err(LabExportError::TargetAlreadyExists(
            output_path.to_path_buf(),
        ));
    }

    let mut json = serde_json::to_string_pretty(report)
        .map_err(|source| LabExportError::Serialize { source })?;
    json.push('\n');

    write_bytes_atomic_no_overwrite(output_path, json.as_bytes())?;
    Ok(report.items.len())
}

fn validate_darktable_safe_path(path: &Path) -> Result<(), LabExportError> {
    if path.as_os_str().is_empty() {
        return Err(LabExportError::UnsafeDarktablePath(path.to_path_buf()));
    }
    let raw = path.to_string_lossy();
    if raw.contains('\0') {
        return Err(LabExportError::UnsafeDarktablePath(path.to_path_buf()));
    }
    for component in path.components() {
        if matches!(component, Component::ParentDir) {
            return Err(LabExportError::UnsafeDarktablePath(path.to_path_buf()));
        }
    }
    let lower = raw.to_ascii_lowercase();
    if lower.contains(".lrcat") || lower.ends_with("library.db") {
        return Err(LabExportError::UnsafeDarktablePath(path.to_path_buf()));
    }
    Ok(())
}

// PT-BR: Valida que a política de integração com darktable permanece offline, sem sobrescrita e sem execução externa.
// EN-GB: Validates that the darktable integration policy stays offline-only, non-overwriting, and non-executing.
// AI-CTX: Rejects any attempt to enable network, overwrite, or external binary invocation in the preparatory contract.
pub fn validate_darktable_policy(
    policy: &DarktableIntegrationPolicy,
) -> Result<(), LabExportError> {
    if policy.allow_network {
        return Err(LabExportError::InvalidDarktablePolicy(String::from(
            "allow_network must be false for offline batch contract",
        )));
    }
    if policy.allow_overwrite {
        return Err(LabExportError::InvalidDarktablePolicy(String::from(
            "allow_overwrite must be false to protect existing outputs",
        )));
    }
    if policy.execute_binary {
        return Err(LabExportError::InvalidDarktablePolicy(String::from(
            "execute_binary must be false; contract preparation never runs darktable-cli",
        )));
    }
    Ok(())
}

fn plan_darktable_output_filename(
    input_path: &Path,
    format: DarktableOutputFormat,
    collision_index: usize,
) -> Option<String> {
    let stem = input_path.file_stem()?.to_str()?;
    let suffix = if collision_index == 0 {
        String::new()
    } else {
        format!("_{}", collision_index + 1)
    };
    Some(format!("{stem}{suffix}.{}", format.extension()))
}

// PT-BR: Constrói um contrato determinístico offline para futura integração com darktable a partir de um LabBatchReport.
// EN-GB: Builds a deterministic offline contract for future darktable integration from a LabBatchReport.
// AI-CTX: Includes only Exported/Planned items with prepared destination paths; never executes binaries or creates directories.
pub fn build_darktable_batch_contract(
    report: &LabBatchReport,
    darktable_output_dir: &Path,
    output_format: DarktableOutputFormat,
    policy: &DarktableIntegrationPolicy,
) -> Result<DarktableBatchContract, LabExportError> {
    validate_darktable_policy(policy)?;
    validate_darktable_safe_path(darktable_output_dir)?;

    let mut used_names: HashSet<String> = HashSet::new();
    let mut jobs = Vec::new();
    let mut skipped_items = 0usize;

    for item in &report.items {
        let is_ready = matches!(
            item.status,
            LabExportStatus::Exported | LabExportStatus::Planned
        );
        let Some(prepared_input_path) = item.destination_path.as_ref().filter(|_| is_ready) else {
            skipped_items += 1;
            continue;
        };

        validate_darktable_safe_path(&item.source_path)?;
        validate_darktable_safe_path(prepared_input_path)?;

        let mut collision_index = 0usize;
        let filename = loop {
            let Some(candidate_name) =
                plan_darktable_output_filename(prepared_input_path, output_format, collision_index)
            else {
                return Err(LabExportError::InvalidDarktableContract(format!(
                    "unable to derive valid UTF-8 output filename for {}",
                    prepared_input_path.display()
                )));
            };
            if used_names.insert(candidate_name.to_ascii_lowercase()) {
                break candidate_name;
            }
            collision_index += 1;
        };

        let expected_output_path = darktable_output_dir.join(filename);
        let planned_args = vec![
            prepared_input_path.to_string_lossy().into_owned(),
            expected_output_path.to_string_lossy().into_owned(),
            String::from("--out-ext"),
            output_format.extension().to_string(),
            String::from("--apply-custom-presets"),
            String::from("false"),
            String::from("--hq"),
            String::from("true"),
            String::from("--upscale"),
            String::from("false"),
            String::from("--library"),
            String::from(":memory:"),
        ];

        jobs.push(DarktableJobSpec {
            index: jobs.len(),
            source_path: item.source_path.clone(),
            prepared_input_path: prepared_input_path.clone(),
            expected_output_path,
            input_fnv1a_64: item.fnv1a_64.clone(),
            output_format,
            planned_args,
        });
    }

    let contract = DarktableBatchContract {
        schema_version: String::from(DARKTABLE_CONTRACT_SCHEMA_VERSION),
        offline_only: true,
        executes_external_binary: false,
        source_lab_mode: report.mode,
        source_lab_dry_run: report.dry_run,
        darktable_output_dir: darktable_output_dir.to_path_buf(),
        output_format,
        policy: *policy,
        total_jobs: jobs.len(),
        skipped_items,
        jobs,
    };

    validate_darktable_batch_contract(&contract)?;
    Ok(contract)
}

// PT-BR: Valida invariantes estruturais e de segurança de um contrato offline de lote do darktable.
// EN-GB: Validates structural and safety invariants of an offline darktable batch contract.
// AI-CTX: Guards schema version, offline/no-exec flags, safe paths, non-overwrite destinations, and `:memory:` library usage.
pub fn validate_darktable_batch_contract(
    contract: &DarktableBatchContract,
) -> Result<(), LabExportError> {
    if contract.schema_version != DARKTABLE_CONTRACT_SCHEMA_VERSION {
        return Err(LabExportError::InvalidDarktableContract(format!(
            "unexpected schema_version '{}', expected '{DARKTABLE_CONTRACT_SCHEMA_VERSION}'",
            contract.schema_version
        )));
    }
    if !contract.offline_only {
        return Err(LabExportError::InvalidDarktableContract(String::from(
            "offline_only must be true",
        )));
    }
    if contract.executes_external_binary {
        return Err(LabExportError::InvalidDarktableContract(String::from(
            "executes_external_binary must be false",
        )));
    }
    validate_darktable_policy(&contract.policy)?;
    validate_darktable_safe_path(&contract.darktable_output_dir)?;

    if contract.total_jobs != contract.jobs.len() {
        return Err(LabExportError::InvalidDarktableContract(format!(
            "total_jobs ({}) does not match jobs.len() ({})",
            contract.total_jobs,
            contract.jobs.len()
        )));
    }

    let mut seen_outputs: HashSet<String> = HashSet::new();
    for (expected_index, job) in contract.jobs.iter().enumerate() {
        if job.index != expected_index {
            return Err(LabExportError::InvalidDarktableContract(format!(
                "job index {} out of sequence (expected {expected_index})",
                job.index
            )));
        }
        validate_darktable_safe_path(&job.source_path)?;
        validate_darktable_safe_path(&job.prepared_input_path)?;
        validate_darktable_safe_path(&job.expected_output_path)?;

        if job.expected_output_path == job.prepared_input_path
            || job.expected_output_path == job.source_path
        {
            return Err(LabExportError::InvalidDarktableContract(format!(
                "expected_output_path must not overwrite input or source: {}",
                job.expected_output_path.display()
            )));
        }

        let output_key = job
            .expected_output_path
            .to_string_lossy()
            .to_ascii_lowercase();
        if !seen_outputs.insert(output_key) {
            return Err(LabExportError::InvalidDarktableContract(format!(
                "duplicate expected_output_path in contract: {}",
                job.expected_output_path.display()
            )));
        }

        let has_memory_library = job
            .planned_args
            .windows(2)
            .any(|pair| pair[0] == "--library" && pair[1] == ":memory:");
        if !has_memory_library {
            return Err(LabExportError::InvalidDarktableContract(format!(
                "job {} missing '--library :memory:' isolation guard",
                job.index
            )));
        }
    }

    Ok(())
}

// PT-BR: Grava o contrato JSON offline do darktable de forma atômica, sem sobrescrever arquivos existentes.
// EN-GB: Atomically writes the offline darktable JSON contract without overwriting existing files.
// AI-CTX: Validates contract invariants before serializing; mirrors write_lab_manifest guards.
pub fn write_darktable_contract(
    contract: &DarktableBatchContract,
    output_path: &Path,
) -> Result<usize, LabExportError> {
    validate_darktable_batch_contract(contract)?;

    let _file_name = output_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| LabExportError::InvalidOutputPath(output_path.to_path_buf()))?;

    let parent = match output_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };

    if !parent.is_dir() {
        return Err(LabExportError::MissingParentDirectory(parent.to_path_buf()));
    }

    if output_path.exists() {
        return Err(LabExportError::TargetAlreadyExists(
            output_path.to_path_buf(),
        ));
    }

    let mut json = serde_json::to_string_pretty(contract)
        .map_err(|source| LabExportError::Serialize { source })?;
    json.push('\n');

    write_bytes_atomic_no_overwrite(output_path, json.as_bytes())?;
    Ok(contract.jobs.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        normalize_extension, EmbeddedJpegPreviewInfo, EvaluatedPhoto, PhotoCandidate,
        RejectionReason, SelectionDecision,
    };

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let seq = LAB_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "zorya_photo_lab_{label}_{}_{seq}",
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
    fn prefix_validation_rejects_traversal_and_separators() {
        assert!(validate_lab_prefix("lab_").is_ok());
        assert!(validate_lab_prefix("2026-batch-01_").is_ok());
        assert!(validate_lab_prefix("a/b").is_err());
        assert!(validate_lab_prefix("a\\b").is_err());
        assert!(validate_lab_prefix("..bad").is_err());
        assert!(validate_lab_prefix("bad\0prefix").is_err());
    }

    #[test]
    fn copy_mode_exports_only_kept_handles_collisions_and_skips_existing() {
        let root = TempDir::new("copy_mode");
        let sub_a = root.path().join("a");
        let sub_b = root.path().join("b");
        let out = root.path().join("out");
        fs::create_dir_all(&sub_a).expect("create sub_a");
        fs::create_dir_all(&sub_b).expect("create sub_b");
        fs::create_dir_all(&out).expect("create out");

        let file_a = sub_a.join("frame.jpg");
        let file_b = sub_b.join("frame.jpg");
        let file_rej = sub_a.join("notes.txt");
        let payload_a = b"synthetic-jpeg-alpha";
        let payload_b = b"synthetic-jpeg-bravo";
        fs::write(&file_a, payload_a).expect("write file_a");
        fs::write(&file_b, payload_b).expect("write file_b");
        fs::write(&file_rej, b"ignore-me").expect("write file_rej");

        // Pre-populate the first destination file to verify no-overwrite behaviour.
        let sentinel = b"existing-do-not-overwrite";
        fs::write(out.join("lab_frame.jpg"), sentinel).expect("write sentinel");

        let report = make_report(vec![
            EvaluatedPhoto {
                candidate: make_candidate(file_a.clone(), Some("jpg"), payload_a.len() as u64),
                decision: SelectionDecision::Keep,
                overridden_rejection_reasons: Vec::new(),
            },
            EvaluatedPhoto {
                candidate: make_candidate(file_b.clone(), Some("jpg"), payload_b.len() as u64),
                decision: SelectionDecision::Keep,
                overridden_rejection_reasons: Vec::new(),
            },
            EvaluatedPhoto {
                candidate: make_candidate(file_rej, Some("txt"), 9),
                decision: SelectionDecision::Reject(vec![RejectionReason::UnsupportedExtension]),
                overridden_rejection_reasons: Vec::new(),
            },
        ]);

        let batch = run_lab_batch_export(
            &report,
            &LabExportOptions {
                output_dir: out.clone(),
                mode: LabExportMode::Copy,
                prefix: Some(String::from("lab_")),
                dry_run: false,
            },
        )
        .expect("run batch export");

        assert_eq!(batch.total_kept, 2);
        assert_eq!(batch.skipped_existing, 1);
        assert_eq!(batch.exported, 1);
        assert_eq!(batch.planned, 0);
        assert_eq!(batch.errors, 0);

        assert_eq!(fs::read(out.join("lab_frame.jpg")).unwrap(), sentinel);
        assert_eq!(fs::read(out.join("lab_frame_2.jpg")).unwrap(), payload_b);
        assert!(!out.join("lab_notes.txt").exists());
        assert_eq!(
            batch.items[1].fnv1a_64.as_deref(),
            Some(format!("{:#018x}", fnv1a_64(payload_b)).as_str())
        );
        // Source files untouched.
        assert_eq!(fs::read(&file_a).unwrap(), payload_a);
        assert_eq!(fs::read(&file_b).unwrap(), payload_b);
    }

    #[test]
    fn preview_jpeg_mode_extracts_raw_preview_copies_jpeg_and_skips_missing_preview() {
        let root = TempDir::new("preview_mode");
        let out = root.path().join("previews");

        let jpeg_bytes = [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x02, 0xFF, 0xD9];
        let mut raw_bytes = b"SYNTH_RAW_HEADER".to_vec();
        raw_bytes.extend_from_slice(&jpeg_bytes);
        raw_bytes.extend_from_slice(b"SYNTH_RAW_TAIL");

        let raw_path = root.path().join("shot.cr3");
        let jpg_path = root.path().join("direct.jpg");
        let dng_no_prev = root.path().join("noprev.dng");
        fs::write(&raw_path, &raw_bytes).expect("write raw");
        fs::write(&jpg_path, jpeg_bytes).expect("write jpg");
        fs::write(&dng_no_prev, b"no-jpeg-here").expect("write dng");

        let mut raw_cand = make_candidate(raw_path, Some("cr3"), raw_bytes.len() as u64);
        raw_cand.embedded_preview = Some(EmbeddedJpegPreviewInfo {
            offset: 16,
            byte_len: jpeg_bytes.len(),
        });

        let report = make_report(vec![
            EvaluatedPhoto {
                candidate: raw_cand,
                decision: SelectionDecision::Keep,
                overridden_rejection_reasons: Vec::new(),
            },
            EvaluatedPhoto {
                candidate: make_candidate(jpg_path, Some("jpg"), jpeg_bytes.len() as u64),
                decision: SelectionDecision::Keep,
                overridden_rejection_reasons: Vec::new(),
            },
            EvaluatedPhoto {
                candidate: make_candidate(dng_no_prev, Some("dng"), 12),
                decision: SelectionDecision::Keep,
                overridden_rejection_reasons: Vec::new(),
            },
        ]);

        let batch = run_lab_batch_export(
            &report,
            &LabExportOptions {
                output_dir: out.clone(),
                mode: LabExportMode::PreviewJpeg,
                prefix: None,
                dry_run: false,
            },
        )
        .expect("run preview export");

        assert_eq!(batch.total_kept, 3);
        assert_eq!(batch.exported, 2);
        assert_eq!(batch.skipped_no_preview, 1);
        assert_eq!(fs::read(out.join("shot_preview.jpg")).unwrap(), jpeg_bytes);
        assert_eq!(
            fs::read(out.join("direct_preview.jpg")).unwrap(),
            jpeg_bytes
        );
    }

    #[test]
    fn dry_run_does_not_create_output_directory_and_manifest_guards_overwrite() {
        let root = TempDir::new("dry_run_manifest");
        let src = root.path().join("photo.jpg");
        let out = root.path().join("never_created");
        fs::write(&src, b"synthetic-photo").expect("write src");

        let report = make_report(vec![EvaluatedPhoto {
            candidate: make_candidate(src, Some("jpg"), 15),
            decision: SelectionDecision::Keep,
            overridden_rejection_reasons: Vec::new(),
        }]);

        let batch = run_lab_batch_export(
            &report,
            &LabExportOptions {
                output_dir: out.clone(),
                mode: LabExportMode::Copy,
                prefix: None,
                dry_run: true,
            },
        )
        .expect("run dry run");

        assert!(!out.exists(), "dry_run must not create output_dir");
        assert_eq!(batch.planned, 1);
        assert_eq!(batch.exported, 0);

        let manifest_path = root.path().join("manifest.json");
        let count = write_lab_manifest(&batch, &manifest_path).expect("write manifest");
        assert_eq!(count, 1);
        let parsed: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&manifest_path).unwrap()).expect("parse json");
        assert_eq!(parsed["dry_run"], true);
        assert_eq!(parsed["planned"], 1);

        let err = write_lab_manifest(&batch, &manifest_path).expect_err("must refuse overwrite");
        assert!(matches!(err, LabExportError::TargetAlreadyExists(_)));

        let missing_parent = root.path().join("missing").join("manifest.json");
        let err = write_lab_manifest(&batch, &missing_parent).expect_err("must fail missing dir");
        assert!(matches!(err, LabExportError::MissingParentDirectory(_)));
    }
}
