// PT-BR: Módulo determinístico Zorya Lightroom AI para proposta não destrutiva de ajustes `crs:*`.
// EN-GB: Deterministic Zorya Lightroom AI module for non-destructive `crs:*` develop-setting proposals.
// AI-CTX: Analyses RGB preview photometry without modifying original files or requiring external ML weights.

use crate::focus::decode_jpeg_to_rgb;
use crate::model::PhotoCandidate;
use crate::raw_meta::{escape_xml, extract_raw_metadata_from_file};
use serde::Serialize;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use thiserror::Error;

// PT-BR: Versão do esquema interno de propostas Zorya Lightroom AI.
// EN-GB: Internal schema version for Zorya Lightroom AI proposals.
// AI-CTX: Embedded in generated XMP sidecars (`zorya:lightroomAiVersion`).
pub const LIGHTROOM_AI_VERSION: &str = "1";

// PT-BR: Estatísticas fotométricas determinísticas extraídas de um buffer RGB de 8 bits.
// EN-GB: Deterministic photometric statistics extracted from an 8-bit RGB buffer.
// AI-CTX: Uses Rec.709 luma coefficients and 256-bin histogram for exact percentiles.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct PhotometricStats {
    pub width: usize,
    pub height: usize,
    pub mean_luma: f64,
    pub median_luma: f64,
    pub p02_luma: u8,
    pub p98_luma: u8,
    pub shadow_clip_ratio: f64,
    pub highlight_clip_ratio: f64,
    pub mean_r: f64,
    pub mean_g: f64,
    pub mean_b: f64,
}

// PT-BR: Proposta de ajustes Adobe Camera Raw / Lightroom Classic (`crs:*`).
// EN-GB: Proposed Adobe Camera Raw / Lightroom Classic (`crs:*`) develop settings.
// AI-CTX: All sliders are bounded to conservative photographic ranges.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LightroomDevelopSettings {
    pub crs_version: String,
    pub exposure_2012: f64,
    pub contrast_2012: i32,
    pub highlights_2012: i32,
    pub shadows_2012: i32,
    pub whites_2012: i32,
    pub blacks_2012: i32,
    pub temperature_delta: i32,
    pub tint_delta: i32,
}

// PT-BR: Erros estruturados do módulo Zorya Lightroom AI.
// EN-GB: Structured errors returned by the Zorya Lightroom AI module.
// AI-CTX: Uses thiserror to match the rest of zorya-photo.
#[derive(Debug, Error)]
pub enum LightroomAiError {
    #[error("output file already exists (refusing overwrite): {0}")]
    OutputAlreadyExists(PathBuf),

    #[error("I/O error for {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("invalid XMP packet: {0}")]
    InvalidXmp(String),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

// PT-BR: Configuração de execução do Zorya Lightroom AI (dry-run por padrão).
// EN-GB: Configuration for Zorya Lightroom AI execution (dry-run by default).
// AI-CTX: Original photo files are never modified; sidecars are written only into write_xmp_dir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightroomAiConfig {
    pub dry_run: bool,
    pub write_xmp_dir: Option<PathBuf>,
}

impl Default for LightroomAiConfig {
    fn default() -> Self {
        Self {
            dry_run: true,
            write_xmp_dir: None,
        }
    }
}

// PT-BR: Status por arquivo no relatório do Zorya Lightroom AI.
// EN-GB: Per-file status in the Zorya Lightroom AI report.
// AI-CTX: Serialised as snake_case strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LightroomAiItemStatus {
    ProposedDryRun,
    XmpWritten,
    SkippedExistingXmp,
    SkippedNoPreview,
    Error,
}

// PT-BR: Resultado individual de análise fotométrica e proposta Lightroom AI.
// EN-GB: Per-file photometric analysis and Lightroom AI proposal item.
// AI-CTX: Preserves rationales so every slider adjustment is explainable.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LightroomAiItem {
    pub file_name: String,
    pub source_path: PathBuf,
    pub status: LightroomAiItemStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub xmp_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stats: Option<PhotometricStats>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings: Option<LightroomDevelopSettings>,
    pub rationales: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

