# Eye & Subject Focus Architecture (`Option B` Evaluation + `Option C` Fallback)

This document records the license validation and architectural boundary for eye/subject focus in `zorya-photo` (`MIT OR Apache-2.0`). **No ML inference or model weights are bundled yet.**

---

## 1. Current State (`Option C` Fallback — Implemented)

- **Metadata source:** `mwg-rs:Regions` (`mwg-rs:Type="Face"`, normalized `stArea:x/y/w/h` in `0.0..=1.0`) parsed read-only from effective XMP (sidecar `<stem>.xmp` takes precedence over embedded XMP).
- **Scoring:** Decoded embedded JPEG preview luma (`zune-jpeg`, `MIT OR Apache-2.0 OR Zlib`) is cropped to each face region and scored via `compute_region_focus_score` (Laplacian variance).
- **Trait boundary:** `src/eyes.rs` defines `EyeState` (`Open`, `Closed`, `Unknown`), `EyeObservation`, `EyeAnalysisReport`, `EyeAnalyzer`, and `validate_eye_state_tag` without any fake detection.

---

## 2. `Option B` Runtime Evaluation (`tract-onnx` vs `ort`)

| Crate | Upstream Source | Verified License | Native Runtime Burden | Recommendation |
| --- | --- | --- | --- | --- |
| `tract-onnx` | `sonos/tract` (`onnx/Cargo.toml`) | **`MIT OR Apache-2.0`** | **None** — pure Rust inference engine; no C/C++ shared library required | **Preferred** for `zorya-photo` (keeps single-binary pure Rust distribution and matches crate license) |
| `ort` | `pykeio/ort` (`Cargo.toml`) | **`MIT OR Apache-2.0`** | **High** — binds to C++ ONNX Runtime (`libonnxruntime`), requiring dynamic/static native binaries or build-time downloads | **Defer / optional** only if GPU/EP acceleration is needed later |

---

## 3. Candidate Face & Landmark Model License Audit

| Candidate Model | Upstream Source | Verified License / Status | Notes for Commercial / `MIT OR Apache-2.0` Redistribution |
| --- | --- | --- | --- |
| **YuNet (`face_detection_yunet`)** | `opencv/opencv_zoo` (`models/face_detection_yunet/LICENSE`) | **`MIT`** (Copyright 2020 Shiqi Yu) | Official `.onnx` weights in `opencv_zoo`; permissive MIT license allows commercial use and redistribution with attribution. Outputs face box + 5 keypoints (including left/right eye centers). |
| **MediaPipe BlazeFace / Face Mesh** | `google-ai-edge/mediapipe` (repo license) | **`Apache-2.0`** | Repository code is `Apache-2.0`. Official weights are distributed as `.tflite` rather than `.onnx`; exact model-card redistribution terms and `.onnx` conversion provenance must be pinned before bundling. |
| **InsightFace pretrained models** | `deepinsight/insightface` | **Non-commercial restriction** (not `MIT`/`Apache-2.0` compatible for pretrained weights) | **Rejected** for default bundling in `zorya-photo`. |

---

## 4. `EyeAnalyzer` Trait Shape (`src/eyes.rs`)

```rust
pub enum EyeState {
    Open,
    Closed,
    Unknown,
}

pub struct EyeObservation {
    pub side: Option<String>,
    pub state: EyeState,
    pub focus_score: Option<FocusScore>,
}

pub struct EyeAnalysisReport {
    pub eyes: Vec<EyeObservation>,
}

pub trait EyeAnalyzer {
    fn analyze_luma(&self, luma: &[u8], width: usize, height: usize) -> Option<EyeAnalysisReport>;
}
```

### Next Step Design (Not Implemented Here)
1. Keep ML behind an optional Cargo feature (e.g. `eyes-ml`) using `tract-onnx` (`MIT OR Apache-2.0`) and an explicit model-path/download or MIT-licensed YuNet `.onnx` artifact.
2. When ML is disabled or unavailable, fall back to `Option C` (`mwg-rs:Regions` face crop focus) and `validate_eye_state_tag` manual XMP annotations.
