# zorya-photo

Minimal, deterministic Rust photo selection and culling library and CLI (`v0.1.0`).

`zorya-photo` scans a photo directory read-only, extracts embedded JPEG previews, EXIF `DateTimeOriginal` capture timestamps, and embedded/sidecar XMP metadata without decoding RAW sensor data, scores preview/face focus, groups exact duplicates and bursts (report-only), evaluates deterministic `Keep`/`Reject` rules, supports favorite overrides and report sorting, and exports JSON, RFC 4180 CSV, plain-text picks lists, static HTML contact sheets, and opt-in XMP sidecars.

See [`docs/SPEC_v0.1.md`](docs/SPEC_v0.1.md) for the v0.1 foundation specification and [`docs/EYES_MODEL.md`](docs/EYES_MODEL.md) for the eye-analysis / ML provider design.

## Capabilities

- **Read-only RAW metadata extraction** (`src/raw_meta.rs`): Extracts the largest valid embedded JPEG preview, EXIF `DateTimeOriginal` (falling back to `DateTime`) from the preview's APP1 segment, embedded XMP packets, and matching `<stem>.xmp` sidecars (case-insensitive; sidecar summary takes precedence over embedded XMP). No RAW sensor/Bayer decoding is performed.
- **Deterministic selection** (`src/selector.rs`): Evaluates allowed extensions (`jpg`, `jpeg`, `png`, `cr3`, `dng`, `tif`, `tiff` by default), byte size bounds, unreadable files, optional XMP filters (`--min-rating`, `--require-label`, `--require-subject`), and optional focus score threshold (`--min-focus-score`).
- **Focus & face-region scoring** (`src/focus.rs`): Decodes embedded JPEG previews to grayscale luma (`zune-jpeg`) to compute a Laplacian-variance `focus_score` and per-face `face_focus_scores` when `mwg-rs:Regions` face rectangles are present in XMP.
- **Report-only grouping** (`src/selector.rs`):
  - **Duplicate groups**: Groups `>= 2` candidates sharing the same embedded preview FNV-1a 64-bit hash and byte length.
  - **Burst groups**: Groups `>= 2` candidates in the same directory by EXIF capture timestamp proximity (`<= 2s` chain gap), falling back to shared filename prefix + trailing numeric sequence when timestamps are absent. Grouping never alters `Keep`/`Reject` decisions.
- **Eye analysis & optional ML provider** (`src/eyes.rs`): Defines `EyeAnalyzer`, EAR (Eye Aspect Ratio) math, manual `ManualEyeAnnotation` fallback, YuNet SHA-256 verification helpers, and an optional `ml-eyes` Cargo feature (`tract-onnx`). Model weights are **not** bundled in the repository and must be supplied by the caller.
- **Favorites import & report sorting** (`src/selector.rs`): Imports a favorites list to force `Keep` on selection-rule rejects while preserving original rejection reasons, and sorts final report items deterministically.

## Build & Run

```bash
# Format check, lint, and run tests
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test

# Run the CLI against a directory
cargo run -- <DIR> [options]

# Display all CLI options
cargo run -- --help
```

### Quick Start (v0.1 Quality-Based Folder Selection)

```bash
cargo run -- /path/to/photos \
  --min-focus-score 10 \
  --sort focus \
  --selection-csv /path/to/out/selection.csv \
  --picks-list /path/to/out/picks.txt \
  --json > /path/to/out/report.json
```

`/path/to/out` must already exist. All outputs are non-destructive: source photos are opened read-only and existing CSV/picks files are never overwritten.

### Optional `ml-eyes` Feature

```bash
cargo build --features ml-eyes
```

Enables `TractEyeAnalyzer` via `tract-onnx` (default builds have zero ML dependencies). No `.onnx` weights are bundled or downloaded automatically; callers supply their own model file path.

## CLI Options

