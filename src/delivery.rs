use crate::model::SelectionReport;
use crate::raw_meta::{extract_raw_metadata_from_file, fnv1a_64};
use crate::viewer::{escape_html, OFFLINE_HTML_CSP};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use thiserror::Error;

// PT-BR: Contador monotônico para nomes únicos de arquivos temporários durante escritas atômicas.
// EN-GB: Monotonic counter for unique temporary file names during atomic writes.
// AI-CTX: Matches src/lab_export.rs pattern so concurrent exports inside one process never collide.
static DELIVERY_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

// PT-BR: Versão do esquema JSON determinístico de seleções para a ponte de galeria local.
// EN-GB: Deterministic selections JSON schema version for the local gallery bridge.
// AI-CTX: Embedded in both selections.json and the static HTML gallery for round-trip compatibility.
pub const SELECTIONS_SCHEMA_VERSION: &str = "zorya.selections.v1";

// PT-BR: Título padrão da galeria estática local de seleção do cliente.
// EN-GB: Default title for the local static client-selection gallery.
// AI-CTX: Used when --delivery-title is omitted.
pub const DEFAULT_GALLERY_TITLE: &str = "Client Selection Gallery";

// PT-BR: Erros possíveis ao remover metadados EXIF/GPS/XMP/IPTC/COM de um stream JPEG.
// EN-GB: Errors returned when stripping EXIF/GPS/XMP/IPTC/COM metadata from a JPEG byte stream.
// AI-CTX: Pure byte-level parser; never re-encodes pixels or mutates source files.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum MetadataStripError {
    #[error("invalid JPEG: {0}")]
    InvalidJpeg(&'static str),
    #[error("truncated JPEG segment at byte offset {offset}")]
    TruncatedSegment { offset: usize },
    #[error("missing JPEG EOI marker (0xFF 0xD9)")]
    MissingEoi,
}

// PT-BR: Resultado da remoção sem perdas de segmentos de metadados de um JPEG.
// EN-GB: Result of lossless metadata segment stripping from a JPEG stream.
// AI-CTX: Tracks removed segment and byte counts for transparent reporting in selections.json.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrippedJpeg {
    pub bytes: Vec<u8>,
    pub segments_removed: usize,
    pub bytes_removed: usize,
}

// PT-BR: Remove segmentos APP1 (EXIF/GPS/XMP), APP13 (IPTC/Photoshop) e COM de um JPEG sem recodificar pixels.
// EN-GB: Strips APP1 (EXIF/GPS/XMP), APP13 (IPTC/Photoshop), and COM segments from a JPEG without re-encoding pixels.
// AI-CTX: Preserves APP0 (JFIF), APP2 (ICC_PROFILE), SOF*, DHT, DQT, DRI, SOS entropy data, and EOI.
pub fn strip_jpeg_metadata(bytes: &[u8]) -> Result<StrippedJpeg, MetadataStripError> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return Err(MetadataStripError::InvalidJpeg(
            "missing SOI marker (0xFF 0xD8)",
        ));
    }

    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&[0xFF, 0xD8]);

    let mut pos = 2usize;
    let mut segments_removed = 0usize;
    let mut bytes_removed = 0usize;
    let mut saw_eoi = false;

    while pos < bytes.len() {
        let marker_start = pos;
        if bytes[pos] != 0xFF {
            return Err(MetadataStripError::InvalidJpeg(
                "expected 0xFF marker prefix",
            ));
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            return Err(MetadataStripError::TruncatedSegment {
                offset: marker_start,
            });
        }
        let marker = bytes[pos];
        pos += 1;

        // PT-BR: Marcadores autônomos (sem campo de comprimento).
        // EN-GB: Standalone markers (no length field).
        // AI-CTX: Handles SOI, EOI, TEM (0x01), and RST0..RST7 (0xD0..=0xD7).
        if matches!(marker, 0xD8 | 0xD9 | 0x01 | 0xD0..=0xD7) {
            out.extend_from_slice(&[0xFF, marker]);
            if marker == 0xD9 {
                saw_eoi = true;
                break;
            }
            continue;
        }

        if pos + 2 > bytes.len() {
            return Err(MetadataStripError::TruncatedSegment {
                offset: marker_start,
            });
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return Err(MetadataStripError::TruncatedSegment {
                offset: marker_start,
            });
        }

        let seg_end = pos + seg_len;
        // PT-BR: Remove APP1 (EXIF, GPS, MakerNotes, XMP), APP13 (IPTC) e COM (comentários).
        // EN-GB: Strip APP1 (EXIF, GPS, MakerNotes, XMP), APP13 (IPTC), and COM (comments).
        // AI-CTX: Keeps APP0 (JFIF), APP2 (ICC_PROFILE), and all image decoding tables intact.
        if matches!(marker, 0xE1 | 0xED | 0xFE) {
            segments_removed += 1;
            bytes_removed += 2 + seg_len;
            pos = seg_end;
            continue;
        }

        out.extend_from_slice(&[0xFF, marker]);
        out.extend_from_slice(&bytes[pos..seg_end]);
        pos = seg_end;

        // PT-BR: Após o cabeçalho SOS (0xDA), copia dados codificados por entropia até o próximo marcador real.
        // EN-GB: After SOS header (0xDA), copy entropy-coded scan data until the next real marker.
        // AI-CTX: Byte-stuffed 0xFF 0x00 and restart markers 0xFF 0xD0..=0xD7 remain inside the scan stream.
        if marker == 0xDA {
            while pos < bytes.len() {
                if bytes[pos] == 0xFF {
                    if pos + 1 >= bytes.len() {
                        return Err(MetadataStripError::TruncatedSegment { offset: pos });
                    }
                    let next = bytes[pos + 1];
                    if next == 0x00 {
                        out.extend_from_slice(&[0xFF, 0x00]);
                        pos += 2;
                        continue;
                    }
                    if next == 0xFF {
                        out.push(0xFF);
                        pos += 1;
                        continue;
                    }
                    if matches!(next, 0xD0..=0xD7) {
                        out.extend_from_slice(&[0xFF, next]);
                        pos += 2;
                        continue;
                    }
                    break;
                }
                out.push(bytes[pos]);
                pos += 1;
            }
        }
    }

    if !saw_eoi {
        return Err(MetadataStripError::MissingEoi);
    }

    Ok(StrippedJpeg {
        bytes: out,
        segments_removed,
        bytes_removed,
    })
}

// PT-BR: Erros de exportação da ponte de seleção para galeria/entrega local.
// EN-GB: Errors produced by the local selection-to-gallery/delivery bridge.
// AI-CTX: Enforces non-destructive no-overwrite guarantees for photos/, selections.json, and index.html.
#[derive(Debug, Error)]
pub enum DeliveryError {
    #[error("target file already exists (refusing to overwrite): {0}")]
    TargetAlreadyExists(PathBuf),
    #[error("invalid delivery output path: {0}")]
    InvalidOutputPath(PathBuf),
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("JSON serialization error: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("invalid selections manifest: {0}")]
    InvalidManifest(#[from] SelectionsValidationError),
}

// PT-BR: Opções de configuração para exportação da galeria local de seleção.
// EN-GB: Configuration options for exporting the local client-selection gallery bundle.
// AI-CTX: Strictly local and opt-in; performs zero network calls or deployments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryOptions {
    pub output_dir: PathBuf,
    pub gallery_title: String,
    pub dry_run: bool,
}

impl DeliveryOptions {
    /// Creates default delivery options targeting `output_dir`.
    #[must_use]
    pub fn new(output_dir: PathBuf) -> Self {
        Self {
            output_dir,
            gallery_title: String::from(DEFAULT_GALLERY_TITLE),
            dry_run: false,
        }
    }
}

// PT-BR: Estado por item no relatório de exportação da ponte de entrega.
// EN-GB: Per-item status in the delivery bridge export report.
// AI-CTX: Matches lab_export status vocabulary for consistency across v0.2 modules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryItemStatus {
    Exported,
    Planned,
    SkippedExisting,
    SkippedNoPreview,
    Error,
}

// PT-BR: Entrada determinística de uma foto em selections.json (sem caminhos absolutos do host).
// EN-GB: Deterministic photo entry in selections.json (no host absolute paths).
// AI-CTX: Designed for safe client-side round-tripping with the static HTML gallery.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeliverySelectionItem {
    pub id: String,
    pub filename: String,
    pub relative_path: String,
    pub source_filename: String,
    pub bytes: u64,
    pub fnv1a_64: Option<String>,
    pub exif_stripped: bool,
    pub metadata_segments_removed: usize,
    pub metadata_bytes_removed: usize,
    pub favorite: bool,
    pub rating: Option<i8>,
    pub label: Option<String>,
    pub focus_score: Option<f64>,
    pub client_selected: bool,
    pub client_note: String,
}