// PT-BR: Relatório consolidado do Zorya Lightroom AI.
// EN-GB: Consolidated Zorya Lightroom AI report.
// AI-CTX: Always records original_files_untouched = true.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LightroomAiReport {
    pub dry_run: bool,
    pub original_files_untouched: bool,
    pub total_candidates: usize,
    pub analyzed: usize,
    pub xmp_written: usize,
    pub skipped_existing: usize,
    pub skipped_no_preview: usize,
    pub errors: usize,
    pub items: Vec<LightroomAiItem>,
}

// PT-BR: Calcula estatísticas fotométricas a partir de um buffer RGB de 8 bits.
// EN-GB: Computes photometric statistics from an 8-bit RGB buffer.
// AI-CTX: Returns None on empty dimensions or mismatched buffer length.
#[must_use]
pub fn compute_photometric_stats(
    rgb: &[u8],
    width: usize,
    height: usize,
) -> Option<PhotometricStats> {
    if width == 0 || height == 0 {
        return None;
    }
    let pixel_count = width.checked_mul(height)?;
    let expected_len = pixel_count.checked_mul(3)?;
    if rgb.len() != expected_len {
        return None;
    }

    let mut hist = [0_usize; 256];
    let mut sum_luma = 0.0_f64;
    let mut sum_r = 0.0_f64;
    let mut sum_g = 0.0_f64;
    let mut sum_b = 0.0_f64;
    let mut shadow_clip = 0_usize;
    let mut highlight_clip = 0_usize;

    for px in rgb.as_chunks::<3>().0 {
        let r = f64::from(px[0]);
        let g = f64::from(px[1]);
        let b = f64::from(px[2]);
        let luma = (0.2126 * r + 0.7152 * g + 0.0722 * b).clamp(0.0, 255.0);
        let bin = luma.round() as usize;
        hist[bin.min(255)] += 1;
        sum_luma += luma;
        sum_r += r;
        sum_g += g;
        sum_b += b;
        if bin <= 5 {
            shadow_clip += 1;
        }
        if bin >= 250 {
            highlight_clip += 1;
        }
    }

    let n = pixel_count as f64;
    let p02_luma = histogram_percentile(&hist, pixel_count, 0.02);
    let median_luma = f64::from(histogram_percentile(&hist, pixel_count, 0.50));
    let p98_luma = histogram_percentile(&hist, pixel_count, 0.98);

    Some(PhotometricStats {
        width,
        height,
        mean_luma: round2(sum_luma / n),
        median_luma,
        p02_luma,
        p98_luma,
        shadow_clip_ratio: round4(shadow_clip as f64 / n),
        highlight_clip_ratio: round4(highlight_clip as f64 / n),
        mean_r: round2(sum_r / n),
        mean_g: round2(sum_g / n),
        mean_b: round2(sum_b / n),
    })
}