| Option | Default | Effect |
| --- | --- | --- |
| `<PATH>` | *(required)* | Target directory containing photo files to scan and evaluate. |
| `--min-bytes <N>` | `0` | Minimum file size in bytes required to keep a candidate. |
| `--max-bytes <N>` | *(none)* | Optional maximum file size in bytes allowed to keep a candidate. |
| `-r`, `--recursive` | `false` | Traverse subdirectories recursively. |
| `--json` | `false` | Print the `SelectionReport` as pretty-printed JSON instead of human text. |
| `--min-rating <N>` | *(none)* | Minimum inclusive effective XMP rating required to keep (accepts negative numbers). |
| `--require-label <LABEL>` | *(none)* | Required effective XMP label (trimmed, ASCII case-insensitive). |
| `--require-subject <SUBJECT>` | *(none)* | Required effective XMP subject/keyword (trimmed, ASCII case-insensitive). |
| `--min-focus-score <SCORE>` | *(none)* | Minimum inclusive Laplacian-variance focus score required to keep (finite number `>= 0.0`); candidates below threshold or lacking a computed `focus_score` fail with `BelowMinFocusScore`. |
| `--export-previews <DIR>` | *(none)* | Write extracted embedded JPEG previews to `<DIR>/<stem>_preview.jpg` (creates `<DIR>` if missing; never overwrites existing files). |
| `--viewer-html <FILE>` | *(none)* | Write a self-contained static HTML contact sheet to `<FILE>`. |
| `--write-selection-xmp` | `false` | Opt-in: atomically write `<stem>.xmp` sidecars next to candidates with selection decision and reasons. |
| `--overwrite-selection-xmp` | `false` | Opt-in (requires `--write-selection-xmp`): back up existing `<stem>.xmp` to `<stem>.xmp.bak` before overwriting. Fails with non-zero exit if passed without `--write-selection-xmp`. |
| `--selection-csv <FILE>` | *(none)* | Write the selection report as RFC 4180 CSV to `<FILE>` (refuses to overwrite existing files; parent directory must exist). |
| `--picks-list <FILE>` | *(none)* | Write kept (`Keep`) photo paths to `<FILE>`, one per line (LF, refuses to overwrite existing files; parent directory must exist). |
| `--favorites <FILE>` | *(none)* | Import a UTF-8 favorites list forcing matched selection-rule rejects to `Keep`. |
| `--sort <MODE>` | `none` | Sort final report candidates (`none`, `name`, `focus`, `rating`, `datetime`, `favorites-first`) with ascending `path` tie-break. |

### Sort Modes (`--sort <MODE>`)

- `none` *(default)*: Preserves the evaluated report order.
- `name`: `file_name` ascending.
- `focus`: `focus_score` descending (`None` last).
- `rating`: Effective XMP `rating` descending (`None` last).
- `datetime`: `exif_datetime_original` ascending (`None` last).
- `favorites-first`: Favorite candidates first, then `file_name` ascending.

Sorting runs **after** favorites import and duplicate/burst grouping, so CLI human output, `--json`, `--selection-csv`, and `--viewer-html` share the same candidate order while `DuplicateGroup` and `BurstGroup` contents remain as computed.

## Outputs

- **Human summary** *(default)*: Prints `Scanned | Kept | Rejected | Duplicate groups | Burst groups`, a `Rejection reasons: ...` breakdown line when any candidate is rejected, one line per candidate with `[KEEP]`/`[REJECT]` and metadata tags (`favorite` / `favorite override`, preview size, focus, `exif_dt`, faces, XMP summary), plus summary lines for `--favorites`, `--write-selection-xmp`, `--export-previews`, `--viewer-html`, and `--selection-csv` when enabled.
- **JSON report (`--json`)**: Pretty-prints `SelectionReport` containing `total_scanned`, `kept`, `rejected`, optional `rejection_reason_counts` (omitted when empty), `duplicate_group_count`, `duplicate_groups`, `burst_group_count`, `burst_groups`, optional `favorites` (`favorites_entries`, `favorites_matched`, `favorites_unmatched`), optional `selection_xmp_write` (`written`, `overwritten`, `skipped_existing`, `skipped_backup_exists`, `errors`, `error_details`), and `items` (`candidate`, `decision`, optional `overridden_rejection_reasons`).
- **CSV export (`--selection-csv <FILE>`)**: RFC 4180 minimal quoting with LF line endings and exact header:
  ```text
  file_name,path,decision,rejection_reasons,rating,label,focus_score,exif_datetime_original,favorite
  ```
  `rejection_reasons` joins reason codes with `;` (empty for `Keep`); `favorite` is `true` or `false`; optional fields are empty when absent.