// PT-BR: Manifesto raiz determinístico gravado em selections.json e embutido no index.html.
// EN-GB: Root deterministic manifest written to selections.json and embedded in index.html.
// AI-CTX: Schema version is fixed to `zorya.selections.v1` with zero timestamps or random UUIDs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SelectionsManifest {
    pub schema_version: String,
    pub gallery_title: String,
    pub total_items: usize,
    pub selected_count: usize,
    pub exif_stripped: bool,
    pub items: Vec<DeliverySelectionItem>,
}

// PT-BR: Registro por item do relatório operacional de exportação.
// EN-GB: Per-item record in the operational delivery export report.
// AI-CTX: Keeps source/destination audit trail separate from the privacy-safe client selections.json.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeliveryExportItem {
    pub source_path: PathBuf,
    pub destination_path: Option<PathBuf>,
    pub status: DeliveryItemStatus,
    pub bytes_written: u64,
    pub fnv1a_64: Option<String>,
    pub metadata_segments_removed: usize,
    pub metadata_bytes_removed: usize,
    pub error: Option<String>,
}

// PT-BR: Resumo completo da execução da ponte de seleção para galeria/entrega local.
// EN-GB: Full summary of a local selection-to-gallery/delivery bridge export run.
// AI-CTX: Invariant: total_kept == exported + planned + skipped_existing + skipped_no_preview + errors == items.len().
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeliveryReport {
    pub output_dir: PathBuf,
    pub dry_run: bool,
    pub total_kept: usize,
    pub exported: usize,
    pub planned: usize,
    pub skipped_existing: usize,
    pub skipped_no_preview: usize,
    pub errors: usize,
    pub total_metadata_segments_removed: usize,
    pub total_metadata_bytes_removed: usize,
    pub selections_json_path: Option<PathBuf>,
    pub gallery_html_path: Option<PathBuf>,
    pub items: Vec<DeliveryExportItem>,
}

// PT-BR: Renderiza o manifesto de seleções como JSON formatado e determinístico com quebra de linha final.
// EN-GB: Renders the selections manifest as pretty-printed deterministic JSON with a trailing newline.
// AI-CTX: Pure function; field order matches struct declaration order for byte-for-byte reproducibility.
pub fn render_selections_json(manifest: &SelectionsManifest) -> Result<String, DeliveryError> {
    let mut json = serde_json::to_string_pretty(manifest)?;
    json.push('\n');
    Ok(json)
}

