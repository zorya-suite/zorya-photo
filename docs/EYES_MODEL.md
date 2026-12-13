# Eye & Subject Focus Architecture (`Option B` Evaluation + `Option C` Fallback)

This document records the license validation and architectural boundary for eye/subject focus in `zorya-photo` (`MIT OR Apache-2.0`). **No ML inference or model weights are bundled yet.**

---

## 1. Current State (`Option C` Fallback — Implemented)

- **Metadata source:** `mwg-rs:Regions` (`mwg-rs:Type="Face"`, normalized `stArea:x/y/w/h` in `0.0..=1.0`) parsed read-only from effective XMP (sidecar `<stem>.xmp` takes precedence over embedded XMP).
- **Scoring:** Decoded embedded JPEG preview luma (`zune-jpeg`, `MIT OR Apache-2.0 OR Zlib`) is cropped to each face region and scored via `compute_region_focus_score` (Laplacian variance).
- **Trait boundary:** `src/eyes.rs` defines `EyeState` (`Open`, `Closed`, `Unknown`), `EyeObservation`, `EyeAnalysisReport`, `EyeAnalyzer`, and `validate_eye_state_tag` without any fake detection.

---

## 2. `Option B` Runtime Evaluation (`tract-onnx` vs `ort`)

| Crate | Upstream Source | Verified License | Pinned Version | Native Runtime Burden | Recommendation |
| --- | --- | --- | --- | --- | --- |
| `tract-onnx` | `sonos/tract` (`onnx/Cargo.toml`, tag `v0.23.11`) | **`MIT OR Apache-2.0`** | **`0.23.11`** (`ml-eyes` optional feature) | **None** — pure Rust inference engine; no C/C++ shared library required | **Preferred** for `zorya-photo` (keeps single-binary pure Rust distribution and matches crate license) |
| `ort` | `pykeio/ort` (`Cargo.toml`) | **`MIT OR Apache-2.0`** | — | **High** — binds to C++ ONNX Runtime (`libonnxruntime`), requiring dynamic/static native binaries or build-time downloads | **Defer / optional** only if GPU/EP acceleration is needed later |

---

## 3. Candidate Face & Landmark Model License Audit

| Candidate Model | Upstream Source | Verified License / Status | Notes for Commercial / `MIT OR Apache-2.0` Redistribution |
| --- | --- | --- | --- |
| **YuNet (`face_detection_yunet`)** | `opencv/opencv_zoo` (`models/face_detection_yunet/LICENSE`) | **`MIT`** (Copyright 2020 Shiqi Yu) | Official `.onnx` weights in `opencv_zoo`; permissive MIT license allows commercial use and redistribution with attribution. Outputs face box + 5 keypoints (including left/right eye centers). |
| **MediaPipe BlazeFace / Face Mesh** | `google-ai-edge/mediapipe` (repo license) | **`Apache-2.0`** | Repository code is `Apache-2.0`. Official weights are distributed as `.tflite` rather than `.onnx`; exact model-card redistribution terms and `.onnx` conversion provenance must be pinned before bundling. |
| **InsightFace pretrained models** | `deepinsight/insightface` | **Non-commercial restriction** (not `MIT`/`Apache-2.0` compatible for pretrained weights) | **Rejected** for default bundling in `zorya-photo`. |

---

## 4. `EyeAnalyzer` Trait, EAR Utilities & `ml-eyes` Provider (`src/eyes.rs`)

- **Always-compiled pure utilities (default build, zero `tract` dependency):**
  - `EyeState` (`Open`, `Closed`, `Unknown`) and `EyeState::from_ear(ear, threshold)` (`DEFAULT_EYE_AR_OPEN_THRESHOLD = 0.20`).
  - `EyeLandmarkPoint` and `compute_eye_aspect_ratio(&[EyeLandmarkPoint; 6])` with finite + `[0.0, 1.0]` coordinate validation.
  - `ManualEyeAnnotation` and `analyze_with_fallback(primary, luma, width, height, manual)` falling back to `Option C` manual annotations when ML returns `None` or an empty report.
  - `EyeError` (`ModelNotFound`, `Io`, `ModelLoad`, `UnsupportedModelLayout`).
- **Optional `ml-eyes` Cargo feature (`--features ml-eyes`):**
  - Enables `tract-onnx = "0.23.11"` (`MIT OR Apache-2.0`).
  - Exposes `TractEyeAnalyzer::from_onnx_path(path)` which validates file existence, loads the ONNX graph, and checks 4D NCHW input rank.
  - `TractEyeAnalyzer::analyze_luma_checked` returns `EyeError::UnsupportedModelLayout` (and `EyeAnalyzer::analyze_luma` returns `None`) rather than faking detections.

### Remaining Blocker Before Real ML Eye Detection
1. Supply and pin a specific, license-validated `.onnx` weights artifact (e.g. a pinned `opencv_zoo` `face_detection_yunet` commit + SHA-256, or a pinned Apache-2.0 6-point/mesh eye-landmark ONNX model) along with its exact input preprocessing and output tensor decoding contract.
2. No `.onnx` weights are bundled in the repository or downloaded at runtime/test-time.