- **Picks list (`--picks-list <FILE>`)**: UTF-8 plain-text file with LF line endings containing one kept (`Keep`) photo path per line in final report order (directly reusable as `--favorites` input). Refuses to overwrite existing files; parent directory must exist.
- **HTML viewer (`--viewer-html <FILE>`)**: Self-contained HTML/CSS/vanilla-JS contact sheet with zero external assets, summary counts (including `Favorites` when `> 0`), `Keep`/`Reject` sections, `★ Favorito` badges, overridden rejection reasons, filename search, decision filter, `Favorites only` checkbox, print CSS, and relative `<stem>_preview.jpg` thumbnails when `--export-previews` is also passed.
- **XMP sidecars (`--write-selection-xmp`)**: Writes well-formed XMP packets next to each candidate (`<stem>.xmp`) using the `zorya:` namespace (`xmlns:zorya="http://ns.zorya-suite.org/photo/1.0/"`) with `zorya:decision="Keep"|"Reject"` and, for rejects, `<zorya:rejectionReasons><rdf:Seq><rdf:li>...</rdf:li></rdf:Seq></zorya:rejectionReasons>`. Also writes standard `xmp:Rating` and `xmp:Label` (`xmlns:xmp="http://ns.adobe.com/xap/1.0/"`) when present on the candidate's effective XMP summary.
- **Preview export (`--export-previews <DIR>`)**: Writes extracted JPEG previews using deterministic `<stem>_preview.jpg` filenames in `<DIR>`.

## Safety Rules

- **RAW files are never modified:** All RAW/image files are opened read-only (`File::open`) and never rewritten or touched.
- **Sidecars are read-only by default:** No sidecar files are written unless `--write-selection-xmp` is explicitly passed.
- **No silent overwrites on XMP sidecars:** Existing `<stem>.xmp` files (matched case-insensitively) are skipped unless `--overwrite-selection-xmp` is also passed. With `--overwrite-selection-xmp`, the existing sidecar is first copied to `<stem>.xmp.bak`; if `<stem>.xmp.bak` already exists, the file is skipped without clobbering the backup, and if backup creation fails, overwriting is aborted for that file.
- **Atomic writes & no-overwrite CSV/picks:** Selection XMP sidecars, `--selection-csv`, and `--picks-list` files are written to a unique temporary file in the target directory, flushed, `sync_all()`ed, and renamed atomically. `--selection-csv` and `--picks-list` refuse to overwrite an existing file and require an existing parent directory.
- **Preview export safety:** `--export-previews` writes only into `<DIR>` using `create_new(true)` and skips files that already exist.

## Favorites File Format (`--favorites <FILE>`)

- UTF-8 text file, one entry per line (either a `file_name` like `IMG_0001.CR3` or a full `path`).
- Blank lines and `#` comment lines are ignored.
- Lines containing a comma use only the first CSV field (RFC 4180 quoted first fields supported), so `--selection-csv` output can be reused directly as `--favorites` input.
- Surrounding whitespace and surrounding `"` quotes are trimmed, and duplicate entries are deduplicated.
- **Override semantics:** Favorites apply after normal evaluation. Matched candidates receive `favorite: true`, and selection-rule rejects (`UnsupportedExtension`, `EmptyFile`, `BelowMinSize`, `AboveMaxSize`, `XmpFilterMismatch`, `BelowMinFocusScore`) are forced to `Keep` while preserving their original reasons in `overridden_rejection_reasons`. Candidates that could not be read (`UnreadableFile`) remain `Reject`. A missing or unreadable `--favorites` file fails immediately with a non-zero exit before any writes occur.

