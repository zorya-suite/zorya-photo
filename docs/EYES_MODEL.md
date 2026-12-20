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

### Pinned `Option B` Candidate Weights (Not Bundled in Git)

Verified directly from `opencv/opencv_zoo` at commit `48b10fa505aeb51fbd127fc60a5c660040e823b7`:

- **Filename:** `face_detection_yunet_2023mar.onnx`
- **Source URL:** `https://github.com/opencv/opencv_zoo/raw/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/face_detection_yunet/face_detection_yunet_2023mar.onnx`
- **License:** `MIT` (Copyright (c) 2020 Shiqi Yu, verified in `models/face_detection_yunet/LICENSE`)
- **Byte size:** `232589` bytes (from GitHub LFS pointer)
- **SHA-256:** `8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4`
- **Input contract:** `[1, 3, H, W]` NCHW `f32` in `[0.0, 255.0]` (`H=W=320` default per `yunet.py`, or `640`)
- **Expected output layout (12 tensors across strides 8, 16, 32):** `cls_{8,16,32}` `[1, N_s, 1]`, `obj_{8,16,32}` `[1, N_s, 1]`, `bbox_{8,16,32}` `[1, N_s, 4]`, `kps_{8,16,32}` `[1, N_s, 10]`

### Remaining Blocker Before Real ML Eye Detection
1. Live `tract` execution against `face_detection_yunet_2023mar.onnx` (and secondary 6-point eye-landmark / EAR inference on the detected eye crops) requires a network environment where `tract-onnx` and the LFS `.onnx` binary can be fetched and tested.
2. No `.onnx` weights are committed in the repository or downloaded at runtime/test-time.

---

## 5. Layer 2 (`layer2-ort`) Cross-Reference

For the disabled-by-default Layer 2 face/eyelid/pose increment (using `ort` with `load-dynamic`, intra-burst median relative EAR deviation, IOD-normalised pose shift, and model hash provenance enforcement), see [`docs/SPEC_LAYER2_FACE_POSE.md`](SPEC_LAYER2_FACE_POSE.md).
