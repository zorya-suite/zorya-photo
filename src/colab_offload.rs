//! Isolated, default-off contract for an optional Google Colab offload worker.
//!
//! No real network requests, notebooks, Drive uploads, or client photo transfers
//! occur in this module. Compile-time (`colab-offload` feature, default off),
//! runtime (`enabled: false` by default), and per-batch consent checks all fail
//! closed.

use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::ai_provider::{
    validate_endpoint_url, validate_env_var_name, BatchEgressAuthorization, ContentClassification,
    ProviderMode,
};
use crate::layer2_face_pose::is_valid_sha256_hex;

/// Cargo feature name that enables Colab offload dispatch (disabled by default).
pub const COLAB_OFFLOAD_FEATURE_NAME: &str = "colab-offload";

/// Schema version for Colab offload job manifests and receipts.
pub const COLAB_OFFLOAD_SCHEMA_VERSION: &str = "zorya.colab_offload.v1";

/// Conservative default cap on items per batch manifest.
pub const DEFAULT_MAX_BATCH_ITEMS: usize = 200;

/// Conservative default cap on total payload bytes per batch manifest (128 MiB).
pub const DEFAULT_MAX_PAYLOAD_BYTES: u64 = 128 * 1024 * 1024;

/// Conservative default per-job timeout in seconds (30 minutes).
pub const DEFAULT_JOB_TIMEOUT_SECS: u64 = 1_800;

/// Reports whether the compile-time `colab-offload` feature is enabled.
#[must_use]
pub const fn is_colab_offload_feature_enabled() -> bool {
    cfg!(feature = "colab-offload")
}

/// Errors returned by Colab offload validation, consent checks, and worker stubs.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum ColabOffloadError {
    #[error("colab-offload Cargo feature is disabled (compile with --features colab-offload)")]
    FeatureGateDisabled,
    #[error("colab offload runtime gate is disabled (set enabled: true explicitly)")]
    RuntimeDisabled,
    #[error("invalid colab offload config: {0}")]
    InvalidConfig(&'static str),
    #[error("invalid colab endpoint URL: {0}")]
    InvalidEndpoint(&'static str),
    #[error("invalid colab consent record: {0}")]
    InvalidConsent(&'static str),
    #[error("colab consent expired (now={now_unix_secs}, expires_at={expires_at_unix_secs})")]
    ConsentExpired {
        now_unix_secs: u64,
        expires_at_unix_secs: u64,
    },
    #[error("colab offload denied for {content_class:?}: {reason}")]
    ConsentDenied {
        content_class: ContentClassification,
        reason: &'static str,
    },
    #[error("invalid colab job manifest: {0}")]
    InvalidManifest(&'static str),
    #[error("invalid relative path in colab manifest: {0}")]
    InvalidRelativePath(&'static str),
    #[error("invalid SHA-256 hex checksum in colab manifest")]
    InvalidChecksum,
    #[error("colab batch has {items} items, exceeding limit {max_items}")]
    BatchTooLarge { items: usize, max_items: usize },
    #[error("colab batch payload is {bytes} bytes, exceeding limit {max_bytes}")]
    PayloadTooLarge { bytes: u64, max_bytes: u64 },
    #[error("colab offload worker failure: {0}")]
    WorkerFailure(&'static str),
}

/// Configuration for the optional Colab offload worker.
///
/// Defaults fail closed: `enabled: false` and `ephemeral_no_retention: false`.
/// Stores only the environment-variable **name** for optional auth tokens, never
/// the secret value itself.
#[derive(Clone, PartialEq, Eq)]
pub struct ColabOffloadConfig {
    pub enabled: bool,
    pub endpoint_url: String,
    pub auth_token_env_var: Option<String>,
    pub ephemeral_no_retention: bool,
    pub max_batch_items: usize,
    pub max_payload_bytes: u64,
    pub job_timeout_secs: u64,
}

impl Default for ColabOffloadConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            endpoint_url: String::new(),
            auth_token_env_var: None,
            ephemeral_no_retention: false,
            max_batch_items: DEFAULT_MAX_BATCH_ITEMS,
            max_payload_bytes: DEFAULT_MAX_PAYLOAD_BYTES,
            job_timeout_secs: DEFAULT_JOB_TIMEOUT_SECS,
        }
    }
}

fn redacted_endpoint_for_debug(url: &str) -> &str {
    if url.contains('@') || url.contains('?') || url.contains('#') {
        "[REDACTED_URL]"
    } else {
        url
    }
}

impl fmt::Debug for ColabOffloadConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let safe_env_var = self.auth_token_env_var.as_deref().map(|name| {
            if validate_env_var_name(name).is_ok() {
                name
            } else {
                "[REDACTED]"
            }
        });
        f.debug_struct("ColabOffloadConfig")
            .field("enabled", &self.enabled)
            .field(
                "endpoint_url",
                &redacted_endpoint_for_debug(&self.endpoint_url),
            )
            .field("auth_token_env_var", &safe_env_var)
            .field("ephemeral_no_retention", &self.ephemeral_no_retention)
            .field("max_batch_items", &self.max_batch_items)
            .field("max_payload_bytes", &self.max_payload_bytes)
            .field("job_timeout_secs", &self.job_timeout_secs)
            .finish()
    }
}

