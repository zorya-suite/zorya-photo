use clap::{Parser, ValueEnum};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use zorya_photo::{
    apply_favorites, apply_sort, extract_raw_metadata_from_file, load_favorites_file,
    plan_preview_export_path, render_layer1_report_text, render_selection_html_with_options,
    run_delivery_export, run_lab_batch_export, run_layer1_burst_cull, scan_and_select,
    validate_lab_prefix, write_lab_manifest, write_layer1_report_json, write_picks_list,
    write_selection_csv, write_selection_sidecars, DeliveryOptions, LabExportMode,
    LabExportOptions, Layer1BurstConfig, SelectionCriteria, SelectionDecision, SelectionReport,
    SortMode, ViewerOptions, DEFAULT_BURST_MAX_GAP_MS, DEFAULT_GALLERY_TITLE,
    DEFAULT_MAX_DHASH_DISTANCE, DEFAULT_MAX_PHASH_DISTANCE, DEFAULT_MIN_EDGE_SIMILARITY,
    DEFAULT_MIN_HISTOGRAM_SIMILARITY,
};

// PT-BR: Enum de CLI para selecionar o modo de exportação em lote do v0.2 Lab.
// EN-GB: CLI enum selecting the v0.2 Lab batch export mode.
// AI-CTX: Maps clap kebab-case flags directly onto library LabExportMode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
enum CliLabExportMode {
    #[default]
    Copy,
    #[value(name = "preview-jpeg")]
    PreviewJpeg,
}

impl From<CliLabExportMode> for LabExportMode {
    fn from(mode: CliLabExportMode) -> Self {
        match mode {
            CliLabExportMode::Copy => Self::Copy,
            CliLabExportMode::PreviewJpeg => Self::PreviewJpeg,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum)]
enum CliSortMode {
    #[default]
    None,
    Name,
    Focus,
    Rating,
    Datetime,
    #[value(name = "favorites-first")]
    FavoritesFirst,
}

impl From<CliSortMode> for SortMode {
    fn from(mode: CliSortMode) -> Self {
        match mode {
            CliSortMode::None => Self::None,
            CliSortMode::Name => Self::Name,
            CliSortMode::Focus => Self::Focus,
            CliSortMode::Rating => Self::Rating,
            CliSortMode::Datetime => Self::Datetime,
            CliSortMode::FavoritesFirst => Self::FavoritesFirst,
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "zorya-photo",
    version,
    about = "Minimal deterministic photo selection and culling CLI"
)]
struct Cli {
    /// Target directory containing photo files to evaluate
    path: PathBuf,

    /// Minimum file size in bytes required to keep a candidate
    #[arg(long, default_value_t = 0)]
    min_bytes: u64,

    /// Optional maximum file size in bytes allowed to keep a candidate
    #[arg(long)]
    max_bytes: Option<u64>,

    /// Traverse subdirectories recursively
    #[arg(short, long)]
    recursive: bool,

    /// Output the selection report as pretty-printed JSON
    #[arg(long)]
    json: bool,

    /// Optional output directory for writing extracted embedded JPEG previews
    #[arg(long, value_name = "DIR")]
    export_previews: Option<PathBuf>,

    /// Optional minimum inclusive XMP rating required to keep a candidate
    #[arg(long, allow_negative_numbers = true)]
    min_rating: Option<i8>,

    /// Optional XMP label required to keep a candidate (case-insensitive)
    #[arg(long, value_name = "LABEL")]
    require_label: Option<String>,

    /// Optional XMP subject/keyword required to keep a candidate (case-insensitive)
    #[arg(long, value_name = "SUBJECT")]
    require_subject: Option<String>,

    // PT-BR: Pontuação mínima inclusiva de foco (variância Laplaciana) exigida para manter o candidato.
    // EN-GB: Optional minimum inclusive focus score (Laplacian variance) required to keep a candidate.
    // AI-CTX: Uses allow_negative_numbers so negative inputs hit parse_min_focus_score with a clear error.
    /// Optional minimum inclusive focus score (Laplacian variance, >= 0.0) required to keep a candidate
    #[arg(
        long,
        value_name = "SCORE",
        allow_negative_numbers = true,
        value_parser = parse_min_focus_score
    )]
    min_focus_score: Option<f64>,

    /// Optional output path for writing a static self-contained HTML contact sheet
    #[arg(long, value_name = "FILE")]
    viewer_html: Option<PathBuf>,

