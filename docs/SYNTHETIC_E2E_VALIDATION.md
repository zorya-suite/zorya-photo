# Synthetic End-to-End Validation Report (`zorya-photo`)

- **Scope**: 100% synthetic, deterministic, offline end-to-end validation of `zorya-photo` (`tests/synthetic_e2e_validation.rs`).
- **Safety Guarantees**:
  - **Zero real photos**: All JPEG, RAW (`.cr3`/`.dng`), BMP, and 32x32 luma buffers are generated in memory in temporary directories cleaned up on `Drop`.
  - **Zero external calls**: No AI API calls, no network egress, no cloud uploads, no Lightroom Classic or Notion access.
  - **AI gates OFF by default**: Both `retouch-ai-suggestions` / `AiSuggestionGateConfig`, `layer2-ort` / `Layer2AnalysisConfig`, and `ai-provider` / `AiProviderConfig` remain disabled by default and fail closed.
  - **Aftershoot untouched**: Aftershoot was **not** deleted, modified, or claimed replaced. Real-folder validation with Pedro remains pending.

## Verified Coverage Matrix

| Stage | Module(s) | Synthetic Validation |
| --- | --- | --- |
| Selection | `scanner.rs`, `selector.rs`, `focus.rs`, `csv_export.rs`, `picks_export.rs`, `viewer.rs` | Sharp vs. blurry embedded preview focus thresholds, `.txt` rejection, deterministic JSON/CSV/picks/HTML outputs, dark/mid/bright exposure photometric checks, untouched source SHA-256. |
| Burst grouping (rajada) | `selector.rs` (`detect_burst_groups`), `burst_cull.rs` (`--layer1-burst-cull`) | Millisecond EXIF `DateTimeOriginal` + `SubSecTimeOriginal` clustering, similarity/best-pick selection, dry-run default (`--layer1-execute-copy` opt-in), `ml_gate.enabled == false`. |
| Gallery / Delivery bridge | `delivery.rs` (`--delivery-dir`, `--delivery-dry-run`) | Dry-run safety, deterministic `selections.json` (`zorya.selections.v1`), EXIF/GPS/XMP/COM stripping on exported `photos/*.jpg`, self-contained `index.html`. |
| Retouch | `retouch.rs` (`--retouch`, `--retouch-undo`) | Non-destructive BMP copy + undoable recipe JSON linked to `selection_id` / `zorya.selections.v1`, extreme-slider clamping, SHA-256 verified undo, AI suggestion gate OFF by default. |
| Layer 2 & Pluggable AI | `layer2_face_pose.rs`, `ai_provider.rs` | `Layer2AnalysisConfig::default().enabled == false`, `AiProviderConfig::default().enabled == false`, fail-closed auth/feature gates, zero canary secret leakage. |
| Lightroom AI | `lightroom_ai.rs` (`--lightroom-ai`) | Dry-run photometric proposals across chained shoot directory; fixed `focus::decode_jpeg_to_rgb` to expand 1-channel grayscale JPEGs to 3-channel RGB. |

## Bug Uncovered & Fixed

- **`src/focus.rs` (`decode_jpeg_to_rgb`)**: 1-channel grayscale JPEGs decoded by `zune-jpeg` return `width * height` bytes even when `ColorSpace::RGB` is requested, causing `decode_jpeg_to_rgb` (used by `src/lightroom_ai.rs`) to return `None`. Updated `decode_jpeg_to_rgb` to expand 1-channel luma to 3-channel RGB (matching `src/retouch.rs::decode_jpeg_to_rgb`) with regression test `focus::tests::decodes_grayscale_jpeg_to_rgb_by_expanding_luma`.
