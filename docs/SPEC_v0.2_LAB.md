# Zorya Photo — v0.2 Lab Specification (Increment 1: Non-Destructive Batch Export)

**Status:** Active for v0.2 Lab Increment 1  
**Crate:** `zorya-photo` (`0.1.0` baseline @ `7c9ef22`)  
**License:** `MIT OR Apache-2.0`

---

## 1. Provenance, License & Reversa Status

- **Source baseline:** `zorya-suite/zorya-photo` commit `7c9ef22` (after PR #2 and PR #3 merge).
- **License verification (in-repo):** `Cargo.toml` declares `license = "MIT OR Apache-2.0"`, backed by `LICENSE-MIT` (`Copyright (c) 2026 zorya-suite`) and `LICENSE-APACHE` in the repository root.
- **Data policy:** Derived exclusively from the ready open-source repository and synthetic test fixtures. No closed code, personal/client/work data, or discontinued private config was inspected or referenced.
- **Reversa tool status:** Neither a `reversa` CLI binary nor a `reversa` skill is installed or accessible in this environment (`which reversa` returned empty; no matches in available skills or `/opt`, `/usr/local/bin`, `~/.local`, `~/.gemini/skills`). Per policy, Reversa use **stopped before any external download or third-party skill installation**; this specification was authored manually in Reversa style from the ready system.

---

## 2. Ready System Baseline (v0.1 Settled Architecture)

Zorya Photo v0.1 established a library-first Rust architecture with a thin `clap` CLI (`src/main.rs`) and minimal dependencies (`clap`, `serde`, `serde_json`, `thiserror`, `zune-jpeg`, optional `tract-onnx` behind `ml-eyes`):

- `model` — Domain types (`PhotoCandidate`, `SelectionCriteria`, `RejectionReason`, `SelectionDecision`, `EvaluatedPhoto`, `SelectionReport`).
- `scanner` — Deterministic directory traversal sorted by `path` ascending.
- `raw_meta` — Read-only RAW/XMP/EXIF/embedded JPEG preview extraction, `fnv1a_64` checksum helper, atomic XMP sidecar writer.
- `focus` — Laplacian variance focus scoring on decoded JPEG previews and face regions.
- `eyes` — Eye-state analysis contract with optional `ml-eyes` ONNX backend.
- `selector` — Pure deterministic evaluation, duplicate/burst grouping, favorites override, sorting, and `rejection_reason_counts`.
- `csv_export` & `picks_export` — Atomic, non-overwriting RFC 4180 CSV and plain-text picks list exporters.
- `viewer` — Self-contained HTML contact sheet generator.

All settled v0.1 contracts and `SelectionReport` JSON output remain unchanged.

---

## 3. v0.2 Lab Scope — Increment 1 (Non-Destructive Batch Export)

### 3.1 Goal

Provide a deterministic, opt-in, non-destructive batch export step for **`Keep` candidates only**, preserving final sorted `SelectionReport` order, without modifying source files or overwriting existing destinations.

### 3.2 Export Modes

- `copy` *(default)*: Writes a byte-exact copy of each kept source file.
- `preview_jpeg` (CLI: `preview-jpeg`): Extracts the embedded JPEG preview from kept RAW files (via `extract_raw_metadata_from_file`), or copies `.jpg`/`.jpeg` candidates directly. Kept candidates with neither an embedded preview nor a `.jpg`/`.jpeg` extension are recorded as `skipped_no_preview`.

### 3.3 Deterministic Naming & Collision Disambiguation

- Optional `--lab-prefix <PREFIX>` is prepended to the output filename. Validation rejects `/`, `\`, `..`, and `\0`.
- Filenames:
  - `copy`: `{prefix}{stem}{suffix}.{ext}` (or `{prefix}{stem}{suffix}` when no extension exists).
  - `preview_jpeg`: `{prefix}{stem}_preview{suffix}.jpg`.
- In-batch collisions (e.g. from recursive scans) are tracked case-insensitively and disambiguated deterministically with `_2`, `_3`, ... before the extension (`collision_index == 0` has no suffix).

### 3.4 Safety & Atomicity Guarantees

- Source files are opened read-only and are never modified, moved, or deleted.
- Writes use a unique temporary file in the target directory (`create_new(true)` + `write_all` + `flush` + `sync_all` + pre-rename existence check + `rename`); temp files are removed on error.
- Pre-existing destination files (or destination equal to source path) are skipped with status `skipped_existing` and never overwritten.
- `--lab-dry-run` computes planned destinations and statuses without creating `output_dir` or writing any file inside it.
- `--lab-manifest <FILE>` writes pretty-printed `LabBatchReport` JSON atomically, refusing to overwrite an existing file and requiring an existing parent directory. Each exported item includes `bytes_written` and its `fnv1a_64` hex checksum (`0x...`).
- Per-file read/write errors are recorded as `error` items without aborting the remaining batch.

### 3.5 Report Invariant

```text
total_kept == exported + planned + skipped_existing + skipped_no_preview + errors == items.len()
```

### 3.6 Thin CLI Contract

| Flag | Default | Description |
| --- | --- | --- |
| `--lab-export-dir <DIR>` | *(none)* | Enable non-destructive Lab batch export of `Keep` candidates into `<DIR>`. |
| `--lab-export-mode <MODE>` | `copy` | Export mode: `copy` or `preview-jpeg`. |
| `--lab-prefix <PREFIX>` | *(none)* | Optional filename prefix (rejects `/`, `\`, `..`, `\0`). |
| `--lab-dry-run` | `false` | Plan destinations and counts without creating `<DIR>` or writing files. |
| `--lab-manifest <FILE>` | *(none)* | Atomically write `LabBatchReport` JSON manifest (never overwrites). |

`--lab-dry-run`, `--lab-manifest`, and `--lab-prefix` require `--lab-export-dir` and fail fast before scanning if passed alone.

---

## 4. Explicit Non-Goals for Increment 1

- Destructive moves, renames, or deletions of source photos.
- RAW demosaicing, colour grading, tone-mapping, or resizing.
- GUI, TUI, HTTP/web server, or cloud/network sync.
- New external Cargo dependencies or third-party hooks/plugins.
- Breaking changes to v0.1 `SelectionReport` JSON schema.

---

## 5. Acceptance Criteria & Verification Matrix

1. **Unit tests (`src/lab_export.rs`):**
   - Prefix validation (valid vs `/`, `\`, `..`, `\0`).
   - `copy` mode exports only `Keep` items, preserves exact bytes and FNV-1a checksums, disambiguates recursive collisions (`_2`), and skips pre-existing destination files.
   - `preview_jpeg` mode extracts RAW embedded JPEG previews, copies `.jpg`, and records `skipped_no_preview` otherwise.
   - `dry_run` reports `planned` / `skipped_existing` / `skipped_no_preview` without creating `output_dir`.
   - `write_lab_manifest` writes valid JSON, refuses overwrite, and fails on missing parent directory.
2. **CLI acceptance tests (`tests/cli.rs`):**
   - End-to-end `dry-run` -> `copy` + manifest -> idempotent re-run with synthetic fixtures and byte-for-byte unchanged source directory verification.
   - `preview-jpeg` mode and fail-fast safety guards (`--lab-dry-run`/`--lab-manifest` without `--lab-export-dir`, invalid `--lab-prefix`, manifest overwrite refusal).
3. **Quality gates:**
   - `cargo fmt --check`
   - `cargo clippy --workspace --all-targets -- -D warnings`
   - `cargo test --workspace`