fn histogram_percentile(hist: &[usize; 256], total: usize, quantile: f64) -> u8 {
    let target = ((total as f64) * quantile).ceil().max(1.0) as usize;
    let mut cumulative = 0_usize;
    for (bin, &count) in hist.iter().enumerate() {
        cumulative += count;
        if cumulative >= target {
            return bin as u8;
        }
    }
    255
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

fn round4(v: f64) -> f64 {
    (v * 10_000.0).round() / 10_000.0
}

// PT-BR: Propõe ajustes conservadores e explicáveis `crs:*` a partir das estatísticas fotométricas.
// EN-GB: Proposes conservative, explainable `crs:*` settings from photometric statistics.
// AI-CTX: Steers median luma gently toward 118, recovers clipping, and applies bounded grey-world WB.
#[must_use]
pub fn propose_develop_settings(
    stats: &PhotometricStats,
) -> (LightroomDevelopSettings, Vec<String>) {
    let mut rationales = Vec::new();

    // Exposure: steer median luma gently toward mid-gray (118.0), clamped to [-1.50, +1.50] EV in 0.05 steps.
    let target_mid = 118.0_f64;
    let safe_median = stats.median_luma.max(8.0);
    let raw_ev = (target_mid / safe_median).log2().clamp(-1.50, 1.50);
    let exposure_2012 = ((raw_ev * 20.0).round() / 20.0).clamp(-1.50, 1.50);
    if exposure_2012.abs() >= 0.05 {
        rationales.push(format!(
            "median luma {:.0} vs target {target_mid:.0} -> Exposure2012 {exposure_2012:+.2} EV",
            stats.median_luma
        ));
    } else {
        rationales.push(format!(
            "median luma {:.0} near balanced mid-gray -> Exposure2012 0.00 EV",
            stats.median_luma
        ));
    }

    // Highlights recovery when clipping > 2%.
    let highlights_2012 = if stats.highlight_clip_ratio > 0.02 {
        let strength = ((stats.highlight_clip_ratio - 0.02) / 0.25).clamp(0.0, 1.0);
        let val = -((strength * 60.0).round() as i32).max(5);
        rationales.push(format!(
            "highlight clip ratio {:.2}% -> Highlights2012 {val}",
            stats.highlight_clip_ratio * 100.0
        ));
        val
    } else {
        0
    };

    // Shadows lift when clipping > 5%.
    let shadows_2012 = if stats.shadow_clip_ratio > 0.05 {
        let strength = ((stats.shadow_clip_ratio - 0.05) / 0.35).clamp(0.0, 1.0);
        let val = ((strength * 60.0).round() as i32).max(5);
        rationales.push(format!(
            "shadow clip ratio {:.2}% -> Shadows2012 +{val}",
            stats.shadow_clip_ratio * 100.0
        ));
        val
    } else {
        0
    };

    // Contrast based on p98 - p02 dynamic range.
    let dynamic_range = i32::from(stats.p98_luma) - i32::from(stats.p02_luma);
    let contrast_2012 = if dynamic_range < 140 {
        let val = ((140 - dynamic_range) / 4).clamp(5, 20);
        rationales.push(format!(
            "compact dynamic range {dynamic_range} -> Contrast2012 +{val}"
        ));
        val
    } else if dynamic_range > 235
        && (stats.highlight_clip_ratio > 0.02 || stats.shadow_clip_ratio > 0.05)
    {
        let val = -10;
        rationales.push(format!(
            "high contrast range {dynamic_range} with clipping -> Contrast2012 {val}"
        ));
        val
    } else {
        0
    };

    // Minor whites/blacks headroom nudges.
    let whites_2012 = if stats.p98_luma < 220 {
        ((i32::from(235 - stats.p98_luma)) / 3).clamp(0, 20)
    } else if stats.highlight_clip_ratio > 0.05 {
        -15
    } else {
        0
    };
    let blacks_2012 = if stats.p02_luma > 30 {
        -((i32::from(stats.p02_luma - 15)) / 3).clamp(0, 20)
    } else if stats.shadow_clip_ratio > 0.10 {
        15
    } else {
        0
    };

    // Bounded grey-world white balance deltas.
    let avg_rgb = (stats.mean_r + stats.mean_g + stats.mean_b) / 3.0;
    let (temperature_delta, tint_delta) = if avg_rgb > 1.0 {
        let rb_bias = (stats.mean_b - stats.mean_r) / avg_rgb;
        let gm_bias = ((stats.mean_r + stats.mean_b) * 0.5 - stats.mean_g) / avg_rgb;
        let temp = (rb_bias * 800.0).round().clamp(-600.0, 600.0) as i32;
        let tint = (gm_bias * 40.0).round().clamp(-25.0, 25.0) as i32;
        if temp.abs() >= 50 || tint.abs() >= 3 {
            rationales.push(format!(
                "grey-world WB delta -> Temp {temp:+}K, Tint {tint:+}"
            ));
        }
        (temp, tint)
    } else {
        (0, 0)
    };

    (
        LightroomDevelopSettings {
            crs_version: String::from("15.0"),
            exposure_2012,
            contrast_2012,
            highlights_2012,
            shadows_2012,
            whites_2012,
            blacks_2012,
            temperature_delta,
            tint_delta,
        },
        rationales,
    )
}

// PT-BR: Gera um pacote XMP compatível com Lightroom Classic / Camera Raw (`crs:*`).
// EN-GB: Builds a Lightroom Classic / Camera Raw (`crs:*`) compatible XMP packet.
// AI-CTX: Non-destructive sidecar content; originals are never modified.
#[must_use]
pub fn build_lightroom_crs_xmp_packet(
    settings: &LightroomDevelopSettings,
    decision_label: Option<&str>,
) -> String {
    let crs_version = escape_xml(&settings.crs_version);
    let label_attr = decision_label
        .map(|l| format!(" zorya:decision=\"{}\"", escape_xml(l)))
        .unwrap_or_default();
    format!(
        "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n\
  <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n\
    <rdf:Description rdf:about=\"\"\n\
      xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\"\n\
      xmlns:zorya=\"http://ns.zorya-suite.org/photo/1.0/\"\n\
      crs:Version=\"{crs_version}\"\n\
      crs:HasSettings=\"True\"\n\
      crs:Exposure2012=\"{:+.2}\"\n\
      crs:Contrast2012=\"{}\"\n\
      crs:Highlights2012=\"{}\"\n\
      crs:Shadows2012=\"{}\"\n\
      crs:Whites2012=\"{}\"\n\
      crs:Blacks2012=\"{}\"\n\
      zorya:lightroomAiVersion=\"{LIGHTROOM_AI_VERSION}\"\n\
      zorya:temperatureDelta=\"{}\"\n\
      zorya:tintDelta=\"{}\"{label_attr}/>\n\
  </rdf:RDF>\n\
</x:xmpmeta>\n\
<?xpacket end=\"w\"?>\n",
        settings.exposure_2012,
        settings.contrast_2012,
        settings.highlights_2012,
        settings.shadows_2012,
        settings.whites_2012,
        settings.blacks_2012,
        settings.temperature_delta,
        settings.tint_delta,
    )
}

// PT-BR: Valida estruturalmente um pacote XMP `crs:*` gerado em modo dry-run sem tocar catálogo.
// EN-GB: Structurally validates a generated `crs:*` XMP packet in dry-run mode without touching any catalog.
// AI-CTX: Rejects missing xpacket markers, missing namespaces, missing HasSettings, or `.lrcat` references.
pub fn validate_lightroom_crs_xmp_packet(xmp: &str) -> Result<(), LightroomAiError> {
    let trimmed = xmp.trim();
    if !trimmed.starts_with("<?xpacket begin=") || !trimmed.ends_with("<?xpacket end=\"w\"?>") {
        return Err(LightroomAiError::InvalidXmp(String::from(
            "missing xpacket begin/end wrapper",
        )));
    }
    const REQUIRED_FRAGMENTS: &[&str] = &[
        "<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">",
        "<rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">",
        "xmlns:crs=\"http://ns.adobe.com/camera-raw-settings/1.0/\"",
        "xmlns:zorya=\"http://ns.zorya-suite.org/photo/1.0/\"",
        "crs:HasSettings=\"True\"",
        "crs:Exposure2012=",
        "</rdf:RDF>",
        "</x:xmpmeta>",
    ];
    for fragment in REQUIRED_FRAGMENTS {
        if !trimmed.contains(fragment) {
            return Err(LightroomAiError::InvalidXmp(format!(
                "missing required XMP fragment: {fragment}"
            )));
        }
    }
    if trimmed.to_ascii_lowercase().contains(".lrcat") {
        return Err(LightroomAiError::InvalidXmp(String::from(
            "XMP packet must not reference a Lightroom Classic catalog (.lrcat)",
        )));
    }
    Ok(())
}

static LR_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn write_atomic_no_overwrite(path: &Path, bytes: &[u8]) -> Result<(), LightroomAiError> {
    if path.exists() {
        return Err(LightroomAiError::OutputAlreadyExists(path.to_path_buf()));
    }
    let tmp_dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let seq = LR_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = tmp_dir.join(format!(
        ".zorya_lightroom_ai_{}_{}.tmp",
        std::process::id(),
        seq
    ));

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|source| LightroomAiError::Io {
            path: tmp_path.clone(),
            source,
        })?;
    if let Err(source) = file
        .write_all(bytes)
        .and_then(|()| file.flush())
        .and_then(|()| file.sync_all())
    {
        let _ = fs::remove_file(&tmp_path);
        return Err(LightroomAiError::Io {
            path: tmp_path,
            source,
        });
    }
    drop(file);

    if path.exists() {
        let _ = fs::remove_file(&tmp_path);
        return Err(LightroomAiError::OutputAlreadyExists(path.to_path_buf()));
    }
    if let Err(source) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(LightroomAiError::Io {
            path: path.to_path_buf(),
            source,
        });
    }
    Ok(())
}