    /// Opt-in: write <stem>.xmp selection decision sidecars next to candidates (never overwrites existing)
    #[arg(long)]
    write_selection_xmp: bool,

    /// Opt-in (requires --write-selection-xmp): back up existing <stem>.xmp to <stem>.xmp.bak and overwrite
    #[arg(long)]
    overwrite_selection_xmp: bool,

    /// Optional output path for writing the selection report as RFC 4180 CSV (never overwrites existing)
    #[arg(long, value_name = "FILE")]
    selection_csv: Option<PathBuf>,

    // PT-BR: Caminho opcional de saída para gravar a lista de caminhos mantidos (um por linha, sem sobrescrever).
    // EN-GB: Optional output path for writing the kept candidate paths list (one per line, never overwrites).
    // AI-CTX: Non-destructive plain-text output compatible with --favorites input and shell pipelines.
    /// Optional output path for writing kept photo paths, one per line (never overwrites existing)
    #[arg(long, value_name = "FILE")]
    picks_list: Option<PathBuf>,

    /// Optional path to a UTF-8 favorites list (one filename/path per line) forcing matched rejects to Keep
    #[arg(long, value_name = "FILE")]
    favorites: Option<PathBuf>,

    /// Sort order for the final report candidates (applied after favorites and burst grouping)
    #[arg(long, value_enum, default_value_t = CliSortMode::None, value_name = "MODE")]
    sort: CliSortMode,

    // PT-BR: Flags opcionais do v0.2 Lab para exportação em lote não destrutiva de candidatos Keep.
    // EN-GB: Opt-in v0.2 Lab flags for non-destructive batch export of Keep candidates.
    // AI-CTX: Does not alter v0.1 defaults or SelectionReport JSON; never overwrites destination files.
    /// Opt-in (v0.2 Lab): directory for non-destructive batch export of Keep candidates
    #[arg(long, value_name = "DIR")]
    lab_export_dir: Option<PathBuf>,

    /// Opt-in (v0.2 Lab): batch export mode (copy or preview-jpeg)
    #[arg(long, value_enum, default_value_t = CliLabExportMode::Copy, value_name = "MODE")]
    lab_export_mode: CliLabExportMode,

    /// Opt-in (v0.2 Lab): optional filename prefix for exported files (requires --lab-export-dir)
    #[arg(long, value_name = "PREFIX")]
    lab_prefix: Option<String>,

    /// Opt-in (v0.2 Lab): plan batch export without creating output dir or writing files (requires --lab-export-dir)
    #[arg(long)]
    lab_dry_run: bool,

    /// Opt-in (v0.2 Lab): write LabBatchReport JSON manifest atomically without overwriting (requires --lab-export-dir)
    #[arg(long, value_name = "FILE")]
    lab_manifest: Option<PathBuf>,

    // PT-BR: Flags opcionais da ponte de entrega/galeria local (EXIF/GPS removido, selections.json determinístico).
    // EN-GB: Opt-in flags for the local delivery/gallery bridge (EXIF/GPS stripped, deterministic selections.json).
    // AI-CTX: Strictly local static output with zero deployment or network calls; never overwrites existing files.
    /// Opt-in (v0.2 Delivery): directory for local static client-selection gallery and EXIF/GPS-stripped copies
    #[arg(long, value_name = "DIR")]
    delivery_dir: Option<PathBuf>,

    /// Opt-in (v0.2 Delivery): title shown in the generated static client-selection gallery (requires --delivery-dir)
    #[arg(long, value_name = "TITLE")]
    delivery_title: Option<String>,

    /// Opt-in (v0.2 Delivery): plan delivery gallery export without creating output dir or writing files (requires --delivery-dir)
    #[arg(long)]
    delivery_dry_run: bool,

    // PT-BR: Flags opcionais da Camada 1 (sem ML) para agrupamento de rajadas e quase-duplicatas.
    // EN-GB: Opt-in Layer 1 (no-ML) flags for burst grouping and near-duplicate culling.
    // AI-CTX: Dry-run simulation is the default; --layer1-execute-copy is required to copy kept frames.
    /// Opt-in (Layer 1, no-ML): run burst clustering, near-duplicate grouping and best-pick selection
    #[arg(long)]
    layer1_burst_cull: bool,

    /// Configurable burst timestamp gap threshold in milliseconds (default: 2000)
    #[arg(long, default_value_t = DEFAULT_BURST_MAX_GAP_MS, value_name = "MS")]
    burst_max_gap_ms: u64,

