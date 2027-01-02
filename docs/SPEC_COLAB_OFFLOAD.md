# Zorya Optional Colab Offload Worker — Specification

**Status:** Draft Contract (Issue #31 — isolated, default-off, dry-run/synthetic only)  
**Crate:** `zorya-photo`  
**Feature Gate:** `colab-offload` *(disabled by default; `default = []`)*  
**Schema Version:** `zorya.colab_offload.v1`  
**Dependencies Added:** None (pure `std`, `serde`, `thiserror`; reuses `crate::ai_provider` and `crate::layer2_face_pose` validators)

---

## 1. Goal & Scope

Define an isolated, typed, fail-closed contract for an **optional** Google Colab worker that could process heavy batch workloads when local hardware (e.g. RAM/VRAM) is constrained.

Out of scope in this increment:
- No real Colab notebook, Google Drive integration, or HTTP network dispatch.
- No client photos, no real Lightroom catalogs, no new API keys, and zero cloud spend.
- Pedro prefers **Lightroom normal**; this contract never touches a live catalog or pushes Lightroom Classic.

---

## 2. Default-Off Gates (Defense in Depth)

1. **Compile-time gate:** Cargo feature `colab-offload` is **off by default** (`default = []`). Without `--features colab-offload`, `dispatch_colab_job` and `DisabledColabWorker::submit_job` fail closed with `ColabOffloadError::FeatureGateDisabled`.
2. **Runtime gate:** `ColabOffloadConfig::default()` sets `enabled: false` and `ephemeral_no_retention: false`. Even when compiled with `--features colab-offload`, dispatch fails closed with `ColabOffloadError::RuntimeDisabled` unless the caller explicitly sets `enabled: true`.
3. **Dry-run isolation:** `DryRunColabWorker` validates configuration, manifest, limits, and consent strictly offline and only accepts `manifest.dry_run == true`. It returns a deterministic `ColabJobReceipt` with `remote_dispatched: false`.

---

## 3. Explicit Per-Batch Consent

Reuses `ContentClassification` and `BatchEgressAuthorization` from `crate::ai_provider`:

- **Non-restricted classes (`Synthetic`, `Public`):** Allowed when the compile-time and runtime gates are enabled and the manifest passes validation. If a `ColabConsentRecord` is still supplied, its expiration and `batch_id` (when non-empty) are enforced.
- **Restricted classes (`ClientPhoto`, `ExifGpsMetadata`, `PersonalData`, `SensitiveWorkData`):** Denied unconditionally unless **all** of the following hold:
  1. `config.ephemeral_no_retention == true` (worker guarantees no persistent retention).
  2. A `ColabConsentRecord` is present.
  3. `consent.authorization.explicit_operator_opt_in == true`.
  4. `consent.acknowledge_third_party_cloud == true` (operator acknowledges execution on third-party cloud infrastructure).
  5. `consent.authorization.batch_id` is non-empty and matches `manifest.batch_id` exactly.
  6. Every restricted item's `ContentClassification` is explicitly listed in `consent.authorization.allowed_content_classes`.
  7. If `consent.expires_at_unix_secs` is set, `now_unix_secs < expires_at_unix_secs`.

---

## 4. Transport, Secret Hygiene & Path Safety

| Guard | Rule / Default | Error Variant |
| --- | --- | --- |
| **Endpoint URL** | Reuses `ai_provider::validate_endpoint_url(ProviderMode::OpenAiCompatibleRemote, url)`: requires `https://` for non-loopback hosts, blocks embedded credentials and query secrets; also rejects any `?` or `#` | `ColabOffloadError::InvalidEndpoint` |
| **Auth token env var** | Stores **only** the env var **name** (`[A-Z_][A-Z0-9_]*` via `ai_provider::validate_env_var_name`), never secret values; `Debug` redacts suspicious URLs/names | `ColabOffloadError::InvalidConfig` |
| **Relative paths** | Rejects empty paths, absolute paths, `\`, drive prefixes (`C:`), `.`/`..`, empty segments (`//`), trailing `/`, control chars, and duplicate paths | `ColabOffloadError::InvalidRelativePath` / `InvalidManifest` |
| **Checksums** | Every item must carry a valid 64-char lowercase hex SHA-256 (`layer2_face_pose::is_valid_sha256_hex`) | `ColabOffloadError::InvalidChecksum` |
| **Batch item limit** | Default `DEFAULT_MAX_BATCH_ITEMS = 200` (must be `> 0`) | `ColabOffloadError::BatchTooLarge` |
| **Payload byte limit** | Default `DEFAULT_MAX_PAYLOAD_BYTES = 128 MiB` (checked-sum overflow-safe) | `ColabOffloadError::PayloadTooLarge` |
| **Job timeout** | Default `DEFAULT_JOB_TIMEOUT_SECS = 1_800` (must be `> 0`) | `ColabOffloadError::InvalidConfig` |

---

## 5. Worker Contract

- `ColabWorker` trait abstracts execution behind `submit_job(&self, config, manifest, consent, now_unix_secs)`.
- `DisabledColabWorker`: default fail-closed stub.
- `DryRunColabWorker`: offline synthetic validator returning `ColabReceiptStatus::DryRunApproved` with `remote_dispatched: false`.
- `dispatch_colab_job`: central entrypoint that enforces compile-time gate, runtime gate, config validation, manifest validation, and consent evaluation before delegating to a `ColabWorker`.

---

## 6. Verification

Tests in `tests/colab_offload.rs` use **only synthetic fixtures** and cover default-off gating, runtime gating, config/URL/env-var hygiene, `Debug` redaction, relative path traversal blocking, duplicate paths, checksum validation, batch/payload limits, consent expiration/mismatch/retention denials, and dry-run isolation.