/// Explicit per-batch consent record required before restricted data may leave
/// the local machine for a third-party Colab runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColabConsentRecord {
    pub authorization: BatchEgressAuthorization,
    pub acknowledge_third_party_cloud: bool,
    pub target_runtime_label: String,
    pub expires_at_unix_secs: Option<u64>,
}

/// Allowed task classes for an isolated Colab worker job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColabTaskKind {
    SyntheticBenchmark,
    EmbeddingBatch,
    QualityScoring,
    FacePoseBatch,
}

mod content_class_serde {
    use serde::{de::Error, Deserialize, Deserializer, Serializer};

    use crate::ai_provider::ContentClassification;

    pub fn serialize<S>(value: &ContentClassification, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let label = match value {
            ContentClassification::Synthetic => "synthetic",
            ContentClassification::Public => "public",
            ContentClassification::ClientPhoto => "client_photo",
            ContentClassification::ExifGpsMetadata => "exif_gps_metadata",
            ContentClassification::PersonalData => "personal_data",
            ContentClassification::SensitiveWorkData => "sensitive_work_data",
        };
        serializer.serialize_str(label)
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<ContentClassification, D::Error>
    where
        D: Deserializer<'de>,
    {
        let s = String::deserialize(deserializer)?;
        match s.as_str() {
            "synthetic" => Ok(ContentClassification::Synthetic),
            "public" => Ok(ContentClassification::Public),
            "client_photo" => Ok(ContentClassification::ClientPhoto),
            "exif_gps_metadata" => Ok(ContentClassification::ExifGpsMetadata),
            "personal_data" => Ok(ContentClassification::PersonalData),
            "sensitive_work_data" => Ok(ContentClassification::SensitiveWorkData),
            other => Err(D::Error::unknown_variant(
                other,
                &[
                    "synthetic",
                    "public",
                    "client_photo",
                    "exif_gps_metadata",
                    "personal_data",
                    "sensitive_work_data",
                ],
            )),
        }
    }
}

/// Single input descriptor inside a Colab offload job manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColabJobInputItem {
    pub relative_path: String,
    pub byte_size: u64,
    pub sha256_hex: String,
    #[serde(with = "content_class_serde")]
    pub content_class: ContentClassification,
}

/// Serializable manifest describing a bounded batch for an optional Colab worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColabJobManifest {
    pub schema_version: String,
    pub job_id: String,
    pub batch_id: String,
    pub task: ColabTaskKind,
    pub items: Vec<ColabJobInputItem>,
    pub synthetic_only: bool,
    pub dry_run: bool,
}

/// Outcome status recorded in a worker receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColabReceiptStatus {
    DryRunApproved,
    Completed,
    Rejected,
}

/// Deterministic receipt returned by a [`ColabWorker`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ColabJobReceipt {
    pub schema_version: String,
    pub job_id: String,
    pub batch_id: String,
    pub task: ColabTaskKind,
    pub status: ColabReceiptStatus,
    pub items_accepted: usize,
    pub total_bytes: u64,
    pub remote_dispatched: bool,
    pub synthetic_only: bool,
    pub notes: Vec<String>,
}

