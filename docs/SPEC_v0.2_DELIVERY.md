# Zorya Photo — v0.2 Delivery & Client-Selection Gallery Bridge Specification

**Status:** Active for v0.2 Delivery Bridge Increment 1  
**Crate:** `zorya-photo` (`0.1.0` baseline @ `1645b85`)  
**License:** `MIT OR Apache-2.0`

---

## 1. Goal

Provide a small, opt-in, non-destructive bridge from `SelectionReport` `Keep` candidates to a local static client-selection gallery bundle:

- `photos/<name>.jpg` — lossless EXIF/GPS/XMP/IPTC/COM-stripped JPEG copies (originals remain untouched).
- `selections.json` — deterministic JSON manifest (`schema_version: "zorya.selections.v1"`) with no host absolute paths, timestamps, or random IDs.
- `index.html` — self-contained local static HTML/CSS/vanilla-JS gallery (works via `file://` with zero external URLs, zero server, zero deployment).

---

## 2. Metadata Stripping Scope (`strip_jpeg_metadata`)

Pure byte-level JPEG segment filter with zero re-encoding:

- **Stripped:** `APP1` (`0xE1`: EXIF, GPS IFD, MakerNotes, XMP), `APP13` (`0xED`: IPTC/Photoshop), `COM` (`0xFE`: comments).
- **Preserved:** `APP0` (`0xE0`: JFIF), `APP2` (`0xE2`: ICC_PROFILE), `SOF*`, `DHT`, `DQT`, `DRI`, `SOS` entropy-coded scan data, and `EOI`.

---

## 3. Thin CLI Contract

| Flag | Default | Description |
| --- | --- | --- |
| `--delivery-dir <DIR>` | *(none)* | Export local static client-selection gallery, `selections.json`, and EXIF/GPS-stripped copies into `<DIR>`. |
| `--delivery-title <TITLE>` | `Client Selection Gallery` | Title rendered in the generated `index.html` (requires `--delivery-dir`). |
| `--delivery-dry-run` | `false` | Plan destinations and counts without creating `<DIR>` or writing files (requires `--delivery-dir`). |

---

## 4. Explicit Non-Goals

- No deployment, DNS/domain configuration, HTTP server, or cloud/network sync.
- No destructive edits, moves, or deletions of original source files.
- No new Cargo dependencies or third-party hooks/plugins.
- No breaking changes to v0.1 `SelectionReport` JSON schema or v0.2 Lab batch export flags.

---

## 5. Verification Matrix

- **Unit tests (`src/delivery.rs`):**
  - `strip_jpeg_metadata_removes_exif_gps_xmp_iptc_com_and_preserves_pixels_and_icc`
  - `strip_jpeg_metadata_rejects_invalid_and_truncated_inputs`
  - `delivery_export_is_deterministic_strips_exif_and_keeps_originals_untouched`
  - `delivery_export_dry_run_does_not_create_directory`
  - `delivery_export_refuses_overwrite_of_existing_bundle_files`
- **CLI acceptance tests (`tests/cli.rs`):**
  - `cli_delivery_gallery_bridge_end_to_end_deterministic_and_exif_stripped`
  - `cli_delivery_gallery_safety_guards`
- **Quality gates:**
  - `cargo fmt --check`
  - `cargo clippy --workspace --all-targets -- -D warnings`
  - `cargo test --workspace`