// PT-BR: Erros de validação do contrato de handoff de seleções (`zorya.selections.v1`).
// EN-GB: Validation errors for the selection handoff contract (`zorya.selections.v1`).
// AI-CTX: Enforces strict schema version, count invariants, unique IDs, safe relative paths, FNV-1a checksum format, and rating bounds.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum SelectionsValidationError {
    #[error("malformed or truncated selections JSON: {0}")]
    InvalidJson(String),
    #[error("unsupported selections schema_version: expected `{expected}`, got `{actual}`")]
    UnsupportedSchemaVersion {
        expected: &'static str,
        actual: String,
    },
    #[error("total_items mismatch: declared {declared}, actual {actual}")]
    TotalItemsMismatch { declared: usize, actual: usize },
    #[error("selected_count mismatch: declared {declared}, actual {actual}")]
    SelectedCountMismatch { declared: usize, actual: usize },
    #[error("invalid item id at index {index}: {reason}")]
    InvalidItemId { index: usize, reason: &'static str },
    #[error("duplicate item id in selections manifest: `{id}`")]
    DuplicateItemId { id: String },
    #[error("unsafe or invalid path in `{field}` for item `{id}`")]
    UnsafePath { id: String, field: &'static str },
    #[error("invalid fnv1a_64 checksum format for item `{id}`")]
    InvalidChecksum { id: String },
    #[error("rating out of range (-1..=5) for item `{id}`: {rating}")]
    RatingOutOfRange { id: String, rating: i8 },
    #[error("non-finite focus_score for item `{id}`")]
    NonFiniteFocusScore { id: String },
}

// PT-BR: Verifica se um nome ou caminho relativo é seguro (sem caminho absoluto, traversal `..`, barra invertida ou NUL).
// EN-GB: Checks whether a filename or relative path is safe (no absolute path, `..` traversal, backslash, or NUL).
// AI-CTX: Prevents host-path leakage and directory traversal in imported client selection manifests.
fn is_safe_relative_path(value: &str, allow_subdir: bool) -> bool {
    if value.is_empty()
        || value.starts_with('/')
        || value.contains('\\')
        || value.contains('\0')
        || value.contains(':')
    {
        return false;
    }
    if !allow_subdir && value.contains('/') {
        return false;
    }
    value
        .split('/')
        .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

// PT-BR: Valida formato hexadecimal de checksum FNV-1a 64 bits (`0x` seguido de 16 dígitos hexadecimais).
// EN-GB: Validates 64-bit FNV-1a hexadecimal checksum format (`0x` followed by 16 hex digits).
// AI-CTX: Matches format!("{:#018x}", fnv1a_64(bytes)) produced by run_delivery_export.
fn is_valid_fnv1a_64_hex(value: &str) -> bool {
    let Some(hex) = value.strip_prefix("0x") else {
        return false;
    };
    hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

// PT-BR: Valida todos os invariantes de contrato de um `SelectionsManifest` (`zorya.selections.v1`).
// EN-GB: Validates all contract invariants of a `SelectionsManifest` (`zorya.selections.v1`).
// AI-CTX: Rejects wrong schema_version, count mismatches, empty/duplicate IDs, unsafe paths, malformed checksums, and out-of-range ratings.
pub fn validate_selections_manifest(
    manifest: &SelectionsManifest,
) -> Result<(), SelectionsValidationError> {
    if manifest.schema_version != SELECTIONS_SCHEMA_VERSION {
        return Err(SelectionsValidationError::UnsupportedSchemaVersion {
            expected: SELECTIONS_SCHEMA_VERSION,
            actual: manifest.schema_version.clone(),
        });
    }
    if manifest.total_items != manifest.items.len() {
        return Err(SelectionsValidationError::TotalItemsMismatch {
            declared: manifest.total_items,
            actual: manifest.items.len(),
        });
    }
    let actual_selected = manifest
        .items
        .iter()
        .filter(|item| item.client_selected)
        .count();
    if manifest.selected_count != actual_selected {
        return Err(SelectionsValidationError::SelectedCountMismatch {
            declared: manifest.selected_count,
            actual: actual_selected,
        });
    }

    let mut seen_ids = HashSet::with_capacity(manifest.items.len());
    for (index, item) in manifest.items.iter().enumerate() {
        if item.id.trim().is_empty() {
            return Err(SelectionsValidationError::InvalidItemId {
                index,
                reason: "id must not be empty or whitespace",
            });
        }
        if !item
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        {
            return Err(SelectionsValidationError::InvalidItemId {
                index,
                reason: "id must contain only ASCII alphanumeric, '-', or '_'",
            });
        }
        if !seen_ids.insert(item.id.as_str()) {
            return Err(SelectionsValidationError::DuplicateItemId {
                id: item.id.clone(),
            });
        }
        if !is_safe_relative_path(&item.filename, false) {
            return Err(SelectionsValidationError::UnsafePath {
                id: item.id.clone(),
                field: "filename",
            });
        }
        if !is_safe_relative_path(&item.relative_path, true) {
            return Err(SelectionsValidationError::UnsafePath {
                id: item.id.clone(),
                field: "relative_path",
            });
        }
        if !is_safe_relative_path(&item.source_filename, false) {
            return Err(SelectionsValidationError::UnsafePath {
                id: item.id.clone(),
                field: "source_filename",
            });
        }
        if let Some(checksum) = item.fnv1a_64.as_deref() {
            if !is_valid_fnv1a_64_hex(checksum) {
                return Err(SelectionsValidationError::InvalidChecksum {
                    id: item.id.clone(),
                });
            }
        }
        if let Some(rating) = item.rating {
            if !(-1..=5).contains(&rating) {
                return Err(SelectionsValidationError::RatingOutOfRange {
                    id: item.id.clone(),
                    rating,
                });
            }
        }
        if let Some(score) = item.focus_score {
            if !score.is_finite() {
                return Err(SelectionsValidationError::NonFiniteFocusScore {
                    id: item.id.clone(),
                });
            }
        }
    }

    Ok(())
}

// PT-BR: Faz parsing e validação estrita de um payload JSON `zorya.selections.v1`.
// EN-GB: Parses and strictly validates a `zorya.selections.v1` JSON payload.
// AI-CTX: Safe import boundary for client selection handoff payloads; fails closed on malformed or invalid data.
pub fn parse_selections_json(input: &str) -> Result<SelectionsManifest, SelectionsValidationError> {
    let manifest: SelectionsManifest = serde_json::from_str(input)
        .map_err(|err| SelectionsValidationError::InvalidJson(err.to_string()))?;
    validate_selections_manifest(&manifest)?;
    Ok(manifest)
}

// PT-BR: Verifica se os bytes de um arquivo exportado correspondem ao checksum `fnv1a_64` declarado no item.
// EN-GB: Verifies whether exported file bytes match the item's declared `fnv1a_64` checksum.
// AI-CTX: Returns Err(InvalidChecksum) on malformed hex, Ok(false) on missing or mismatched digest, Ok(true) on exact match.
pub fn verify_selection_item_checksum(
    item: &DeliverySelectionItem,
    file_bytes: &[u8],
) -> Result<bool, SelectionsValidationError> {
    let Some(expected) = item.fnv1a_64.as_deref() else {
        return Ok(false);
    };
    if !is_valid_fnv1a_64_hex(expected) {
        return Err(SelectionsValidationError::InvalidChecksum {
            id: item.id.clone(),
        });
    }
    let actual = format!("{:#018x}", fnv1a_64(file_bytes));
    Ok(expected.eq_ignore_ascii_case(&actual))
}

// PT-BR: Renderiza a galeria estática local de seleção do cliente (HTML/CSS/JS sem recursos externos).
// EN-GB: Renders the local static client-selection gallery (self-contained HTML/CSS/JS, zero external assets).
// AI-CTX: Works directly via file:// with no server or deployment; exports updated zorya.selections.v1 JSON via Blob.
pub fn render_client_gallery_html(manifest: &SelectionsManifest) -> Result<String, DeliveryError> {
    validate_selections_manifest(manifest)?;
    let title = escape_html(&manifest.gallery_title);
    let embedded_json = serde_json::to_string(manifest)?
        .replace("</", "<\\/")
        .replace("<!--", "<\\!--")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    let mut scope_material = String::new();
    scope_material.push_str(&manifest.gallery_title);
    scope_material.push('\n');
    for item in &manifest.items {
        scope_material.push_str(&item.id);
        scope_material.push(':');
        scope_material.push_str(&item.filename);
        scope_material.push('\n');
    }
    let storage_scope = format!("{:#018x}", fnv1a_64(scope_material.as_bytes()));

    let mut cards_html = String::with_capacity(manifest.items.len() * 512);
    if manifest.items.is_empty() {
        cards_html
            .push_str("    <div class=\"empty\">No photos available for client selection.</div>\n");
    } else {
        cards_html.push_str("    <div class=\"grid\">\n");
        for item in &manifest.items {
            let id_esc = escape_html(&item.id);
            let filename_esc = escape_html(&item.filename);
            let rel_esc = escape_html(&item.relative_path);
            let search_esc = escape_html(&item.filename.to_ascii_lowercase());
            let selected_class = if item.client_selected {
                " is-selected"
            } else {
                ""
            };
            let btn_label = if item.client_selected {
                "Selected"
            } else {
                "Select"
            };
            let aria_pressed = if item.client_selected {
                "true"
            } else {
                "false"
            };
            let note_esc = escape_html(&item.client_note);

            let mut meta_parts = Vec::new();
            meta_parts.push(format!("ID: {}", id_esc));
            meta_parts.push(format!("{} bytes", item.bytes));
            if let Some(rating) = item.rating {
                meta_parts.push(format!("Rating: {rating}"));
            }
            if let Some(label) = item.label.as_deref() {
                meta_parts.push(format!("Label: {}", escape_html(label)));
            }
            if let Some(score) = item.focus_score {
                meta_parts.push(format!("Focus: {score:.2}"));
            }
            let meta_line = meta_parts.join(" &middot; ");

            let stripped_badge = if item.exif_stripped {
                "<span class=\"badge badge-clean\">EXIF/GPS stripped</span>"
            } else {
                ""
            };
            let fav_badge = if item.favorite {
                "<span class=\"badge badge-fav\">Favorite</span>"
            } else {
                ""
            };

            cards_html.push_str(&format!(
                "      <article class=\"card{selected_class}\" data-id=\"{id_esc}\" data-search=\"{search_esc}\" data-selected=\"{aria_pressed}\">\n\
        <div class=\"thumb-wrap\"><img src=\"{rel_esc}\" alt=\"{filename_esc}\" loading=\"lazy\"></div>\n\
        <div class=\"row\">\n\
          <span class=\"fname\">{filename_esc}</span>\n\
          <div class=\"badges\">{stripped_badge}{fav_badge}</div>\n\
        </div>\n\
        <p class=\"meta\">{meta_line}</p>\n\
        <div class=\"card-actions\">\n\
          <button type=\"button\" class=\"btn-select\" aria-pressed=\"{aria_pressed}\">{btn_label}</button>\n\
          <input type=\"text\" class=\"note-input\" placeholder=\"Client note...\" value=\"{note_esc}\" aria-label=\"Client note for {filename_esc}\">\n\
        </div>\n\
      </article>\n"
            ));
        }
        cards_html.push_str("    </div>\n");
    }

    let total_items = manifest.total_items;
    let selected_count = manifest.selected_count;
    let html = format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n\
<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<meta http-equiv=\"Content-Security-Policy\" content=\"{OFFLINE_HTML_CSP}\">\n\
<meta name=\"referrer\" content=\"no-referrer\">\n\
<meta name=\"robots\" content=\"noindex, nofollow\">\n\
<title>{title}</title>\n\
<style>\n\
:root {{ color-scheme: dark light; font-family: system-ui, -apple-system, sans-serif; }}\n\
*, *::before, *::after {{ box-sizing: border-box; }}\n\
body {{ margin: 0; padding: 24px; background: #0f1115; color: #e6e8ec; line-height: 1.45; }}\n\
.skip-link {{ position: absolute; left: 16px; top: -48px; z-index: 100; background: #171b22; color: #e6e8ec; border: 1px solid #93c5fd; border-radius: 6px; padding: 8px 12px; text-decoration: none; font-size: 0.9rem; }}\n\
.skip-link:focus {{ top: 16px; }}\n\
.sr-only {{ position: absolute; width: 1px; height: 1px; padding: 0; margin: -1px; overflow: hidden; clip: rect(0, 0, 0, 0); white-space: nowrap; border: 0; }}\n\
header {{ margin-bottom: 20px; padding-bottom: 14px; border-bottom: 1px solid #262b36; display: flex; flex-direction: column; gap: 12px; }}\n\
h1 {{ margin: 0; font-size: 1.35rem; }}\n\
.stats {{ display: flex; flex-wrap: wrap; gap: 10px; font-size: 0.88rem; }}\n\
.stat {{ background: #171b22; border: 1px solid #262b36; border-radius: 6px; padding: 6px 10px; color: #b4bac6; }}\n\
.controls {{ display: flex; flex-wrap: wrap; gap: 10px; align-items: center; }}\n\
.controls input, .controls select, .controls button {{ background: #171b22; color: #e6e8ec; border: 1px solid #323948; border-radius: 6px; padding: 8px 12px; font-size: 0.9rem; min-height: 36px; }}\n\
a:focus-visible, button:focus-visible, input:focus-visible, select:focus-visible, [tabindex=\"-1\"]:focus-visible {{ outline: 2px solid #93c5fd; outline-offset: 2px; }}\n\
.controls button {{ cursor: pointer; }}\n\
.controls button.primary {{ background: #163b29; border-color: #225c40; color: #6ee7b7; font-weight: 600; }}\n\
.consent-box {{ background: #171b22; border: 1px solid #262b36; border-radius: 6px; padding: 10px 12px; font-size: 0.85rem; color: #b4bac6; display: flex; flex-direction: column; gap: 6px; }}\n\
.consent-toggle {{ display: inline-flex; align-items: flex-start; gap: 8px; color: #e6e8ec; cursor: pointer; }}\n\
.consent-toggle input {{ margin-top: 2px; }}\n\
.status-msg {{ margin: 0; font-size: 0.82rem; color: #b4bac6; min-height: 1.2em; }}\n\
.grid {{ display: grid; grid-template-columns: repeat(auto-fill, minmax(min(100%, 280px), 1fr)); gap: 16px; }}\n\
.card {{ background: #171b22; border: 1px solid #262b36; border-radius: 8px; padding: 14px; display: flex; flex-direction: column; gap: 8px; }}\n\
.card.is-selected {{ border-color: #22c55e; box-shadow: 0 0 0 1px rgba(34, 197, 94, 0.35); }}\n\
.card.is-hidden {{ display: none; }}\n\
.thumb-wrap {{ height: 180px; background: #101318; border-radius: 6px; display: flex; align-items: center; justify-content: center; overflow: hidden; }}\n\
.thumb-wrap img {{ max-width: 100%; max-height: 100%; object-fit: contain; }}\n\
.row {{ display: flex; justify-content: space-between; align-items: baseline; gap: 8px; }}\n\
.fname {{ font-weight: 600; word-break: break-all; }}\n\
.badges {{ display: flex; gap: 6px; flex-wrap: wrap; }}\n\
.badge {{ font-size: 0.72rem; font-weight: 700; padding: 2px 8px; border-radius: 999px; }}\n\
.badge-clean {{ background: #163b29; color: #6ee7b7; border: 1px solid #225c40; }}\n\
.badge-fav {{ background: #3b2f13; color: #fcd34d; border: 1px solid #785a1a; }}\n\
.meta {{ font-size: 0.8rem; color: #b4bac6; margin: 0; }}\n\
.card-actions {{ display: flex; flex-direction: column; gap: 6px; margin-top: 4px; }}\n\
.btn-select {{ background: #1e2430; color: #e6e8ec; border: 1px solid #323948; border-radius: 6px; padding: 8px 12px; font-weight: 600; cursor: pointer; min-height: 36px; }}\n\
.card.is-selected .btn-select {{ background: #163b29; color: #6ee7b7; border-color: #225c40; }}\n\
.note-input {{ background: #101318; color: #e6e8ec; border: 1px solid #323948; border-radius: 6px; padding: 8px 10px; font-size: 0.85rem; min-height: 36px; }}\n\
.empty {{ padding: 24px; text-align: center; color: #8c95a6; border: 1px dashed #2d3340; border-radius: 8px; }}\n\
.site-footer {{ margin-top: 28px; padding-top: 14px; border-top: 1px solid #262b36; font-size: 0.82rem; color: #b4bac6; }}\n\
@media (prefers-reduced-motion: reduce) {{\n\
  *, *::before, *::after {{ animation-duration: 0.01ms !important; transition-duration: 0.01ms !important; scroll-behavior: auto !important; }}\n\
}}\n\
@media print {{\n\
  body {{ background: #ffffff; color: #111827; padding: 12px; }}\n\
  .skip-link, .controls, .consent-box {{ display: none; }}\n\
  .stat, .card {{ background: #ffffff; border-color: #d1d5db; color: #111827; }}\n\
  .meta, .site-footer {{ color: #374151; }}\n\
  .card {{ break-inside: avoid; page-break-inside: avoid; }}\n\
}}\n\
</style>\n\
</head>\n<body>\n<a class=\"skip-link\" href=\"#main-content\">Skip to photos</a>\n<header>\n\
  <h1>{title}</h1>\n\
  <div class=\"stats\">\n\
    <span class=\"stat\" id=\"selected-counter\" role=\"status\" aria-live=\"polite\" aria-atomic=\"true\">Selected: {selected_count} / {total_items}</span>\n\
    <span class=\"stat\">Schema: {SELECTIONS_SCHEMA_VERSION}</span>\n\
    <span class=\"stat\">Local static gallery &middot; EXIF/GPS stripped copies</span>\n\
  </div>\n\
  <div class=\"controls\" role=\"search\" aria-label=\"Filter gallery photos\">\n\
    <label for=\"search-input\">Filter:</label>\n\
    <input id=\"search-input\" type=\"search\" placeholder=\"Search filename...\" aria-label=\"Search filename\">\n\
    <label for=\"selection-filter\">Status:</label>\n\
    <select id=\"selection-filter\" aria-label=\"Selection filter\">\n\
      <option value=\"all\">All</option>\n\
      <option value=\"selected\">Selected</option>\n\
      <option value=\"unselected\">Unselected</option>\n\
    </select>\n\
    <button type=\"button\" id=\"download-json\" class=\"primary\">Download selections.json</button>\n\
    <button type=\"button\" id=\"reset-selections\">Reset</button>\n\
  </div>\n\
  <div class=\"consent-box\" role=\"region\" aria-label=\"Privacy and local storage consent\">\n\
    <label class=\"consent-toggle\">\n\
      <input id=\"storage-consent\" type=\"checkbox\">\n\
      <span>Save my selections and notes in this browser (localStorage only). Leave unchecked to keep them in memory for this tab only.</span>\n\
    </label>\n\
    <p id=\"gallery-status\" class=\"status-msg\" role=\"status\" aria-live=\"polite\" aria-atomic=\"true\"></p>\n\
  </div>\n\
</header>\n<main id=\"main-content\" tabindex=\"-1\">\n{cards_html}</main>\n\
<footer class=\"site-footer\">\n\
  Offline static gallery generated by zorya-photo. No cookies, no tracking, and no external network requests. Browser storage is only used if you opt in above.\n\
</footer>\n\
<script id=\"zorya-selections-data\" type=\"application/json\">{embedded_json}</script>\n\
<script>\n\
(function () {{\n\
  var dataEl = document.getElementById('zorya-selections-data');\n\
  if (!dataEl) {{ return; }}\n\
  var manifest = JSON.parse(dataEl.textContent || '{{}}');\n\
  var storageKey = 'zorya-gallery:{storage_scope}';\n\
  var consentKey = 'zorya-gallery-consent:{storage_scope}';\n\
  var consentCheckbox = document.getElementById('storage-consent');\n\
  var statusEl = document.getElementById('gallery-status');\n\
  var state = {{}};\n\
  var storageEnabled = false;\n\
  try {{\n\
    storageEnabled = window.localStorage.getItem(consentKey) === 'true';\n\
    if (storageEnabled) {{\n\
      var saved = window.localStorage.getItem(storageKey);\n\
      if (saved) {{ state = JSON.parse(saved) || {{}}; }}\n\
    }}\n\
  }} catch (_err) {{ storageEnabled = false; }}\n\
  if (consentCheckbox) {{ consentCheckbox.checked = storageEnabled; }}\n\
  var cards = document.querySelectorAll('.card');\n\
  var counter = document.getElementById('selected-counter');\n\
  var search = document.getElementById('search-input');\n\
  var filter = document.getElementById('selection-filter');\n\
  var downloadBtn = document.getElementById('download-json');\n\
  var resetBtn = document.getElementById('reset-selections');\n\
  function announce(msg) {{\n\
    if (statusEl) {{ statusEl.textContent = msg; }}\n\
  }}\n\
  function saveState() {{\n\
    if (!storageEnabled) {{ return; }}\n\
    try {{ window.localStorage.setItem(storageKey, JSON.stringify(state)); }} catch (_err) {{}}\n\
  }}\n\
  function syncFromState() {{\n\
    var selectedCount = 0;\n\
    for (var i = 0; i < manifest.items.length; i++) {{\n\
      var item = manifest.items[i];\n\
      var entry = state[item.id];\n\
      if (entry) {{\n\
        item.client_selected = !!entry.selected;\n\
        item.client_note = typeof entry.note === 'string' ? entry.note : '';\n\
      }}\n\
      if (item.client_selected) {{ selectedCount += 1; }}\n\
    }}\n\
    manifest.selected_count = selectedCount;\n\
    if (counter) {{ counter.textContent = 'Selected: ' + selectedCount + ' / ' + manifest.total_items; }}\n\
    for (var j = 0; j < cards.length; j++) {{\n\
      var card = cards[j];\n\
      var id = card.getAttribute('data-id');\n\
      var found = manifest.items.filter(function (x) {{ return x.id === id; }})[0];\n\
      if (!found) {{ continue; }}\n\
      var btn = card.querySelector('.btn-select');\n\
      var note = card.querySelector('.note-input');\n\
      card.setAttribute('data-selected', found.client_selected ? 'true' : 'false');\n\
      if (found.client_selected) {{\n\
        card.classList.add('is-selected');\n\
        if (btn) {{ btn.textContent = 'Selected'; btn.setAttribute('aria-pressed', 'true'); }}\n\
      }} else {{\n\
        card.classList.remove('is-selected');\n\
        if (btn) {{ btn.textContent = 'Select'; btn.setAttribute('aria-pressed', 'false'); }}\n\
      }}\n\
      if (note && note.value !== found.client_note) {{ note.value = found.client_note; }}\n\
    }}\n\
    applyFilters();\n\
  }}\n\
  function applyFilters() {{\n\
    var q = (search && search.value ? search.value : '').toLowerCase();\n\
    var f = filter && filter.value ? filter.value : 'all';\n\
    for (var i = 0; i < cards.length; i++) {{\n\
      var card = cards[i];\n\
      var hay = card.getAttribute('data-search') || '';\n\
      var isSel = card.getAttribute('data-selected') === 'true';\n\
      var okQ = q === '' || hay.indexOf(q) !== -1;\n\
      var okF = f === 'all' || (f === 'selected' && isSel) || (f === 'unselected' && !isSel);\n\
      if (okQ && okF) {{ card.classList.remove('is-hidden'); }} else {{ card.classList.add('is-hidden'); }}\n\
    }}\n\
  }}\n\
  if (consentCheckbox) {{\n\
    consentCheckbox.addEventListener('change', function () {{\n\
      storageEnabled = !!consentCheckbox.checked;\n\
      if (storageEnabled) {{\n\
        try {{ window.localStorage.setItem(consentKey, 'true'); }} catch (_err) {{ storageEnabled = false; }}\n\
        if (storageEnabled) {{\n\
          saveState();\n\
          announce('Local browser storage enabled for this gallery.');\n\
        }} else {{\n\
          consentCheckbox.checked = false;\n\
          announce('Local browser storage unavailable; keeping selections in memory only.');\n\
        }}\n\
      }} else {{\n\
        try {{\n\
          window.localStorage.removeItem(storageKey);\n\
          window.localStorage.removeItem(consentKey);\n\
        }} catch (_err) {{}}\n\
        announce('Saved browser data cleared; keeping selections in memory only.');\n\
      }}\n\
    }});\n\
  }}\n\
  for (var k = 0; k < cards.length; k++) {{\n\
    (function (card) {{\n\
      var id = card.getAttribute('data-id');\n\
      var btn = card.querySelector('.btn-select');\n\
      var note = card.querySelector('.note-input');\n\
      if (btn) {{\n\
        btn.addEventListener('click', function () {{\n\
          var current = state[id] || {{ selected: false, note: '' }};\n\
          current.selected = !current.selected;\n\
          state[id] = current;\n\
          saveState();\n\
          syncFromState();\n\
        }});\n\
      }}\n\
      if (note) {{\n\
        note.addEventListener('input', function () {{\n\
          var current = state[id] || {{ selected: false, note: '' }};\n\
          current.note = note.value;\n\
          state[id] = current;\n\
          saveState();\n\
          syncFromState();\n\
        }});\n\
      }}\n\
    }})(cards[k]);\n\
  }}\n\
  if (search) {{ search.addEventListener('input', applyFilters); }}\n\
  if (filter) {{ filter.addEventListener('change', applyFilters); }}\n\
  if (downloadBtn) {{\n\
    downloadBtn.addEventListener('click', function () {{\n\
      var payload = JSON.stringify(manifest, null, 2) + '\\n';\n\
      var blob = new Blob([payload], {{ type: 'application/json' }});\n\
      var url = URL.createObjectURL(blob);\n\
      var a = document.createElement('a');\n\
      a.href = url;\n\
      a.download = 'selections.json';\n\
      document.body.appendChild(a);\n\
      a.click();\n\
      document.body.removeChild(a);\n\
      URL.revokeObjectURL(url);\n\
      announce('Downloaded selections.json.');\n\
    }});\n\
  }}\n\
  if (resetBtn) {{\n\
    resetBtn.addEventListener('click', function () {{\n\
      state = {{}};\n\
      for (var i = 0; i < manifest.items.length; i++) {{\n\
        manifest.items[i].client_selected = false;\n\
        manifest.items[i].client_note = '';\n\
      }}\n\
      try {{ window.localStorage.removeItem(storageKey); }} catch (_err) {{}}\n\
      syncFromState();\n\
      announce('Selections cleared.');\n\
    }});\n\
  }}\n\
  syncFromState();\n\
}})();\n\
</script>\n\
</body>\n</html>\n"
    );

    Ok(html)
}

// PT-BR: Deriva nome de arquivo JPEG determinístico com sufixo de colisão (_2, _3, ...).
// EN-GB: Derives a deterministic JPEG filename with collision suffix (_2, _3, ...).
// AI-CTX: Always emits .jpg because delivery copies are stripped JPEG images or embedded previews.
fn plan_delivery_filename(source_path: &Path, collision_index: usize) -> Option<String> {
    let raw_stem = source_path.file_stem()?.to_str()?;
    let sanitized: String = raw_stem
        .chars()
        .map(|ch| match ch {
            '/' | '\\' | '\0' | ':' => '_',
            other => other,
        })
        .collect();
    let stem = sanitized.trim_matches('.');
    if stem.is_empty() {
        return None;
    }
    let suffix = if collision_index == 0 {
        String::new()
    } else {
        format!("_{}", collision_index + 1)
    };
    let filename = format!("{stem}{suffix}.jpg");
    if !is_safe_relative_path(&filename, false) {
        return None;
    }
    Some(filename)
}

// PT-BR: Grava bytes de forma atômica em um arquivo novo no mesmo diretório de destino, sem sobrescrever.
// EN-GB: Atomically writes bytes to a new file in the target directory without ever overwriting.
// AI-CTX: Uses create_new(true) temp file + write_all + flush + sync_all + re-check + rename; cleans temp on error.
fn write_bytes_atomic_no_overwrite(dest_path: &Path, bytes: &[u8]) -> Result<(), DeliveryError> {
    let file_name = dest_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| DeliveryError::InvalidOutputPath(dest_path.to_path_buf()))?;
    let parent = match dest_path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };

    let seq = DELIVERY_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!("{file_name}.tmp.{}.{seq}", std::process::id()));

    let result = (|| -> Result<(), DeliveryError> {
        let mut tmp_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
            .map_err(|source| DeliveryError::Io {
                path: tmp_path.clone(),
                source,
            })?;
        tmp_file
            .write_all(bytes)
            .map_err(|source| DeliveryError::Io {
                path: tmp_path.clone(),
                source,
            })?;
        tmp_file.flush().map_err(|source| DeliveryError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        tmp_file.sync_all().map_err(|source| DeliveryError::Io {
            path: tmp_path.clone(),
            source,
        })?;
        drop(tmp_file);

        if dest_path.symlink_metadata().is_ok() {
            return Err(DeliveryError::TargetAlreadyExists(dest_path.to_path_buf()));
        }
        fs::rename(&tmp_path, dest_path).map_err(|source| DeliveryError::Io {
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

// PT-BR: Exporta cópias JPEG sem EXIF/GPS, selections.json determinístico e galeria HTML estática local.
// EN-GB: Exports EXIF/GPS-stripped JPEG copies, deterministic selections.json, and a local static HTML gallery.
// AI-CTX: Original source files remain read-only and untouched; dry_run creates no directories or files.
pub fn run_delivery_export(
    report: &SelectionReport,
    options: &DeliveryOptions,
) -> Result<DeliveryReport, DeliveryError> {
    let photos_dir = options.output_dir.join("photos");
    let selections_path = options.output_dir.join("selections.json");
    let gallery_path = options.output_dir.join("index.html");

    if !options.dry_run {
        if selections_path.symlink_metadata().is_ok() {
            return Err(DeliveryError::TargetAlreadyExists(selections_path));
        }
        if gallery_path.symlink_metadata().is_ok() {
            return Err(DeliveryError::TargetAlreadyExists(gallery_path));
        }
    }

    let mut delivery_report = DeliveryReport {
        output_dir: options.output_dir.clone(),
        dry_run: options.dry_run,
        total_kept: 0,
        exported: 0,
        planned: 0,
        skipped_existing: 0,
        skipped_no_preview: 0,
        errors: 0,
        total_metadata_segments_removed: 0,
        total_metadata_bytes_removed: 0,
        selections_json_path: None,
        gallery_html_path: None,
        items: Vec::new(),
    };

    let mut manifest = SelectionsManifest {
        schema_version: String::from(SELECTIONS_SCHEMA_VERSION),
        gallery_title: options.gallery_title.clone(),
        total_items: 0,
        selected_count: 0,
        exif_stripped: true,
        items: Vec::new(),
    };

    let mut used_names: HashSet<String> = HashSet::new();

    for item in report.items.iter().filter(|i| i.decision.is_keep()) {
        delivery_report.total_kept += 1;
        let source_path = &item.candidate.path;
        let is_jpeg = matches!(item.candidate.extension.as_deref(), Some("jpg" | "jpeg"));

        if item.candidate.embedded_preview.is_none() && !is_jpeg {
            delivery_report.skipped_no_preview += 1;
            delivery_report.items.push(DeliveryExportItem {
                source_path: source_path.clone(),
                destination_path: None,
                status: DeliveryItemStatus::SkippedNoPreview,
                bytes_written: 0,
                fnv1a_64: None,
                metadata_segments_removed: 0,
                metadata_bytes_removed: 0,
                error: None,
            });
            continue;
        }

        let mut collision_index = 0usize;
        let maybe_filename = loop {
            let Some(candidate_name) = plan_delivery_filename(source_path, collision_index) else {
                break None;
            };
            let key = candidate_name.to_ascii_lowercase();
            if used_names.insert(key) {
                break Some(candidate_name);
            }
            collision_index += 1;
        };
        let Some(filename) = maybe_filename else {
            delivery_report.errors += 1;
            delivery_report.items.push(DeliveryExportItem {
                source_path: source_path.clone(),
                destination_path: None,
                status: DeliveryItemStatus::Error,
                bytes_written: 0,
                fnv1a_64: None,
                metadata_segments_removed: 0,
                metadata_bytes_removed: 0,
                error: Some(String::from("unable to derive valid UTF-8 output filename")),
            });
            continue;
        };

        let dest_path = photos_dir.join(&filename);
        if dest_path == *source_path || dest_path.symlink_metadata().is_ok() {
            delivery_report.skipped_existing += 1;
            delivery_report.items.push(DeliveryExportItem {
                source_path: source_path.clone(),
                destination_path: Some(dest_path),
                status: DeliveryItemStatus::SkippedExisting,
                bytes_written: 0,
                fnv1a_64: None,
                metadata_segments_removed: 0,
                metadata_bytes_removed: 0,
                error: None,
            });
            continue;
        }

        if options.dry_run {
            delivery_report.planned += 1;
            delivery_report.items.push(DeliveryExportItem {
                source_path: source_path.clone(),
                destination_path: Some(dest_path),
                status: DeliveryItemStatus::Planned,
                bytes_written: 0,
                fnv1a_64: None,
                metadata_segments_removed: 0,
                metadata_bytes_removed: 0,
                error: None,
            });
            continue;
        }

        fs::create_dir_all(&photos_dir).map_err(|source| DeliveryError::Io {
            path: photos_dir.clone(),
            source,
        })?;

        let raw_jpeg_result: Result<Option<Vec<u8>>, String> =
            if item.candidate.embedded_preview.is_some() {
                extract_raw_metadata_from_file(source_path)
                    .map(|meta| meta.jpeg_preview.map(|p| p.bytes))
                    .map_err(|err| format!("failed to extract embedded preview: {err}"))
            } else {
                fs::read(source_path)
                    .map(Some)
                    .map_err(|err| format!("failed to read source file: {err}"))
            };

        let jpeg_bytes = match raw_jpeg_result {
            Ok(Some(bytes)) => bytes,
            Ok(None) => {
                delivery_report.skipped_no_preview += 1;
                delivery_report.items.push(DeliveryExportItem {
                    source_path: source_path.clone(),
                    destination_path: None,
                    status: DeliveryItemStatus::SkippedNoPreview,
                    bytes_written: 0,
                    fnv1a_64: None,
                    metadata_segments_removed: 0,
                    metadata_bytes_removed: 0,
                    error: None,
                });
                continue;
            }
            Err(message) => {
                delivery_report.errors += 1;
                delivery_report.items.push(DeliveryExportItem {
                    source_path: source_path.clone(),
                    destination_path: Some(dest_path),
                    status: DeliveryItemStatus::Error,
                    bytes_written: 0,
                    fnv1a_64: None,
                    metadata_segments_removed: 0,
                    metadata_bytes_removed: 0,
                    error: Some(message),
                });
                continue;
            }
        };

        let stripped = match strip_jpeg_metadata(&jpeg_bytes) {
            Ok(stripped) => stripped,
            Err(err) => {
                delivery_report.errors += 1;
                delivery_report.items.push(DeliveryExportItem {
                    source_path: source_path.clone(),
                    destination_path: Some(dest_path),
                    status: DeliveryItemStatus::Error,
                    bytes_written: 0,
                    fnv1a_64: None,
                    metadata_segments_removed: 0,
                    metadata_bytes_removed: 0,
                    error: Some(format!("failed to strip JPEG metadata: {err}")),
                });
                continue;
            }
        };

        match write_bytes_atomic_no_overwrite(&dest_path, &stripped.bytes) {
            Ok(()) => {
                let hash = format!("{:#018x}", fnv1a_64(&stripped.bytes));
                let byte_len = stripped.bytes.len() as u64;
                let source_filename = source_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(&filename)
                    .to_string();
                let xmp_summary = item.candidate.effective_xmp_summary();
                let item_id = format!("{:04}", manifest.items.len() + 1);

                manifest.items.push(DeliverySelectionItem {
                    id: item_id,
                    filename: filename.clone(),
                    relative_path: format!("photos/{filename}"),
                    source_filename,
                    bytes: byte_len,
                    fnv1a_64: Some(hash.clone()),
                    exif_stripped: true,
                    metadata_segments_removed: stripped.segments_removed,
                    metadata_bytes_removed: stripped.bytes_removed,
                    favorite: item.candidate.favorite,
                    rating: xmp_summary.and_then(|s| s.rating),
                    label: xmp_summary.and_then(|s| s.label.clone()),
                    focus_score: item.candidate.focus_score.map(|f| f.score),
                    client_selected: false,
                    client_note: String::new(),
                });

                delivery_report.exported += 1;
                delivery_report.total_metadata_segments_removed += stripped.segments_removed;
                delivery_report.total_metadata_bytes_removed += stripped.bytes_removed;
                delivery_report.items.push(DeliveryExportItem {
                    source_path: source_path.clone(),
                    destination_path: Some(dest_path),
                    status: DeliveryItemStatus::Exported,
                    bytes_written: byte_len,
                    fnv1a_64: Some(hash),
                    metadata_segments_removed: stripped.segments_removed,
                    metadata_bytes_removed: stripped.bytes_removed,
                    error: None,
                });
            }
            Err(DeliveryError::TargetAlreadyExists(_)) => {
                delivery_report.skipped_existing += 1;
                delivery_report.items.push(DeliveryExportItem {
                    source_path: source_path.clone(),
                    destination_path: Some(dest_path),
                    status: DeliveryItemStatus::SkippedExisting,
                    bytes_written: 0,
                    fnv1a_64: None,
                    metadata_segments_removed: 0,
                    metadata_bytes_removed: 0,
                    error: None,
                });
            }
            Err(err) => {
                delivery_report.errors += 1;
                delivery_report.items.push(DeliveryExportItem {
                    source_path: source_path.clone(),
                    destination_path: Some(dest_path),
                    status: DeliveryItemStatus::Error,
                    bytes_written: 0,
                    fnv1a_64: None,
                    metadata_segments_removed: 0,
                    metadata_bytes_removed: 0,
                    error: Some(err.to_string()),
                });
            }
        }
    }

    if !options.dry_run {
        fs::create_dir_all(&options.output_dir).map_err(|source| DeliveryError::Io {
            path: options.output_dir.clone(),
            source,
        })?;
        manifest.total_items = manifest.items.len();
        let json = render_selections_json(&manifest)?;
        let html = render_client_gallery_html(&manifest)?;
        write_bytes_atomic_no_overwrite(&selections_path, json.as_bytes())?;
        write_bytes_atomic_no_overwrite(&gallery_path, html.as_bytes())?;
        delivery_report.selections_json_path = Some(selections_path);
        delivery_report.gallery_html_path = Some(gallery_path);
    }

    Ok(delivery_report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::focus::decode_jpeg_to_luma;
    use crate::model::{
        EmbeddedJpegPreviewInfo, EvaluatedPhoto, PhotoCandidate, RejectionReason, SelectionDecision,
    };
    use crate::raw_meta::extract_exif_datetime_original_from_jpeg;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(label: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock")
                .as_nanos();
            let dir = std::env::temp_dir().join(format!(
                "zorya_delivery_{label}_{}_{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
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

    // Minimal valid 8x8 baseline grayscale JPEG.
    fn minimal_8x8_jpeg() -> Vec<u8> {
        vec![
            0xFF, 0xD8, 0xFF, 0xDB, 0x00, 0x43, 0x00, 0x08, 0x06, 0x06, 0x07, 0x06, 0x05, 0x08,
            0x07, 0x07, 0x07, 0x09, 0x09, 0x08, 0x0A, 0x0C, 0x14, 0x0D, 0x0C, 0x0B, 0x0B, 0x0C,
            0x19, 0x12, 0x13, 0x0F, 0x14, 0x1D, 0x1A, 0x1F, 0x1E, 0x1D, 0x1A, 0x1C, 0x1C, 0x20,
            0x24, 0x2E, 0x27, 0x20, 0x22, 0x2C, 0x23, 0x1C, 0x1C, 0x28, 0x37, 0x29, 0x2C, 0x30,
            0x31, 0x34, 0x34, 0x34, 0x1F, 0x27, 0x39, 0x3D, 0x38, 0x32, 0x3C, 0x2E, 0x33, 0x34,
            0x32, 0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x08, 0x00, 0x08, 0x01, 0x01, 0x11, 0x00,
            0xFF, 0xC4, 0x00, 0x1F, 0x00, 0x00, 0x01, 0x05, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06,
            0x07, 0x08, 0x09, 0x0A, 0x0B, 0xFF, 0xC4, 0x00, 0xB5, 0x10, 0x00, 0x02, 0x01, 0x03,
            0x03, 0x02, 0x04, 0x03, 0x05, 0x05, 0x04, 0x04, 0x00, 0x00, 0x01, 0x7D, 0x01, 0x02,
            0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07,
            0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xA1, 0x08, 0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52,
            0xD1, 0xF0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0A, 0x16, 0x17, 0x18, 0x19, 0x1A,
            0x25, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x34, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43,
            0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59,
            0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77,
            0x78, 0x79, 0x7A, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A, 0x92, 0x93, 0x94,
            0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9,
            0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5,
            0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA,
            0xE1, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF1, 0xF2, 0xF3, 0xF4,
            0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA, 0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00,
            0x3F, 0x00, 0xFB, 0xD5, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xD9,
        ]
    }

    fn build_segment(marker: u8, payload: &[u8]) -> Vec<u8> {
        let len = (payload.len() + 2) as u16;
        let mut seg = Vec::with_capacity(2 + len as usize);
        seg.push(0xFF);
        seg.push(marker);
        seg.extend_from_slice(&len.to_be_bytes());
        seg.extend_from_slice(payload);
        seg
    }

    // Builds synthetic EXIF APP1 payload with DateTimeOriginal (0x9003) and synthetic GPS tag.
    fn synthetic_exif_app1_payload(datetime: &str) -> Vec<u8> {
        let mut tiff = Vec::new();
        // Little-endian TIFF header
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset

        // IFD0: 2 entries (ExifIFD 0x8769, GPSInfoIFD 0x8825)
        tiff.extend_from_slice(&2u16.to_le_bytes());
        let exif_ifd_offset = 8u32 + 2 + 24 + 4;
        tiff.extend_from_slice(&0x8769u16.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&exif_ifd_offset.to_le_bytes());

        let gps_tag_val_offset = exif_ifd_offset + 2 + 12 + 4 + 20;
        tiff.extend_from_slice(&0x8825u16.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&gps_tag_val_offset.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD

        // ExifIFD: 1 entry (DateTimeOriginal 0x9003)
        let dt_offset = exif_ifd_offset + 2 + 12 + 4;
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x9003u16.to_le_bytes());
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&20u32.to_le_bytes());
        tiff.extend_from_slice(&dt_offset.to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());

        let mut dt_bytes = datetime.as_bytes().to_vec();
        dt_bytes.push(0);
        dt_bytes.resize(20, 0);
        tiff.extend_from_slice(&dt_bytes);

        // Synthetic GPS marker bytes
        tiff.extend_from_slice(b"GPS_SYNTH_23.5505S_46.6333W");

        let mut payload = b"Exif\0\0".to_vec();
        payload.extend_from_slice(&tiff);
        payload
    }

    fn synthetic_jpeg_with_metadata() -> Vec<u8> {
        let base = minimal_8x8_jpeg();
        let mut out = vec![0xFF, 0xD8];
        out.extend_from_slice(&build_segment(
            0xE1,
            &synthetic_exif_app1_payload("2026:12:20 10:20:30"),
        ));
        out.extend_from_slice(&build_segment(
            0xE1,
            b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta>SYNTH_XMP</x:xmpmeta>",
        ));
        out.extend_from_slice(&build_segment(0xE2, b"ICC_PROFILE\0SYNTH_ICC"));
        out.extend_from_slice(&build_segment(0xED, b"Photoshop 3.0\0SYNTH_IPTC"));
        out.extend_from_slice(&build_segment(0xFE, b"SYNTH_CAMERA_COMMENT"));
        out.extend_from_slice(&base[2..]);
        out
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
            extension: ext.map(str::to_string),
            byte_size,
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
            favorite: false,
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

    // PT-BR: Verifica remoção de EXIF/GPS/XMP/IPTC/COM preservando pixels decodificados e perfil ICC.
    // EN-GB: Verifies EXIF/GPS/XMP/IPTC/COM removal while preserving decoded pixels and ICC profile.
    // AI-CTX: Proves stripping is lossless and removes sensitive metadata markers completely.
    #[test]
    fn strip_jpeg_metadata_removes_exif_gps_xmp_iptc_com_and_preserves_pixels_and_icc() {
        let jpeg = synthetic_jpeg_with_metadata();
        assert_eq!(
            extract_exif_datetime_original_from_jpeg(&jpeg).as_deref(),
            Some("2026:12:20 10:20:30")
        );
        let luma_before = decode_jpeg_to_luma(&jpeg).expect("decode original");

        let stripped = strip_jpeg_metadata(&jpeg).expect("strip metadata");
        assert_eq!(stripped.segments_removed, 4);
        assert!(stripped.bytes_removed > 0);
        assert_eq!(
            extract_exif_datetime_original_from_jpeg(&stripped.bytes),
            None
        );

        let as_lossy = String::from_utf8_lossy(&stripped.bytes);
        assert!(!as_lossy.contains("GPS_SYNTH_23.5505S_46.6333W"));
        assert!(!as_lossy.contains("SYNTH_XMP"));
        assert!(!as_lossy.contains("SYNTH_IPTC"));
        assert!(!as_lossy.contains("SYNTH_CAMERA_COMMENT"));
        assert!(as_lossy.contains("ICC_PROFILE"));

        let luma_after = decode_jpeg_to_luma(&stripped.bytes).expect("decode stripped");
        assert_eq!(luma_after, luma_before);
    }

    #[test]
    fn strip_jpeg_metadata_rejects_invalid_and_truncated_inputs() {
        assert!(strip_jpeg_metadata(b"not-a-jpeg").is_err());
        assert!(strip_jpeg_metadata(&[0xFF, 0xD8, 0xFF, 0xE1, 0x00, 0x10, 0x01]).is_err());
        assert!(strip_jpeg_metadata(&[0xFF, 0xD8, 0xFF, 0xFE, 0x00, 0x02]).is_err());
    }

    // PT-BR: Garante saída determinística, sem caminhos absolutos do host, com originais intactos.
    // EN-GB: Ensures deterministic output, no host path leakage, and untouched original files.
    // AI-CTX: Exports twice to separate directories and asserts byte-for-byte identity.
    #[test]
    fn delivery_export_is_deterministic_strips_exif_and_keeps_originals_untouched() {
        let root = TempDir::new("deterministic");
        let src_dir = root.path().join("src");
        let out_1 = root.path().join("out_1");
        let out_2 = root.path().join("out_2");
        fs::create_dir_all(&src_dir).expect("create src");

        let jpeg = synthetic_jpeg_with_metadata();
        let src_jpg = src_dir.join("alpha.jpg");
        fs::write(&src_jpg, &jpeg).expect("write alpha.jpg");

        let mut raw_bytes = b"SYNTH_RAW_HDR".to_vec();
        raw_bytes.extend_from_slice(&jpeg);
        raw_bytes.extend_from_slice(b"SYNTH_RAW_END");
        let src_raw = src_dir.join("bravo.cr3");
        fs::write(&src_raw, &raw_bytes).expect("write bravo.cr3");

        let mut raw_cand = make_candidate(src_raw.clone(), Some("cr3"), raw_bytes.len() as u64);
        raw_cand.embedded_preview = Some(EmbeddedJpegPreviewInfo {
            offset: 13,
            byte_len: jpeg.len(),
        });

        let report = make_report(vec![
            EvaluatedPhoto {
                candidate: make_candidate(src_jpg.clone(), Some("jpg"), jpeg.len() as u64),
                decision: SelectionDecision::Keep,
                overridden_rejection_reasons: Vec::new(),
            },
            EvaluatedPhoto {
                candidate: raw_cand,
                decision: SelectionDecision::Keep,
                overridden_rejection_reasons: Vec::new(),
            },
            EvaluatedPhoto {
                candidate: make_candidate(src_dir.join("skip.txt"), Some("txt"), 5),
                decision: SelectionDecision::Reject(vec![RejectionReason::UnsupportedExtension]),
                overridden_rejection_reasons: Vec::new(),
            },
        ]);

        let opts_1 = DeliveryOptions {
            output_dir: out_1.clone(),
            gallery_title: String::from("Synthetic Proofing"),
            dry_run: false,
        };
        let opts_2 = DeliveryOptions {
            output_dir: out_2.clone(),
            gallery_title: String::from("Synthetic Proofing"),
            dry_run: false,
        };

        let rep_1 = run_delivery_export(&report, &opts_1).expect("export 1");
        let rep_2 = run_delivery_export(&report, &opts_2).expect("export 2");
        assert_eq!(rep_1.total_kept, 2);
        assert_eq!(rep_1.exported, 2);
        assert_eq!(rep_1.errors, 0);
        assert_eq!(rep_2.exported, 2);

        let json_1 = fs::read_to_string(out_1.join("selections.json")).expect("read json 1");
        let json_2 = fs::read_to_string(out_2.join("selections.json")).expect("read json 2");
        let html_1 = fs::read_to_string(out_1.join("index.html")).expect("read html 1");
        let html_2 = fs::read_to_string(out_2.join("index.html")).expect("read html 2");

        assert_eq!(json_1, json_2);
        assert_eq!(html_1, html_2);
        assert!(!json_1.contains(&src_dir.to_string_lossy().to_string()));
        assert!(!html_1.contains(&src_dir.to_string_lossy().to_string()));
        assert!(!html_1.contains("http://") && !html_1.contains("https://"));

        let exported_jpg = fs::read(out_1.join("photos").join("alpha.jpg")).expect("read exported");
        assert_eq!(
            exported_jpg,
            fs::read(out_2.join("photos").join("alpha.jpg")).expect("read exported 2")
        );
        assert_eq!(
            extract_exif_datetime_original_from_jpeg(&exported_jpg),
            None
        );
        assert!(decode_jpeg_to_luma(&exported_jpg).is_some());

        // Originals remain untouched.
        assert_eq!(fs::read(&src_jpg).expect("re-read src jpg"), jpeg);
        assert_eq!(fs::read(&src_raw).expect("re-read src raw"), raw_bytes);
    }

    #[test]
    fn delivery_export_dry_run_does_not_create_directory() {
        let root = TempDir::new("dry_run");
        let src = root.path().join("photo.jpg");
        let out = root.path().join("never_created");
        fs::write(&src, synthetic_jpeg_with_metadata()).expect("write src");

        let report = make_report(vec![EvaluatedPhoto {
            candidate: make_candidate(src, Some("jpg"), 10),
            decision: SelectionDecision::Keep,
            overridden_rejection_reasons: Vec::new(),
        }]);

        let res = run_delivery_export(
            &report,
            &DeliveryOptions {
                output_dir: out.clone(),
                gallery_title: String::from("Dry Run"),
                dry_run: true,
            },
        )
        .expect("dry run");

        assert!(!out.exists());
        assert_eq!(res.planned, 1);
        assert_eq!(res.exported, 0);
    }

    #[test]
    fn delivery_export_refuses_overwrite_of_existing_bundle_files() {
        let root = TempDir::new("no_overwrite");
        let out = root.path().join("bundle");
        fs::create_dir_all(&out).expect("create bundle dir");
        let sentinel = b"keep-existing-selections";
        fs::write(out.join("selections.json"), sentinel).expect("write sentinel");

        let report = make_report(Vec::new());
        let err = run_delivery_export(&report, &DeliveryOptions::new(out.clone()))
            .expect_err("must refuse overwrite");
        assert!(matches!(err, DeliveryError::TargetAlreadyExists(_)));
        assert_eq!(fs::read(out.join("selections.json")).unwrap(), sentinel);
    }

    #[test]
    fn render_client_gallery_html_enforces_csp_privacy_meta_and_rejects_unsafe_manifest() {
        let make_manifest =
            |title: &str, filename: &str, rel_path: &str, note: &str| SelectionsManifest {
                schema_version: String::from(SELECTIONS_SCHEMA_VERSION),
                gallery_title: String::from(title),
                total_items: 1,
                selected_count: 0,
                exif_stripped: true,
                items: vec![DeliverySelectionItem {
                    id: String::from("0001"),
                    filename: String::from(filename),
                    relative_path: String::from(rel_path),
                    source_filename: String::from(filename),
                    bytes: 128,
                    fnv1a_64: None,
                    exif_stripped: true,
                    metadata_segments_removed: 2,
                    metadata_bytes_removed: 64,
                    favorite: false,
                    rating: None,
                    label: None,
                    focus_score: None,
                    client_selected: false,
                    client_note: String::from(note),
                }],
            };

        let safe_a = make_manifest(
            "Shared Title",
            "alpha.jpg",
            "photos/alpha.jpg",
            "</script><!--\u{2028}\u{2029}",
        );
        let safe_b = make_manifest("Shared Title", "bravo.jpg", "photos/bravo.jpg", "");

        let html_a = render_client_gallery_html(&safe_a).expect("render safe_a");
        let html_b = render_client_gallery_html(&safe_b).expect("render safe_b");

        assert!(html_a.contains(&format!(
            "http-equiv=\"Content-Security-Policy\" content=\"{OFFLINE_HTML_CSP}\""
        )));
        assert!(html_a.contains("<meta name=\"referrer\" content=\"no-referrer\">"));
        assert!(html_a.contains("<meta name=\"robots\" content=\"noindex, nofollow\">"));
        assert!(html_a.contains("minmax(min(100%, 280px), 1fr)"));
        assert!(html_a.contains("class=\"skip-link\" href=\"#main-content\""));
        assert!(html_a.contains("<main id=\"main-content\" tabindex=\"-1\">"));
        assert!(html_a.contains("role=\"search\" aria-label=\"Filter gallery photos\""));
        assert!(html_a.contains("<label for=\"search-input\">Filter:</label>"));
        assert!(html_a.contains("<label for=\"selection-filter\">Status:</label>"));
        assert!(html_a.contains("id=\"selected-counter\" role=\"status\" aria-live=\"polite\""));
        assert!(html_a.contains("id=\"gallery-status\" class=\"status-msg\" role=\"status\""));
        assert!(html_a.contains("id=\"storage-consent\" type=\"checkbox\""));
        assert!(html_a.contains("if (!storageEnabled) { return; }"));
        assert!(html_a.contains("prefers-reduced-motion: reduce"));
        assert!(html_a.contains("<footer class=\"site-footer\">"));
        assert!(html_a.contains("No cookies, no tracking, and no external network requests"));
        assert!(!html_a.contains("</script><!--"));
        assert!(html_a.contains("<\\/script><\\!--\\u2028\\u2029"));

        let key_line_a = html_a
            .lines()
            .find(|l| l.contains("var storageKey ="))
            .expect("storageKey line a");
        let key_line_b = html_b
            .lines()
            .find(|l| l.contains("var storageKey ="))
            .expect("storageKey line b");
        assert_ne!(
            key_line_a, key_line_b,
            "distinct galleries with same title and count must use distinct localStorage keys"
        );

        let consent_key_a = html_a
            .lines()
            .find(|l| l.contains("var consentKey ="))
            .expect("consentKey line a");
        let consent_key_b = html_b
            .lines()
            .find(|l| l.contains("var consentKey ="))
            .expect("consentKey line b");
        assert_ne!(
            consent_key_a, consent_key_b,
            "distinct galleries must use distinct localStorage consent keys"
        );

        for bad_rel in [
            "../secret.jpg",
            "https://evil.example/track.png",
            "javascript:alert(1)",
            "/etc/passwd",
        ] {
            let bad = make_manifest("Bad Gallery", "alpha.jpg", bad_rel, "");
            assert!(
                matches!(
                    render_client_gallery_html(&bad),
                    Err(DeliveryError::InvalidManifest(
                        SelectionsValidationError::UnsafePath { .. }
                    ))
                ),
                "expected UnsafePath rejection for {bad_rel}"
            );
        }
    }

    #[test]
    fn plan_delivery_filename_sanitizes_separators_and_colons() {
        assert_eq!(
            plan_delivery_filename(Path::new("a:b\\c.jpg"), 0).as_deref(),
            Some("a_b_c.jpg")
        );
        assert_eq!(plan_delivery_filename(Path::new("...jpg"), 0), None);
    }

    #[cfg(unix)]
    #[test]
    fn delivery_export_refuses_dangling_symlink_targets() {
        use std::os::unix::fs::symlink;

        let root = TempDir::new("dangling_symlink");
        let out = root.path().join("bundle");
        fs::create_dir_all(&out).expect("create bundle dir");
        let nonexistent_target = root.path().join("must_not_be_created.json");
        let selections_link = out.join("selections.json");
        symlink(&nonexistent_target, &selections_link).expect("create dangling symlink");

        let report = make_report(Vec::new());
        let err = run_delivery_export(&report, &DeliveryOptions::new(out.clone()))
            .expect_err("must refuse dangling symlink");
        assert!(matches!(err, DeliveryError::TargetAlreadyExists(_)));
        assert!(!nonexistent_target.exists());
    }
}