/// Validates a relative path so bundle entries cannot escape the staging root.
pub fn validate_safe_relative_path(path: &str) -> Result<(), ColabOffloadError> {
    if path.is_empty() {
        return Err(ColabOffloadError::InvalidRelativePath(
            "path must not be empty",
        ));
    }
    if path.chars().any(|c| c.is_ascii_control()) {
        return Err(ColabOffloadError::InvalidRelativePath(
            "path must not contain control characters",
        ));
    }
    if path.contains('\\') {
        return Err(ColabOffloadError::InvalidRelativePath(
            "path must use '/' separators only",
        ));
    }
    if path.starts_with('/') || path.ends_with('/') {
        return Err(ColabOffloadError::InvalidRelativePath(
            "path must be relative and must not start or end with '/'",
        ));
    }
    let bytes = path.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(ColabOffloadError::InvalidRelativePath(
            "path must not contain a drive prefix",
        ));
    }
    for segment in path.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return Err(ColabOffloadError::InvalidRelativePath(
                "path must not contain empty, '.', or '..' segments",
            ));
        }
    }
    Ok(())
}

/// Validates every `relative_path` entry in a colab-offload control CSV before
/// any processing or catalog publication can occur.
///
/// Fails closed on the first empty/malformed CSV, missing `relative_path`
/// column, duplicate path, or invalid relative path, returning no partial list.
pub fn validate_colab_control_csv(csv_content: &str) -> Result<Vec<String>, ColabOffloadError> {
    let mut lines = csv_content.lines().filter(|line| !line.trim().is_empty());
    let Some(header_line) = lines.next() else {
        return Err(ColabOffloadError::InvalidManifest(
            "control CSV must not be empty",
        ));
    };

    let Some(path_col) = header_line
        .split(',')
        .position(|col| col.trim() == "relative_path")
    else {
        return Err(ColabOffloadError::InvalidManifest(
            "control CSV header must contain relative_path column",
        ));
    };

    let mut seen_paths = HashSet::new();
    let mut validated_paths = Vec::new();

    for line in lines {
        let Some(raw_path) = line.split(',').nth(path_col) else {
            return Err(ColabOffloadError::InvalidManifest(
                "control CSV row is missing relative_path column",
            ));
        };
        let path = raw_path
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(raw_path);
        validate_safe_relative_path(path)?;
        if !seen_paths.insert(path) {
            return Err(ColabOffloadError::InvalidManifest(
                "duplicate relative_path in control CSV",
            ));
        }
        validated_paths.push(path.to_string());
    }

    if validated_paths.is_empty() {
        return Err(ColabOffloadError::InvalidManifest(
            "control CSV must contain at least one item row",
        ));
    }

    Ok(validated_paths)
}

/// Validates Colab worker configuration without echoing raw URLs or secrets.
pub fn validate_colab_config(config: &ColabOffloadConfig) -> Result<(), ColabOffloadError> {
    if config.max_batch_items == 0 {
        return Err(ColabOffloadError::InvalidConfig(
            "max_batch_items must be greater than zero",
        ));
    }
    if config.max_payload_bytes == 0 {
        return Err(ColabOffloadError::InvalidConfig(
            "max_payload_bytes must be greater than zero",
        ));
    }
    if config.job_timeout_secs == 0 {
        return Err(ColabOffloadError::InvalidConfig(
            "job_timeout_secs must be greater than zero",
        ));
    }
    if let Some(ref env_var) = config.auth_token_env_var {
        validate_env_var_name(env_var).map_err(|_| {
            ColabOffloadError::InvalidConfig(
                "auth_token_env_var must be a valid env var name, never a raw secret",
            )
        })?;
    }
    if config.endpoint_url.contains(['?', '#']) {
        return Err(ColabOffloadError::InvalidEndpoint(
            "endpoint URL must not contain query parameters or fragments",
        ));
    }
    validate_endpoint_url(ProviderMode::OpenAiCompatibleRemote, &config.endpoint_url).map_err(
        |_| {
            ColabOffloadError::InvalidEndpoint(
                "endpoint URL must use https:// (or loopback http://) without embedded credentials",
            )
        },
    )?;
    Ok(())
}

fn validate_identifier(value: &str, err_msg: &'static str) -> Result<(), ColabOffloadError> {
    if value.is_empty()
        || value
            .chars()
            .any(|c| c.is_whitespace() || c.is_ascii_control())
    {
        return Err(ColabOffloadError::InvalidManifest(err_msg));
    }
    Ok(())
}

