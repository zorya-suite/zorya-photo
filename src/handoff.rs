use crate::delivery::{
    validate_selections_manifest, DeliverySelectionItem, SelectionsManifest,
    SelectionsValidationError, SELECTIONS_SCHEMA_VERSION,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

// PT-BR: Versão do contrato de saída determinístico do relatório de rejeição de handoff.
// EN-GB: Deterministic contract version for the handoff rejection report output.
// AI-CTX: Paired with `SELECTIONS_SCHEMA_VERSION` (`zorya.selections.v1`); zero timestamps or random IDs.
pub const HANDOFF_REJECTION_REPORT_VERSION: &str = "zorya.handoff.rejections.v1";

// PT-BR: Espelho estrito de `DeliverySelectionItem` com `deny_unknown_fields`.
// EN-GB: Strict mirror of `DeliverySelectionItem` with `deny_unknown_fields`.
// AI-CTX: Rejects payloads outside the v0.1/v1 selection handoff contract before any folder is read.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictDeliverySelectionItem {
    id: String,
    filename: String,
    relative_path: String,
    source_filename: String,
    bytes: u64,
    fnv1a_64: Option<String>,
    exif_stripped: bool,
    metadata_segments_removed: usize,
    metadata_bytes_removed: usize,
    favorite: bool,
    rating: Option<i8>,
    label: Option<String>,
    focus_score: Option<f64>,
    client_selected: bool,
    client_note: String,
}

impl From<StrictDeliverySelectionItem> for DeliverySelectionItem {
    fn from(item: StrictDeliverySelectionItem) -> Self {
        Self {
            id: item.id,
            filename: item.filename,
            relative_path: item.relative_path,
            source_filename: item.source_filename,
            bytes: item.bytes,
            fnv1a_64: item.fnv1a_64,
            exif_stripped: item.exif_stripped,
            metadata_segments_removed: item.metadata_segments_removed,
            metadata_bytes_removed: item.metadata_bytes_removed,
            favorite: item.favorite,
            rating: item.rating,
            label: item.label,
            focus_score: item.focus_score,
            client_selected: item.client_selected,
            client_note: item.client_note,
        }
    }
}

// PT-BR: Espelho estrito de `SelectionsManifest` com `deny_unknown_fields`.
// EN-GB: Strict mirror of `SelectionsManifest` with `deny_unknown_fields`.
// AI-CTX: Ensures missing required fields and unexpected extra fields fail closed with explicit codes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StrictSelectionsManifest {
    schema_version: String,
    gallery_title: String,
    total_items: usize,
    selected_count: usize,
    exif_stripped: bool,
    items: Vec<StrictDeliverySelectionItem>,
}

impl From<StrictSelectionsManifest> for SelectionsManifest {
    fn from(strict: StrictSelectionsManifest) -> Self {
        Self {
            schema_version: strict.schema_version,
            gallery_title: strict.gallery_title,
            total_items: strict.total_items,
            selected_count: strict.selected_count,
            exif_stripped: strict.exif_stripped,
            items: strict.items.into_iter().map(Into::into).collect(),
        }
    }
}