    /// Maximum Hamming distance (0..=64) for 64-bit dHash neighbor similarity
    #[arg(long, default_value_t = DEFAULT_MAX_DHASH_DISTANCE, value_name = "BITS")]
    max_dhash_distance: u32,

    /// Maximum Hamming distance (0..=64) for 64-bit pHash neighbor similarity
    #[arg(long, default_value_t = DEFAULT_MAX_PHASH_DISTANCE, value_name = "BITS")]
    max_phash_distance: u32,

    /// Minimum luminance histogram intersection similarity (0.0..=1.0)
    #[arg(long, default_value_t = DEFAULT_MIN_HISTOGRAM_SIMILARITY, value_name = "VAL")]
    min_histogram_similarity: f64,

    /// Minimum edge-map cosine similarity (0.0..=1.0)
    #[arg(long, default_value_t = DEFAULT_MIN_EDGE_SIMILARITY, value_name = "VAL")]
    min_edge_similarity: f64,

    /// Optional destination directory for kept best-pick copies (dry-run simulated unless --layer1-execute-copy)
    #[arg(long, value_name = "DIR")]
    layer1_copy_dir: Option<PathBuf>,

    /// Opt-in: execute non-destructive copies of kept frames into --layer1-copy-dir (default is dry-run simulation)
    #[arg(long)]
    layer1_execute_copy: bool,

    /// Optional output path for writing the Layer 1 explainable JSON report (never overwrites existing)
    #[arg(long, value_name = "FILE")]
    layer1_report_json: Option<PathBuf>,
}

// PT-BR: Valida que `--min-focus-score` seja um número finito maior ou igual a 0.0.
// EN-GB: Validates that `--min-focus-score` is a finite number greater than or equal to 0.0.
// AI-CTX: Shared clap value_parser preventing NaN, infinity, and negative thresholds at the CLI boundary.
fn parse_min_focus_score(raw: &str) -> Result<f64, String> {
    let value = raw.parse::<f64>().map_err(|_| {
        format!("invalid minimum focus score '{raw}': expected a finite number >= 0.0")
    })?;
    if !value.is_finite() || value < 0.0 {
        return Err(String::from(
            "minimum focus score must be a finite number >= 0.0",
        ));
    }
    Ok(value)
}