/// Validates a job manifest against schema rules, path safety, checksums, and limits.
/// Returns the checked total payload size in bytes.
pub fn validate_colab_manifest(
    manifest: &ColabJobManifest,
    config: &ColabOffloadConfig,
) -> Result<u64, ColabOffloadError> {
    if manifest.schema_version != COLAB_OFFLOAD_SCHEMA_VERSION {
        return Err(ColabOffloadError::InvalidManifest(
            "unsupported schema_version",
        ));
    }
    validate_identifier(
        &manifest.job_id,
        "job_id must be non-empty and contain no whitespace or control characters",
    )?;
    validate_identifier(
        &manifest.batch_id,
        "batch_id must be non-empty and contain no whitespace or control characters",
    )?;
    if manifest.items.is_empty() {
        return Err(ColabOffloadError::InvalidManifest(
            "manifest must contain at least one item",
        ));
    }
    if manifest.items.len() > config.max_batch_items {
        return Err(ColabOffloadError::BatchTooLarge {
            items: manifest.items.len(),
            max_items: config.max_batch_items,
        });
    }

    let mut seen_paths = HashSet::with_capacity(manifest.items.len());
    let mut total_bytes: u64 = 0;

    for item in &manifest.items {
        validate_safe_relative_path(&item.relative_path)?;
        if !seen_paths.insert(item.relative_path.as_str()) {
            return Err(ColabOffloadError::InvalidManifest(
                "duplicate relative_path in manifest items",
            ));
        }
        if item.byte_size == 0 {
            return Err(ColabOffloadError::InvalidManifest(
                "item byte_size must be greater than zero",
            ));
        }
        if !is_valid_sha256_hex(&item.sha256_hex) {
            return Err(ColabOffloadError::InvalidChecksum);
        }
        if manifest.synthetic_only && item.content_class != ContentClassification::Synthetic {
            return Err(ColabOffloadError::InvalidManifest(
                "synthetic_only manifest may contain only Synthetic items",
            ));
        }
        total_bytes =
            total_bytes
                .checked_add(item.byte_size)
                .ok_or(ColabOffloadError::PayloadTooLarge {
                    bytes: u64::MAX,
                    max_bytes: config.max_payload_bytes,
                })?;
    }

    if total_bytes > config.max_payload_bytes {
        return Err(ColabOffloadError::PayloadTooLarge {
            bytes: total_bytes,
            max_bytes: config.max_payload_bytes,
        });
    }

    Ok(total_bytes)
}

/// Evaluates explicit per-batch consent for every item in a Colab job manifest.
pub fn evaluate_colab_consent(
    config: &ColabOffloadConfig,
    manifest: &ColabJobManifest,
    consent: Option<&ColabConsentRecord>,
    now_unix_secs: u64,
) -> Result<(), ColabOffloadError> {
    if let Some(record) = consent {
        if let Some(expires_at) = record.expires_at_unix_secs {
            if now_unix_secs >= expires_at {
                return Err(ColabOffloadError::ConsentExpired {
                    now_unix_secs,
                    expires_at_unix_secs: expires_at,
                });
            }
        }
        if !record.authorization.batch_id.is_empty()
            && record.authorization.batch_id != manifest.batch_id
        {
            return Err(ColabOffloadError::InvalidConsent(
                "consent batch_id does not match manifest batch_id",
            ));
        }
    }

    for item in &manifest.items {
        if !item.content_class.is_restricted() {
            continue;
        }
        if !config.ephemeral_no_retention {
            return Err(ColabOffloadError::ConsentDenied {
                content_class: item.content_class,
                reason: "ephemeral_no_retention must be true for restricted data",
            });
        }
        let Some(record) = consent else {
            return Err(ColabOffloadError::ConsentDenied {
                content_class: item.content_class,
                reason: "explicit per-batch consent record is required",
            });
        };
        if !record.authorization.explicit_operator_opt_in {
            return Err(ColabOffloadError::ConsentDenied {
                content_class: item.content_class,
                reason: "explicit_operator_opt_in must be true",
            });
        }
        if !record.acknowledge_third_party_cloud {
            return Err(ColabOffloadError::ConsentDenied {
                content_class: item.content_class,
                reason: "acknowledge_third_party_cloud must be true",
            });
        }
        if record.authorization.batch_id.is_empty()
            || record.authorization.batch_id != manifest.batch_id
        {
            return Err(ColabOffloadError::ConsentDenied {
                content_class: item.content_class,
                reason: "consent batch_id must match manifest batch_id exactly",
            });
        }
        if !record
            .authorization
            .allowed_content_classes
            .contains(&item.content_class)
        {
            return Err(ColabOffloadError::ConsentDenied {
                content_class: item.content_class,
                reason: "content_class is not listed in allowed_content_classes",
            });
        }
    }

    Ok(())
}