fn read_rgb_preview_for_candidate(path: &Path) -> Option<(Vec<u8>, usize, usize)> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)?;
    if ext == "jpg" || ext == "jpeg" {
        let bytes = fs::read(path).ok()?;
        return decode_jpeg_to_rgb(&bytes);
    }
    let meta = extract_raw_metadata_from_file(path).ok()?;
    let preview = meta.jpeg_preview?;
    decode_jpeg_to_rgb(&preview.bytes)
}

// PT-BR: Executa o Zorya Lightroom AI em lote sobre os candidatos (somente leitura nos originais).
// EN-GB: Runs Zorya Lightroom AI over candidates in batch (read-only on original files).
// AI-CTX: Dry-run by default; writes atomic non-overwriting XMP sidecars only when write_xmp_dir is set and !dry_run.
pub fn run_lightroom_ai(
    candidates: &[PhotoCandidate],
    config: &LightroomAiConfig,
) -> Result<LightroomAiReport, LightroomAiError> {
    if !config.dry_run {
        if let Some(dir) = config.write_xmp_dir.as_deref() {
            fs::create_dir_all(dir).map_err(|source| LightroomAiError::Io {
                path: dir.to_path_buf(),
                source,
            })?;
        }
    }

    let mut used_stems: HashMap<String, usize> = HashMap::new();
    let mut items = Vec::with_capacity(candidates.len());
    let mut analyzed = 0usize;
    let mut xmp_written = 0usize;
    let mut skipped_existing = 0usize;
    let mut skipped_no_preview = 0usize;
    let mut errors = 0usize;

    for candidate in candidates {
        let stem = candidate
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("photo");
        let lower_stem = stem.to_ascii_lowercase();
        let count = used_stems.entry(lower_stem).or_insert(0);
        *count += 1;
        let out_name = if *count == 1 {
            format!("{stem}.xmp")
        } else {
            format!("{stem}_{}.xmp", *count)
        };

        let Some((rgb, width, height)) = read_rgb_preview_for_candidate(&candidate.path) else {
            skipped_no_preview += 1;
            items.push(LightroomAiItem {
                file_name: candidate.file_name.clone(),
                source_path: candidate.path.clone(),
                status: LightroomAiItemStatus::SkippedNoPreview,
                xmp_path: None,
                stats: None,
                settings: None,
                rationales: vec![String::from("no decodable JPEG/RAW preview available")],
                error: None,
            });
            continue;
        };

        let Some(stats) = compute_photometric_stats(&rgb, width, height) else {
            errors += 1;
            items.push(LightroomAiItem {
                file_name: candidate.file_name.clone(),
                source_path: candidate.path.clone(),
                status: LightroomAiItemStatus::Error,
                xmp_path: None,
                stats: None,
                settings: None,
                rationales: Vec::new(),
                error: Some(String::from("failed to compute photometric stats")),
            });
            continue;
        };

        let (settings, rationales) = propose_develop_settings(&stats);
        analyzed += 1;

        if config.dry_run || config.write_xmp_dir.is_none() {
            items.push(LightroomAiItem {
                file_name: candidate.file_name.clone(),
                source_path: candidate.path.clone(),
                status: LightroomAiItemStatus::ProposedDryRun,
                xmp_path: config.write_xmp_dir.as_ref().map(|d| d.join(&out_name)),
                stats: Some(stats),
                settings: Some(settings),
                rationales,
                error: None,
            });
            continue;
        }

        let target_path = config
            .write_xmp_dir
            .as_ref()
            .expect("checked Some above")
            .join(&out_name);
        let xmp = build_lightroom_crs_xmp_packet(&settings, None);
        match write_atomic_no_overwrite(&target_path, xmp.as_bytes()) {
            Ok(()) => {
                xmp_written += 1;
                items.push(LightroomAiItem {
                    file_name: candidate.file_name.clone(),
                    source_path: candidate.path.clone(),
                    status: LightroomAiItemStatus::XmpWritten,
                    xmp_path: Some(target_path),
                    stats: Some(stats),
                    settings: Some(settings),
                    rationales,
                    error: None,
                });
            }
            Err(LightroomAiError::OutputAlreadyExists(_)) => {
                skipped_existing += 1;
                items.push(LightroomAiItem {
                    file_name: candidate.file_name.clone(),
                    source_path: candidate.path.clone(),
                    status: LightroomAiItemStatus::SkippedExistingXmp,
                    xmp_path: Some(target_path),
                    stats: Some(stats),
                    settings: Some(settings),
                    rationales,
                    error: None,
                });
            }
            Err(err) => {
                errors += 1;
                items.push(LightroomAiItem {
                    file_name: candidate.file_name.clone(),
                    source_path: candidate.path.clone(),
                    status: LightroomAiItemStatus::Error,
                    xmp_path: Some(target_path),
                    stats: Some(stats),
                    settings: Some(settings),
                    rationales,
                    error: Some(err.to_string()),
                });
            }
        }
    }

    Ok(LightroomAiReport {
        dry_run: config.dry_run,
        original_files_untouched: true,
        total_candidates: candidates.len(),
        analyzed,
        xmp_written,
        skipped_existing,
        skipped_no_preview,
        errors,
        items,
    })
}

