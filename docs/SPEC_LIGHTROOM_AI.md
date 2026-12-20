# Zorya Lightroom AI — Non-Destructive Develop Proposal Specification

**Status:** Active (Increment 1 — deterministic photometric `crs:*` proposal)  
**Crate:** `zorya-photo`  
**License:** `MIT OR Apache-2.0`

---

## 1. Goal

Provide a deterministic, zero-dependency, non-destructive Lightroom Classic / Adobe Camera Raw (`crs:*`) develop-settings proposal engine operating on decoded RGB JPEG previews (or embedded JPEG previews inside RAW files).

---

## 2. Photometric Rules (`src/lightroom_ai.rs`)

- **Stats (`compute_photometric_stats`):** Rec.709 luminance (`mean_luma`, `median_luma`, `p02_luma`, `p98_luma`), `shadow_clip_ratio` (`<= 5`), `highlight_clip_ratio` (`>= 250`), and RGB channel means.
- **Settings (`propose_develop_settings`):**
  - `Exposure2012`: steers `median_luma` gently toward mid-gray (`118.0`), clamped to `[-1.50, +1.50]` EV in `0.05` EV steps.
  - `Highlights2012`: recovers highlights when clipping `> 2%`, down to `-60`.
  - `Shadows2012`: lifts shadows when clipping `> 5%`, up to `+60`.
  - `Contrast2012`: boosts compact dynamic range (`< 140`) up to `+20`, or softens clipped high-contrast frames (`> 235`) to `-10`.
  - `Whites2012` / `Blacks2012`: bounded headroom nudges (`[-20, +20]`).
  - `temperature_delta` / `tint_delta`: bounded grey-world white-balance deltas (`[-600, +600]` K, `[-25, +25]`).
- Every proposal includes human-readable `rationales`.

---

## 3. Thin CLI Contract

| Flag | Default | Description |
| --- | --- | --- |
| `--lightroom-ai` | `false` | Run deterministic photometric `crs:*` proposals (dry-run by default). |
| `--lightroom-ai-write-xmp-dir <DIR>` | *(none)* | Write `crs:*` XMP sidecars atomically into `<DIR>` without overwriting (requires `--lightroom-ai`). |
| `--lightroom-ai-report-json <FILE>` | *(none)* | Write `LightroomAiReport` JSON atomically without overwriting (requires `--lightroom-ai`). |

Original photo files are always opened read-only and never modified.
