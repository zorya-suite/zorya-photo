# Zorya Photo — v0.1 Specification

**Status:** Locked for v0.1 implementation  
**Crate:** `zorya-photo` (`0.1.0`)  
**License:** `MIT OR Apache-2.0`

---

## 1. Purpose & v0.1 Scope

Zorya Photo v0.1 establishes a minimal, idiomatic, and deterministic Rust foundation for **photo selection and culling** based strictly on filesystem metadata.

In v0.1, the system:
1. Traverses a target directory (optionally recursively) to collect candidate file metadata without decoding image payloads.
2. Evaluates each candidate deterministically against configurable selection criteria (allowed extensions, empty-file check, minimum byte size, optional maximum byte size).
3. Produces a structured `SelectionReport` via a pure library API and exposes it through a thin CLI supporting human-readable output and `--json`.

---

## 2. Supported Default Extensions

By default, the following photo file extensions are recognized and matched **case-insensitively** without a leading dot:

- `jpg`
- `jpeg`
- `png`
- `cr3`
- `dng`
- `tif`
- `tiff`

Extension normalization strips any leading `.` and converts ASCII characters to lowercase (e.g., `.CR3` -> `cr3`, `JPEG` -> `jpeg`).

---

## 3. Architecture & Module Contracts

The crate follows a **library-first** design: all domain models, filesystem scanning, and culling logic live in `src/lib.rs` and its submodules, decoupled from CLI argument parsing and stdout/stderr presentation in `src/main.rs`.

### 3.1 `model` (`src/model.rs`)

Defines serializable (`serde::Serialize`), pure domain types:

- `DEFAULT_ALLOWED_EXTENSIONS: &[&str]`
  - `["jpg", "jpeg", "png", "cr3", "dng", "tif", "tiff"]`
- `normalize_extension(ext: &str) -> String`
  - Strips any leading `.` and lowercases ASCII characters.
- `PhotoCandidate`
  - `path: PathBuf` — Path to the candidate file.
  - `file_name: String` — UTF-8 file name representation (`to_string_lossy`).
  - `extension: Option<String>` — Lowercase extension without leading dot, if present.
  - `byte_size: u64` — File size in bytes from filesystem metadata.
  - `has_allowed_extension(&self, allowed_extensions: &[String]) -> bool` — Case-insensitive match against normalized allowed extensions.
- `SelectionCriteria`
  - `allowed_extensions: Vec<String>` — Defaults to `DEFAULT_ALLOWED_EXTENSIONS`.
  - `min_bytes: u64` — Minimum inclusive byte size (`0` by default).
  - `max_bytes: Option<u64>` — Optional maximum inclusive byte size (`None` by default).
  - `reject_empty: bool` — Reject zero-byte files (`true` by default).
  - `recursive: bool` — Whether directory scanning recurses into subdirectories (`false` by default).
- `RejectionReason`
  - `UnsupportedExtension` — File has no extension or its extension is not in `allowed_extensions`.
  - `EmptyFile` — `reject_empty` is enabled and `byte_size == 0`.
  - `BelowMinSize` — `byte_size < min_bytes`.
  - `AboveMaxSize` — `max_bytes` is `Some(max)` and `byte_size > max`.
- `SelectionDecision`
  - `Keep` — Candidate satisfies all selection criteria.
  - `Reject(Vec<RejectionReason>)` — Candidate failed one or more criteria, preserving all applicable reasons in deterministic order.
  - `is_keep(&self) -> bool` — Returns `true` for `Keep`.
- `EvaluatedPhoto`
  - `candidate: PhotoCandidate`
  - `decision: SelectionDecision`
- `SelectionReport`
  - `total_scanned: usize`
  - `kept: usize`
  - `rejected: usize`
  - `items: Vec<EvaluatedPhoto>`

### 3.2 `scanner` (`src/scanner.rs`)

Provides safe, deterministic directory scanning via filesystem metadata only:

- `ScanError` (via `thiserror::Error`):
  - `PathNotFound(PathBuf)` — Target path does not exist.
  - `NotADirectory(PathBuf)` — Target path exists but is not a directory.
  - `Io { path: PathBuf, source: std::io::Error }` — Underlying filesystem error annotated with path context.
- `scan_directory(root: &Path, recursive: bool) -> Result<Vec<PhotoCandidate>, ScanError>`:
  - Validates that `root` exists (`PathNotFound` otherwise) and is a directory (`NotADirectory` otherwise).
  - Traverses regular files in `root` (and subdirectories when `recursive` is `true`).
  - Collects `PhotoCandidate` records using filesystem metadata only (`metadata.len()`).
  - Returns an empty `Vec` without error when the directory contains no files.
  - Sorts candidates by `path` ascending so output ordering is deterministic across platforms and filesystems.

### 3.3 `selector` (`src/selector.rs`)

Provides pure, deterministic evaluation functions:

- `evaluate_candidate(candidate: &PhotoCandidate, criteria: &SelectionCriteria) -> EvaluatedPhoto`
  - Evaluates criteria in fixed order:
    1. Extension check -> `RejectionReason::UnsupportedExtension`
    2. Empty file check (`reject_empty && byte_size == 0`) -> `RejectionReason::EmptyFile`
    3. Minimum size check (`byte_size < min_bytes`) -> `RejectionReason::BelowMinSize`
    4. Maximum size check (`max_bytes.is_some_and(|max| byte_size > max)`) -> `RejectionReason::AboveMaxSize`
  - Produces `SelectionDecision::Keep` when no reasons apply, or `SelectionDecision::Reject(reasons)` otherwise.
- `evaluate_candidates(candidates: &[PhotoCandidate], criteria: &SelectionCriteria) -> SelectionReport`
  - Evaluates all candidates in input order.
  - Guarantees the invariant: `total_scanned == kept + rejected` and `total_scanned == items.len()`.

### 3.4 Library Entrypoint (`src/lib.rs`)

- Exposes `model`, `scanner`, `selector` modules and re-exports core types/functions.
- Provides `scan_and_select(root: &Path, criteria: &SelectionCriteria) -> Result<SelectionReport, ScanError>`.

### 3.5 Thin CLI (`src/main.rs`)

- Argument contract using `clap` (derive):
  - `<PATH>` — Required target directory path.
  - `--min-bytes <N>` — Optional minimum byte size (default: `0`).
  - `--max-bytes <N>` — Optional maximum byte size.
  - `-r, --recursive` — Optional recursive directory traversal flag.
  - `--json` — Emit `SelectionReport` formatted as JSON instead of a human-readable summary.
- Exit behavior:
  - Prints structured report or summary to `stdout` and exits `0` on success.
  - Prints diagnostic error to `stderr` and exits with a non-zero status code on invalid arguments or `ScanError`.

---

## 4. Explicit Non-Goals for v0.1

The following capabilities are **out of scope** for v0.1 and must not be introduced yet:
- Graphical user interface (GUI), terminal UI (TUI), or HTTP/web server.
- Heavy RAW or raster image decoding.
- EXIF, XMP, or IPTC metadata parsing.
- Perceptual hashing, duplicate/burst clustering, or ML/AI quality scoring.
- Persistent databases, sidecar file writes, file deletion/moves, or external network requests.