// PT-BR: Renderiza o relatório do Zorya Lightroom AI em texto legível.
// EN-GB: Renders the Zorya Lightroom AI report as human-readable text.
// AI-CTX: Deterministic summary including counts and per-file rationale lines.
#[must_use]
pub fn render_lightroom_ai_report_text(report: &LightroomAiReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Zorya Lightroom AI Report | dry_run={} | originals_untouched={} | candidates={} | analyzed={} | xmp_written={} | skipped_existing={} | skipped_no_preview={} | errors={}",
        report.dry_run,
        report.original_files_untouched,
        report.total_candidates,
        report.analyzed,
        report.xmp_written,
        report.skipped_existing,
        report.skipped_no_preview,
        report.errors
    );
    let _ = writeln!(
        out,
        "Notice: Automated deterministic photometric proposals (no external AI training; requires human review)."
    );
    for item in &report.items {
        let _ = writeln!(out, "  [{:?}] {}", item.status, item.file_name);
        for rationale in &item.rationales {
            let _ = writeln!(out, "      * {rationale}");
        }
    }
    out
}

// PT-BR: Grava o relatório JSON do Zorya Lightroom AI de forma atômica sem sobrescrever.
// EN-GB: Writes the Zorya Lightroom AI JSON report atomically without overwriting.
// AI-CTX: Rejects pre-existing output paths.
pub fn write_lightroom_ai_report_json(
    report: &LightroomAiReport,
    output_path: &Path,
) -> Result<(), LightroomAiError> {
    let json = serde_json::to_string_pretty(report)?;
    write_atomic_no_overwrite(output_path, json.as_bytes())
}