// PT-BR: Erros estritos de validação do contrato de handoff com códigos explícitos.
// EN-GB: Strict handoff contract validation errors with explicit error codes.
// AI-CTX: Every variant maps deterministically to a stable string code via `code()`.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum HandoffValidationError {
    #[error("[E_INVALID_JSON] malformed or invalid handoff JSON: {0}")]
    InvalidJson(String),
    #[error("[E_MISSING_FIELD] missing required field in handoff payload: {0}")]
    MissingField(String),
    #[error("[E_UNKNOWN_FIELD] unexpected field outside handoff contract: {0}")]
    UnknownField(String),
    #[error("[E_UNSUPPORTED_SCHEMA] expected `{expected}`, got `{actual}`")]
    UnsupportedSchema {
        expected: &'static str,
        actual: String,
    },
    #[error("[E_TOTAL_ITEMS_MISMATCH] declared {declared}, actual {actual}")]
    TotalItemsMismatch { declared: usize, actual: usize },
    #[error("[E_SELECTED_COUNT_MISMATCH] declared {declared}, actual {actual}")]
    SelectedCountMismatch { declared: usize, actual: usize },
    #[error("[E_INVALID_ITEM_ID] invalid item id at index {index}: {reason}")]
    InvalidItemId { index: usize, reason: &'static str },
    #[error("[E_DUPLICATE_ITEM_ID] duplicate item id: `{id}`")]
    DuplicateItemId { id: String },
    #[error("[E_UNSAFE_PATH] unsafe or invalid path in `{field}` for item `{id}`")]
    UnsafePath { id: String, field: &'static str },
    #[error("[E_INVALID_CHECKSUM] invalid fnv1a_64 checksum format for item `{id}`")]
    InvalidChecksum { id: String },
    #[error("[E_RATING_OUT_OF_RANGE] rating out of range (-1..=5) for item `{id}`: {rating}")]
    RatingOutOfRange { id: String, rating: i8 },
    #[error("[E_NON_FINITE_FOCUS_SCORE] non-finite focus_score for item `{id}`")]
    NonFiniteFocusScore { id: String },
}

impl HandoffValidationError {
    // PT-BR: Retorna o código de erro estável e explícito para logs, CLI e testes.
    // EN-GB: Returns the stable, explicit error code for logs, CLI, and tests.
    // AI-CTX: Stable contract codes allow callers to match failures without parsing prose messages.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::InvalidJson(_) => "E_INVALID_JSON",
            Self::MissingField(_) => "E_MISSING_FIELD",
            Self::UnknownField(_) => "E_UNKNOWN_FIELD",
            Self::UnsupportedSchema { .. } => "E_UNSUPPORTED_SCHEMA",
            Self::TotalItemsMismatch { .. } => "E_TOTAL_ITEMS_MISMATCH",
            Self::SelectedCountMismatch { .. } => "E_SELECTED_COUNT_MISMATCH",
            Self::InvalidItemId { .. } => "E_INVALID_ITEM_ID",
            Self::DuplicateItemId { .. } => "E_DUPLICATE_ITEM_ID",
            Self::UnsafePath { .. } => "E_UNSAFE_PATH",
            Self::InvalidChecksum { .. } => "E_INVALID_CHECKSUM",
            Self::RatingOutOfRange { .. } => "E_RATING_OUT_OF_RANGE",
            Self::NonFiniteFocusScore { .. } => "E_NON_FINITE_FOCUS_SCORE",
        }
    }
}

impl From<SelectionsValidationError> for HandoffValidationError {
    fn from(err: SelectionsValidationError) -> Self {
        match err {
            SelectionsValidationError::InvalidJson(msg) => Self::InvalidJson(msg),
            SelectionsValidationError::UnsupportedSchemaVersion { expected, actual } => {
                Self::UnsupportedSchema { expected, actual }
            }
            SelectionsValidationError::TotalItemsMismatch { declared, actual } => {
                Self::TotalItemsMismatch { declared, actual }
            }
            SelectionsValidationError::SelectedCountMismatch { declared, actual } => {
                Self::SelectedCountMismatch { declared, actual }
            }
            SelectionsValidationError::InvalidItemId { index, reason } => {
                Self::InvalidItemId { index, reason }
            }
            SelectionsValidationError::DuplicateItemId { id } => Self::DuplicateItemId { id },
            SelectionsValidationError::UnsafePath { id, field } => Self::UnsafePath { id, field },
            SelectionsValidationError::InvalidChecksum { id } => Self::InvalidChecksum { id },
            SelectionsValidationError::RatingOutOfRange { id, rating } => {
                Self::RatingOutOfRange { id, rating }
            }
            SelectionsValidationError::NonFiniteFocusScore { id } => {
                Self::NonFiniteFocusScore { id }
            }
        }
    }
}

// PT-BR: Entrada determinística para um item não selecionado no relatório de rejeição.
// EN-GB: Deterministic entry for a non-selected item in the rejection report.
// AI-CTX: Uses relative paths only; never emits host absolute paths or client PII.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffRejectionEntry {
    pub id: String,
    pub relative_path: String,
    pub reason: String,
}

// PT-BR: Relatório determinístico de rejeições derivado de um manifesto de handoff válido.
// EN-GB: Deterministic rejection report derived from a validated handoff manifest.
// AI-CTX: Entries are sorted by `(id, relative_path)` so output is stable regardless of input order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandoffRejectionReport {
    pub report_version: String,
    pub source_schema_version: String,
    pub total_items: usize,
    pub picked_count: usize,
    pub rejected_count: usize,
    pub rejections: Vec<HandoffRejectionEntry>,
}

// PT-BR: Saída consolidada e determinística do validador de handoff (lista de picks + relatório de rejeição).
// EN-GB: Consolidated deterministic output from the handoff validator (picks list + rejection report).
// AI-CTX: Generated purely in-memory from validated data; zero disk or network access.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandoffOutput {
    pub picks_list: String,
    pub rejection_report: HandoffRejectionReport,
}