/// Pluggable boundary for an optional Colab worker implementation.
pub trait ColabWorker {
    fn worker_id(&self) -> &'static str;

    fn submit_job(
        &self,
        config: &ColabOffloadConfig,
        manifest: &ColabJobManifest,
        consent: Option<&ColabConsentRecord>,
        now_unix_secs: u64,
    ) -> Result<ColabJobReceipt, ColabOffloadError>;
}

/// Fail-closed default worker that never executes jobs.
#[derive(Debug, Default, Clone, Copy)]
pub struct DisabledColabWorker;

impl ColabWorker for DisabledColabWorker {
    fn worker_id(&self) -> &'static str {
        "disabled-colab-worker"
    }

    fn submit_job(
        &self,
        _config: &ColabOffloadConfig,
        _manifest: &ColabJobManifest,
        _consent: Option<&ColabConsentRecord>,
        _now_unix_secs: u64,
    ) -> Result<ColabJobReceipt, ColabOffloadError> {
        if !is_colab_offload_feature_enabled() {
            return Err(ColabOffloadError::FeatureGateDisabled);
        }
        Err(ColabOffloadError::RuntimeDisabled)
    }
}

/// Offline dry-run worker that validates config, manifest, and consent without
/// performing any network or filesystem I/O.
#[derive(Debug, Default, Clone, Copy)]
pub struct DryRunColabWorker;

impl ColabWorker for DryRunColabWorker {
    fn worker_id(&self) -> &'static str {
        "dry-run-colab-worker"
    }

    fn submit_job(
        &self,
        config: &ColabOffloadConfig,
        manifest: &ColabJobManifest,
        consent: Option<&ColabConsentRecord>,
        now_unix_secs: u64,
    ) -> Result<ColabJobReceipt, ColabOffloadError> {
        if !config.enabled {
            return Err(ColabOffloadError::RuntimeDisabled);
        }
        validate_colab_config(config)?;
        let total_bytes = validate_colab_manifest(manifest, config)?;
        evaluate_colab_consent(config, manifest, consent, now_unix_secs)?;
        if !manifest.dry_run {
            return Err(ColabOffloadError::InvalidManifest(
                "dry-run worker accepts only manifests with dry_run: true",
            ));
        }

        Ok(ColabJobReceipt {
            schema_version: COLAB_OFFLOAD_SCHEMA_VERSION.to_string(),
            job_id: manifest.job_id.clone(),
            batch_id: manifest.batch_id.clone(),
            task: manifest.task,
            status: ColabReceiptStatus::DryRunApproved,
            items_accepted: manifest.items.len(),
            total_bytes,
            remote_dispatched: false,
            synthetic_only: manifest.synthetic_only,
            notes: vec![
                "offline dry-run only; no network dispatch or Colab execution performed"
                    .to_string(),
            ],
        })
    }
}

/// Central entrypoint enforcing compile-time gate, runtime gate, config
/// validation, manifest validation, and explicit consent before invoking `worker`.
pub fn dispatch_colab_job(
    worker: &dyn ColabWorker,
    config: &ColabOffloadConfig,
    manifest: &ColabJobManifest,
    consent: Option<&ColabConsentRecord>,
    now_unix_secs: u64,
) -> Result<ColabJobReceipt, ColabOffloadError> {
    if !is_colab_offload_feature_enabled() {
        return Err(ColabOffloadError::FeatureGateDisabled);
    }
    if !config.enabled {
        return Err(ColabOffloadError::RuntimeDisabled);
    }
    validate_colab_config(config)?;
    validate_colab_manifest(manifest, config)?;
    evaluate_colab_consent(config, manifest, consent, now_unix_secs)?;
    worker.submit_job(config, manifest, consent, now_unix_secs)
}
