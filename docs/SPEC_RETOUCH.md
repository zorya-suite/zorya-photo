# Zorya Retouch — Increment 1 Specification

**Status:** Active (Increment 1 — per-photo non-destructive bounded editing)  
**Crate:** `zorya-photo`  
**License:** `MIT OR Apache-2.0`

---

## 1. Safety & Scope Invariants

- **Single photo only:** refuses directory/batch inputs (`RetouchError::NotASinglePhotoFile`).
- **Non-destructive:** original files are read-only and verified by SHA-256 before and after every run and undo.
- **No copied presets:** default adjustments are strictly neutral (`0.0`).
- **No generative or biometric edits:** global photometric math only; zero changes to faces, eyes, or hands.
- **Provider-agnostic AI gate:** disabled by default at runtime and behind the disabled-by-default Cargo feature `retouch-ai-suggestions`. Supports loopback local AI endpoints or user-supplied keys via environment variable name or absolute local vault path only (never inline keys in chat or Git). Client photo upload is strictly forbidden.

---

## 2. Bounded Adjustments

| Parameter | Range | Behaviour |
| --- | --- | --- |
| `exposure_ev` | `[-1.0, +1.0]` EV | Linearised sRGB exposure gain |
| `temperature_shift` | `[-1.0, +1.0]` | Gentle R/B balance (`±10%`) |
| `tint_shift` | `[-1.0, +1.0]` | Gentle G balance (`±8%`) |
| `saturation_delta` | `[-0.25, +0.25]` | Rec.709 chroma scaling |
| `sharpen_amount` | `[0.0, 0.50]` | Gentle 3×3 unsharp mask |

Non-finite values (`NaN`, `±inf`) are rejected before processing.

---

## 3. Outputs & Compatibility

- `<stem>.retouch.bmp` — lossless 24-bit BMP copy (written atomically, refuses overwrite).
- `<stem>.retouch.recipe.json` — `zorya.retouch.recipe.v1` with SHA-256 provenance, `undo_stack`, `RetouchSafetyPolicy`, and optional `selection_id` linked to `zorya.selections.v1`.
- Optional report JSON (`zorya.retouch.report.v1`) with `before`, `after`, and `delta` metadata plus secret-free `ai_suggestion_gate` summary.

---

## 4. Thin CLI Contract

| Flag | Default | Description |
| --- | --- | --- |
| `--retouch` | `false` | Run bounded non-destructive retouch on a single photo file (dry-run by default). |
| `--retouch-output-dir <DIR>` | *(none)* | Write `<stem>.retouch.bmp` and `<stem>.retouch.recipe.json` atomically into `<DIR>`. |
| `--retouch-exposure <EV>` | `0.0` | Exposure shift in EV (clamped to `[-1.0, +1.0]`). |
| `--retouch-temperature <SHIFT>` | `0.0` | Temperature shift (clamped to `[-1.0, +1.0]`). |
| `--retouch-tint <SHIFT>` | `0.0` | Tint shift (clamped to `[-1.0, +1.0]`). |
| `--retouch-saturation <DELTA>` | `0.0` | Saturation delta (clamped to `[-0.25, +0.25]`). |
| `--retouch-sharpen <AMOUNT>` | `0.0` | Unsharp mask amount (clamped to `[0.0, 0.50]`). |
| `--retouch-selection-id <ID>` | *(none)* | Optional `selections.json` item id (`zorya.selections.v1`). |
| `--retouch-report-json <FILE>` | *(none)* | Write `RetouchReport` JSON atomically (refuses overwrite). |
| `--retouch-undo <RECIPE_JSON>` | *(none)* | Remove generated copy after verifying original SHA-256 (mutually exclusive with `--retouch`). |