// PT-BR: Classifica erros do `serde_json` em campo ausente, campo desconhecido ou JSON inválido.
// EN-GB: Classifies `serde_json` errors into missing field, unknown field, or invalid JSON.
// AI-CTX: Keeps explicit contract error codes without pulling in extra parser dependencies.
fn classify_serde_error(err: serde_json::Error) -> HandoffValidationError {
    let msg = err.to_string();
    if msg.starts_with("missing field `") {
        HandoffValidationError::MissingField(msg)
    } else if msg.starts_with("unknown field `") {
        HandoffValidationError::UnknownField(msg)
    } else {
        HandoffValidationError::InvalidJson(msg)
    }
}

// PT-BR: Faz parsing estrito e valida o contrato de um payload JSON de handoff antes de ler qualquer pasta.
// EN-GB: Strictly parses and validates a handoff JSON payload contract before reading any folder.
// AI-CTX: Rejects extra fields, missing fields, malformed JSON, duplicate IDs, and unsafe paths.
pub fn validate_handoff_json(input: &str) -> Result<SelectionsManifest, HandoffValidationError> {
    let strict: StrictSelectionsManifest =
        serde_json::from_str(input).map_err(classify_serde_error)?;
    let manifest = SelectionsManifest::from(strict);
    validate_handoff_manifest(&manifest)?;
    Ok(manifest)
}

// PT-BR: Valida um `SelectionsManifest` em memória reaproveitando as regras canônicas de `delivery.rs`.
// EN-GB: Validates an in-memory `SelectionsManifest` by reusing the canonical rules from `delivery.rs`.
// AI-CTX: Single source of truth for schema version, counts, IDs, paths, checksums, ratings, and focus scores.
pub fn validate_handoff_manifest(
    manifest: &SelectionsManifest,
) -> Result<(), HandoffValidationError> {
    validate_selections_manifest(manifest).map_err(HandoffValidationError::from)
}

// PT-BR: Gera deterministicamente a lista de picks (LF, ordenada por ID) e o relatório de rejeições.
// EN-GB: Deterministically generates the picks list (LF, sorted by ID) and the rejection report.
// AI-CTX: Calls `validate_handoff_manifest` first so invalid in-memory manifests also fail closed.
pub fn build_handoff_outputs(
    manifest: &SelectionsManifest,
) -> Result<HandoffOutput, HandoffValidationError> {
    validate_handoff_manifest(manifest)?;

    let mut picked: Vec<(&str, &str)> = Vec::new();
    let mut rejections: Vec<HandoffRejectionEntry> = Vec::new();

    for item in &manifest.items {
        if item.client_selected {
            picked.push((item.id.as_str(), item.relative_path.as_str()));
        } else {
            let reason = if item.client_note.trim().is_empty() {
                String::from("not_selected")
            } else {
                item.client_note.trim().to_string()
            };
            rejections.push(HandoffRejectionEntry {
                id: item.id.clone(),
                relative_path: item.relative_path.clone(),
                reason,
            });
        }
    }

    picked.sort_unstable();
    rejections.sort_unstable_by(|a, b| {
        a.id.cmp(&b.id)
            .then_with(|| a.relative_path.cmp(&b.relative_path))
    });

    let mut picks_list = String::new();
    for (_id, rel_path) in &picked {
        picks_list.push_str(rel_path);
        picks_list.push('\n');
    }

    let picked_count = picked.len();
    let rejected_count = rejections.len();

    Ok(HandoffOutput {
        picks_list,
        rejection_report: HandoffRejectionReport {
            report_version: String::from(HANDOFF_REJECTION_REPORT_VERSION),
            source_schema_version: String::from(SELECTIONS_SCHEMA_VERSION),
            total_items: manifest.total_items,
            picked_count,
            rejected_count,
            rejections,
        },
    })
}

// PT-BR: Valida um JSON de handoff e gera lista de picks e relatório de rejeições em uma única chamada.
// EN-GB: Validates a handoff JSON payload and generates picks list and rejection report in one call.
// AI-CTX: Preferred entry point for pre-flight validation before touching any real photo directory.
pub fn validate_and_build_handoff(input: &str) -> Result<HandoffOutput, HandoffValidationError> {
    let manifest = validate_handoff_json(input)?;
    build_handoff_outputs(&manifest)
}