#[derive(Debug, Default)]
struct ExportStats {
    exported: usize,
    skipped_no_preview: usize,
    skipped_existing: usize,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    if cli.overwrite_selection_xmp && !cli.write_selection_xmp {
        eprintln!("error: --overwrite-selection-xmp requires --write-selection-xmp");
        return ExitCode::FAILURE;
    }
    // PT-BR: Falha rápido se os limites de tamanho de arquivo forem contraditórios.
    // EN-GB: Fail fast if file size bounds are contradictory.
    // AI-CTX: Prevents silent rejection of all candidates when --min-bytes exceeds --max-bytes.
    if let Some(max_bytes) = cli.max_bytes {
        if cli.min_bytes > max_bytes {
            eprintln!(
                "error: --min-bytes ({}) cannot be greater than --max-bytes ({})",
                cli.min_bytes, max_bytes
            );
            return ExitCode::FAILURE;
        }
    }
    // PT-BR: Valida flags do v0.2 Lab antes de varrer o diretório de entrada.
    // EN-GB: Validate v0.2 Lab flags before scanning the input directory.
    // AI-CTX: Fails fast on missing --lab-export-dir or unsafe --lab-prefix before any I/O occurs.
    if cli.lab_export_dir.is_none() {
        if cli.lab_dry_run {
            eprintln!("error: --lab-dry-run requires --lab-export-dir");
            return ExitCode::FAILURE;
        }
        if cli.lab_manifest.is_some() {
            eprintln!("error: --lab-manifest requires --lab-export-dir");
            return ExitCode::FAILURE;
        }
        if cli.lab_prefix.is_some() {
            eprintln!("error: --lab-prefix requires --lab-export-dir");
            return ExitCode::FAILURE;
        }
    }
    if let Some(prefix) = cli.lab_prefix.as_deref() {
        if let Err(err) = validate_lab_prefix(prefix) {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    }
    // PT-BR: Valida flags da ponte de entrega antes de varrer o diretório de entrada.
    // EN-GB: Validate delivery bridge flags before scanning the input directory.
    // AI-CTX: Fails fast if --delivery-dry-run or --delivery-title is passed without --delivery-dir.
    if cli.delivery_dir.is_none() {
        if cli.delivery_dry_run {
            eprintln!("error: --delivery-dry-run requires --delivery-dir");
            return ExitCode::FAILURE;
        }
        if cli.delivery_title.is_some() {
            eprintln!("error: --delivery-title requires --delivery-dir");
            return ExitCode::FAILURE;
        }
    }
    // PT-BR: Valida flags da Camada 1 (sem ML) antes de qualquer leitura ou varredura.
    // EN-GB: Validate Layer 1 (no-ML) flags before any scanning or I/O.
    // AI-CTX: Dry-run is always the default unless --layer1-execute-copy is explicitly supplied.
    if !cli.layer1_burst_cull {
        if cli.layer1_copy_dir.is_some() {
            eprintln!("error: --layer1-copy-dir requires --layer1-burst-cull");
            return ExitCode::FAILURE;
        }
        if cli.layer1_execute_copy {
            eprintln!("error: --layer1-execute-copy requires --layer1-burst-cull");
            return ExitCode::FAILURE;
        }
        if cli.layer1_report_json.is_some() {
            eprintln!("error: --layer1-report-json requires --layer1-burst-cull");
            return ExitCode::FAILURE;
        }
    }
    if cli.layer1_execute_copy && cli.layer1_copy_dir.is_none() {
        eprintln!("error: --layer1-execute-copy requires --layer1-copy-dir");
        return ExitCode::FAILURE;
    }
    let layer1_config = Layer1BurstConfig {
        burst_max_gap_ms: cli.burst_max_gap_ms,
        max_dhash_distance: cli.max_dhash_distance,
        max_phash_distance: cli.max_phash_distance,
        min_histogram_similarity: cli.min_histogram_similarity,
        min_edge_similarity: cli.min_edge_similarity,
        dry_run: !cli.layer1_execute_copy,
        copy_kept_dir: cli.layer1_copy_dir.clone(),
        enable_ml_face_eye_pose: false,
    };
    if cli.layer1_burst_cull {
        if let Err(err) = layer1_config.validate() {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    }

    let favorites_entries = if let Some(fav_path) = cli.favorites.as_deref() {
        match load_favorites_file(fav_path) {
            Ok(entries) => Some(entries),
            Err(err) => {
                eprintln!("error: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };

    let criteria = SelectionCriteria {
        min_bytes: cli.min_bytes,
        max_bytes: cli.max_bytes,
        recursive: cli.recursive,
        min_rating: cli.min_rating,
        required_label: cli.require_label,
        required_subject: cli.require_subject,
        min_focus_score: cli.min_focus_score,
        ..SelectionCriteria::default()
    };

    let mut report = match scan_and_select(&cli.path, &criteria) {
        Ok(report) => report,
        Err(err) => {
            eprintln!("error: {err}");
            return ExitCode::FAILURE;
        }
    };

    if let Some(entries) = favorites_entries.as_deref() {
        let _ = apply_favorites(&mut report, entries);
    }
    apply_sort(&mut report, cli.sort.into());

    if cli.write_selection_xmp {
        let xmp_summary = write_selection_sidecars(&report, cli.overwrite_selection_xmp);
        for err_entry in &xmp_summary.error_details {
            eprintln!(
                "warning: failed to write selection XMP for {}: {}",
                err_entry.path.display(),
                err_entry.message
            );
        }
        report.selection_xmp_write = Some(xmp_summary);
    }

    let export_stats = if let Some(output_dir) = cli.export_previews.as_deref() {
        match export_previews(&report, output_dir) {
            Ok(stats) => Some(stats),
            Err(err) => {
                eprintln!("error exporting previews: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };

    if let Some(viewer_path) = cli.viewer_html.as_deref() {
        let viewer_options = ViewerOptions {
            include_preview_thumbnails: cli.export_previews.is_some(),
        };
        if let Err(err) = write_viewer_html(&report, viewer_path, &viewer_options) {
            eprintln!("error writing viewer HTML: {err}");
            return ExitCode::FAILURE;
        }
    }

    let csv_written = if let Some(csv_path) = cli.selection_csv.as_deref() {
        match write_selection_csv(&report, csv_path) {
            Ok(rows) => Some((csv_path, rows)),
            Err(err) => {
                eprintln!("error writing selection CSV: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };

    let picks_written = if let Some(picks_path) = cli.picks_list.as_deref() {
        match write_picks_list(&report, picks_path) {
            Ok(count) => Some((picks_path, count)),
            Err(err) => {
                eprintln!("error writing picks list: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };

    // PT-BR: Executa o lote não destrutivo do v0.2 Lab e opcionalmente grava o manifesto JSON.
    // EN-GB: Runs the non-destructive v0.2 Lab batch export and optionally writes the JSON manifest.
    // AI-CTX: Keeps SelectionReport JSON output untouched when --json is passed.
    let lab_result = if let Some(lab_dir) = cli.lab_export_dir.as_deref() {
        let options = LabExportOptions {
            output_dir: lab_dir.to_path_buf(),
            mode: cli.lab_export_mode.into(),
            prefix: cli.lab_prefix.clone(),
            dry_run: cli.lab_dry_run,
        };
        let lab_report = match run_lab_batch_export(&report, &options) {
            Ok(batch) => batch,
            Err(err) => {
                eprintln!("error running lab batch export: {err}");
                return ExitCode::FAILURE;
            }
        };
        let manifest_written = if let Some(manifest_path) = cli.lab_manifest.as_deref() {
            match write_lab_manifest(&lab_report, manifest_path) {
                Ok(count) => Some((manifest_path, count)),
                Err(err) => {
                    eprintln!("error writing lab manifest: {err}");
                    return ExitCode::FAILURE;
                }
            }
        } else {
            None
        };
        Some((lab_report, manifest_written))
    } else {
        None
    };

    // PT-BR: Executa a ponte local de entrega/galeria (cópias sem EXIF/GPS, selections.json e index.html).
    // EN-GB: Runs the local delivery/gallery bridge (EXIF/GPS-stripped copies, selections.json, and index.html).
    // AI-CTX: Keeps SelectionReport JSON output unchanged when --json is passed.
    let delivery_result = if let Some(delivery_dir) = cli.delivery_dir.as_deref() {
        let options = DeliveryOptions {
            output_dir: delivery_dir.to_path_buf(),
            gallery_title: cli
                .delivery_title
                .clone()
                .unwrap_or_else(|| String::from(DEFAULT_GALLERY_TITLE)),
            dry_run: cli.delivery_dry_run,
        };
        match run_delivery_export(&report, &options) {
            Ok(delivery_report) => Some(delivery_report),
            Err(err) => {
                eprintln!("error running delivery gallery export: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        None
    };

    // PT-BR: Executa a Camada 1 (sem ML) de rajadas e quase-duplicatas quando habilitada.
    // EN-GB: Runs Layer 1 (no-ML) burst and near-duplicate culling when opted in.
    // AI-CTX: Keeps SelectionReport JSON output unchanged when --json is passed.
    let layer1_result = if cli.layer1_burst_cull {
        let candidates: Vec<_> = report
            .items
            .iter()
            .map(|item| item.candidate.clone())
            .collect();
        let layer1_report = match run_layer1_burst_cull(&candidates, &layer1_config) {
            Ok(r) => r,
            Err(err) => {
                eprintln!("error running layer1 burst cull: {err}");
                return ExitCode::FAILURE;
            }
        };
        if let Some(json_path) = cli.layer1_report_json.as_deref() {
            if let Err(err) = write_layer1_report_json(&layer1_report, json_path) {
                eprintln!("error writing layer1 report JSON: {err}");
                return ExitCode::FAILURE;
            }
        }
        Some(layer1_report)
    } else {
        None
    };

    if cli.json {
        match serde_json::to_string_pretty(&report) {
            Ok(json) => println!("{json}"),
            Err(err) => {
                eprintln!("error serializing report: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        print_human_report(&report);
        if let Some(fav_stats) = report.favorites.as_ref() {
            println!(
                "Favorites: entries: {} | matched: {} | unmatched: {}",
                fav_stats.favorites_entries,
                fav_stats.favorites_matched,
                fav_stats.favorites_unmatched
            );
        }
        if let Some(xmp_stats) = report.selection_xmp_write.as_ref() {
            println!(
                "Selection XMP sidecars: written: {} | overwritten: {} | skipped-existing: {} | skipped-backup-exists: {} | errors: {}",
                xmp_stats.written,
                xmp_stats.overwritten,
                xmp_stats.skipped_existing,
                xmp_stats.skipped_backup_exists,
                xmp_stats.errors
            );
        }
        if let Some(stats) = export_stats {
            println!(
                "Previews exported: {} | Skipped (no preview): {} | Skipped (already exists): {}",
                stats.exported, stats.skipped_no_preview, stats.skipped_existing
            );
        }
        if let Some(viewer_path) = cli.viewer_html.as_deref() {
            println!("Viewer HTML written: {}", viewer_path.display());
        }
        if let Some((csv_path, rows)) = csv_written {
            println!(
                "Selection CSV written: {} ({rows} rows)",
                csv_path.display()
            );
        }
        if let Some((picks_path, count)) = picks_written {
            println!(
                "Picks list written: {} ({count} picks)",
                picks_path.display()
            );
        }
        if let Some((lab_report, manifest_written)) = lab_result {
            let dry_run_tag = if lab_report.dry_run { ", dry-run" } else { "" };
            println!(
                "Lab batch export ({}{}): kept: {} | exported: {} | planned: {} | skipped-existing: {} | skipped-no-preview: {} | errors: {}",
                lab_report.mode.as_str(),
                dry_run_tag,
                lab_report.total_kept,
                lab_report.exported,
                lab_report.planned,
                lab_report.skipped_existing,
                lab_report.skipped_no_preview,
                lab_report.errors
            );
            if let Some((manifest_path, count)) = manifest_written {
                println!(
                    "Lab manifest written: {} ({count} items)",
                    manifest_path.display()
                );
            }
        }
        if let Some(delivery_report) = delivery_result {
            let dry_run_tag = if delivery_report.dry_run {
                "dry-run"
            } else {
                "local-static"
            };
            println!(
                "Delivery gallery ({dry_run_tag}): kept: {} | exported: {} | planned: {} | skipped-existing: {} | skipped-no-preview: {} | errors: {} | stripped-segments: {}",
                delivery_report.total_kept,
                delivery_report.exported,
                delivery_report.planned,
                delivery_report.skipped_existing,
                delivery_report.skipped_no_preview,
                delivery_report.errors,
                delivery_report.total_metadata_segments_removed
            );
            if let Some(selections_path) = delivery_report.selections_json_path.as_ref() {
                println!("Selections JSON written: {}", selections_path.display());
            }
            if let Some(gallery_path) = delivery_report.gallery_html_path.as_ref() {
                println!("Client gallery written: {}", gallery_path.display());
            }
        }
        if let Some(layer1_report) = layer1_result {
            print!("{}", render_layer1_report_text(&layer1_report));
            if let Some(json_path) = cli.layer1_report_json.as_deref() {
                println!("Layer 1 report JSON written: {}", json_path.display());
            }
        }
    }

    ExitCode::SUCCESS
}

fn write_viewer_html(
    report: &SelectionReport,
    output_path: &Path,
    options: &ViewerOptions,
) -> std::io::Result<()> {
    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let html = render_selection_html_with_options(report, options);
    fs::write(output_path, html)
}

/// Writes extracted embedded JPEG previews to `output_dir` using `<stem>_preview.jpg`.
///
/// Creates `output_dir` if missing. Uses `create_new(true)` so existing files are never
/// overwritten (recorded as `skipped_existing`). Source RAW and sidecar files are only
/// opened read-only.
fn export_previews(report: &SelectionReport, output_dir: &Path) -> std::io::Result<ExportStats> {
    fs::create_dir_all(output_dir)?;
    let mut stats = ExportStats::default();

    for item in &report.items {
        if item.candidate.embedded_preview.is_none() {
            stats.skipped_no_preview += 1;
            continue;
        }

        let Some(dest_path) = plan_preview_export_path(&item.candidate.path, output_dir) else {
            stats.skipped_no_preview += 1;
            continue;
        };

        let raw_meta = extract_raw_metadata_from_file(&item.candidate.path)?;
        let Some(preview) = raw_meta.jpeg_preview else {
            stats.skipped_no_preview += 1;
            continue;
        };

        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&dest_path)
        {
            Ok(mut file) => {
                file.write_all(&preview.bytes)?;
                stats.exported += 1;
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                stats.skipped_existing += 1;
            }
            Err(err) => return Err(err),
        }
    }

    Ok(stats)
}

fn print_human_report(report: &SelectionReport) {
    println!(
        "Scanned: {} | Kept: {} | Rejected: {} | Duplicate groups: {} | Burst groups: {}",
        report.total_scanned,
        report.kept,
        report.rejected,
        report.duplicate_group_count,
        report.burst_group_count
    );

    // PT-BR: Exibe o resumo de contagem por motivo de rejeição quando houver itens rejeitados.
    // EN-GB: Prints per-reason rejection counts when at least one item was rejected.
    // AI-CTX: Omitted when rejection_reason_counts is empty to keep zero-rejection output unchanged.
    if !report.rejection_reason_counts.is_empty() {
        let summary: Vec<String> = report
            .rejection_reason_counts
            .iter()
            .map(|(reason, count)| format!("{reason}: {count}"))
            .collect();
        println!("Rejection reasons: {}", summary.join(" | "));
    }

    for item in &report.items {
        let path_display = item.candidate.path.display();
        let mut extras = Vec::new();
        if item.candidate.favorite {
            if item.overridden_rejection_reasons.is_empty() {
                extras.push(String::from("favorite"));
            } else {
                extras.push(String::from("favorite override"));
            }
        }
        if let Some(preview) = item.candidate.embedded_preview {
            extras.push(format!("preview: {} bytes", preview.byte_len));
        }
        if let Some(focus) = item.candidate.focus_score {
            extras.push(format!(
                "preview_focus: {:.2} ({}x{})",
                focus.score, focus.width, focus.height
            ));
        }
        if let Some(dt) = item.candidate.exif_datetime_original.as_deref() {
            extras.push(format!("exif_dt: {dt}"));
        }
        if let Some(regions) = item.candidate.face_regions.as_ref() {
            extras.push(format!("faces: {}", regions.len()));
        }
        if let Some(scores) = item.candidate.face_focus_scores.as_ref() {
            let formatted: Vec<String> = scores.iter().map(|s| format!("{:.2}", s.score)).collect();
            extras.push(format!("face_focus: [{}]", formatted.join(", ")));
        }
        if let Some(xmp) = item.candidate.embedded_xmp.as_deref() {
            extras.push(format!("xmp: {} bytes", xmp.len()));
        }
        if let Some(sidecar) = item.candidate.sidecar_xmp.as_deref() {
            extras.push(format!("sidecar_xmp: {} bytes", sidecar.len()));
        }
        if let Some(summary) = item.candidate.effective_xmp_summary() {
            if let Some(rating) = summary.rating {
                extras.push(format!("rating: {rating}"));
            }
            if let Some(label) = summary.label.as_deref() {
                extras.push(format!("label: {label}"));
            }
            if let Some(title) = summary.title.as_deref() {
                extras.push(format!("title: {title}"));
            }
            if !summary.subjects.is_empty() {
                extras.push(format!("subjects: {}", summary.subjects.len()));
            }
        }
        let extra_suffix = if extras.is_empty() {
            String::new()
        } else {
            format!(" [{}]", extras.join(", "))
        };

        match &item.decision {
            SelectionDecision::Keep => {
                println!(
                    "  [KEEP]   {} ({} bytes){}",
                    path_display, item.candidate.byte_size, extra_suffix
                );
            }
            SelectionDecision::Reject(reasons) => {
                let reason_text: Vec<String> = reasons.iter().map(ToString::to_string).collect();
                println!(
                    "  [REJECT] {} ({} bytes){} -> {}",
                    path_display,
                    item.candidate.byte_size,
                    extra_suffix,
                    reason_text.join(", ")
                );
            }
        }
    }

    if !report.duplicate_groups.is_empty() {
        println!(
            "Duplicate preview groups ({}):",
            report.duplicate_group_count
        );
        for (idx, group) in report.duplicate_groups.iter().enumerate() {
            println!(
                "  Group {}: hash={:#018x}, preview_len={} bytes ({} files)",
                idx + 1,
                group.preview_hash,
                group.preview_len,
                group.paths.len()
            );
            for path in &group.paths {
                println!("    - {}", path.display());
            }
        }
    }

    if !report.burst_groups.is_empty() {
        println!("Burst sequence groups ({}):", report.burst_group_count);
        for (idx, group) in report.burst_groups.iter().enumerate() {
            let nums: Vec<String> = group.numbers.iter().map(ToString::to_string).collect();
            println!(
                "  Burst {}: dir={}, prefix=\"{}\", numbers=[{}] ({} files)",
                idx + 1,
                group.directory.display(),
                group.prefix,
                nums.join(", "),
                group.paths.len()
            );
            for path in &group.paths {
                println!("    - {}", path.display());
            }
        }
    }
}