## v0.2 Lab Batch Export (Increment 1)

Opt-in, non-destructive batch export for `Keep` candidates in final sorted report order. See [`docs/SPEC_v0.2_LAB.md`](docs/SPEC_v0.2_LAB.md) for full specification and Reversa status.

| Flag | Default | Description |
| --- | --- | --- |
| `--lab-export-dir <DIR>` | *(none)* | Export kept photos into `<DIR>` atomically without overwriting existing files. |
| `--lab-export-mode <MODE>` | `copy` | `copy` (byte-exact copy) or `preview-jpeg` (RAW embedded JPEG preview or `.jpg` copy). |
| `--lab-prefix <PREFIX>` | *(none)* | Optional filename prefix (rejects `/`, `\`, `..`, `\0`; requires `--lab-export-dir`). |
| `--lab-dry-run` | `false` | Plan destinations and counts without creating `<DIR>` or writing files. |
| `--lab-manifest <FILE>` | *(none)* | Atomically write `LabBatchReport` JSON manifest with FNV-1a checksums (never overwrites). |

## v0.2 Delivery & Client-Selection Gallery Bridge (Increment 1)

Opt-in, local-only bridge exporting EXIF/GPS-stripped JPEG copies, a deterministic `selections.json` (`zorya.selections.v1`), and a self-contained static `index.html` client-selection gallery without any deployment. See [`docs/SPEC_v0.2_DELIVERY.md`](docs/SPEC_v0.2_DELIVERY.md).

| Flag | Default | Description |
| --- | --- | --- |
| `--delivery-dir <DIR>` | *(none)* | Export stripped `photos/*.jpg`, `selections.json`, and local static `index.html` into `<DIR>` (never overwrites). |
| `--delivery-title <TITLE>` | `Client Selection Gallery` | Title shown in the generated static gallery (requires `--delivery-dir`). |
| `--delivery-dry-run` | `false` | Plan destinations and counts without creating `<DIR>` or writing files (requires `--delivery-dir`). |

## Zorya Lightroom AI (Non-Destructive `crs:*` Proposals)

Opt-in, deterministic photometric develop-settings proposal engine (`src/lightroom_ai.rs`). See [`docs/SPEC_LIGHTROOM_AI.md`](docs/SPEC_LIGHTROOM_AI.md).

| Flag | Default | Description |
| --- | --- | --- |
| `--lightroom-ai` | `false` | Propose conservative `crs:*` develop settings from RGB previews (dry-run by default). |
| `--lightroom-ai-write-xmp-dir <DIR>` | *(none)* | Write `crs:*` XMP sidecars atomically into `<DIR>` without overwriting existing files. |
| `--lightroom-ai-report-json <FILE>` | *(none)* | Write `LightroomAiReport` JSON atomically without overwriting existing files. |

## Layer 2 (`layer2-ort` Feature Gate, Disabled by Default)

Build with `--features layer2-ort` to expose the gated dry-run simulation flags (`--layer2-simulate`, `--layer2-synthetic-calibration`, `--layer2-calibration-fixture <FILE>`, `--layer2-ort-dylib <PATH>`, `--layer2-yunet-model <PATH>`, `--layer2-face-mesh-model <PATH>`, `--layer2-face-mesh-sha256 <HEX>`, `--layer2-report-json <FILE>`). See [`docs/SPEC_LAYER2_FACE_POSE.md`](docs/SPEC_LAYER2_FACE_POSE.md) for Face Mesh 468 `.tflite` provenance, local `libonnxruntime` discovery, and live-inference blockers.

## License

Dual-licensed under `MIT OR Apache-2.0`. See [`LICENSE-MIT`](LICENSE-MIT) and [`LICENSE-APACHE`](LICENSE-APACHE).
