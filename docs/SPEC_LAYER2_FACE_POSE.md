# Layer 2 Face, Eyelid & Pose Analysis (`layer2-ort` Feature Gate)

This document specifies the small, verifiable Layer 2 increment implemented in `src/layer2_face_pose.rs`. It runs behind a disabled-by-default Cargo feature gate (`layer2-ort`) and preserves all settled v0.1, Layer 1 (`src/burst_cull.rs`), and `ml-eyes` (`tract-onnx`) architecture.

**No model weights are bundled in Git, and no weights are downloaded automatically.**

---

## 1. Model & Licence Provenance Policy

| Model | Role | Upstream Source | Licence | ONNX SHA-256 Status | Policy |
| --- | --- | --- | --- | --- | --- |
| **YuNet (`face_detection_yunet_2023mar.onnx`)** | Face detection | `opencv/opencv_zoo` @ `48b10fa505aeb51fbd127fc60a5c660040e823b7` | `MIT` | Pinned (`8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4`, `232589` bytes) | Allowed only when local file SHA-256 matches |
| **MediaPipe Face Mesh (468 points)** | 468-point facial landmarks | `google-ai-edge/mediapipe` | `Apache-2.0` | **Unverified** (upstream ships `.tflite`, no canonical pinned `.onnx` SHA-256) | **Blocked** from download and load (`ModelArtifactStatus::UnverifiedHash`) |
| **InsightFace** | Face detection / landmarks | `deepinsight/insightface` | Non-commercial pretrained weight restrictions | Rejected | **Explicitly rejected** (`REJECTED_MODELS`) |
| **PFLD** | Facial landmarks | Various third-party exports | Unclear / restricted weight licensing | Rejected | **Explicitly rejected** (`REJECTED_MODELS`) |

---

## 2. Feature Gate & Runtime Boundary (`ort`)

- **Cargo feature:** `layer2-ort = ["dep:ort"]` (disabled by default; `default = []`).
- **Crate configuration:** `ort = { version = "2.0.0-rc.15", optional = true, default-features = false, features = ["std", "load-dynamic"] }`.
  - Using `load-dynamic` prevents build-time downloads of C++ `libonnxruntime` binaries, keeping CI and offline builds deterministic.
- **Session guard (`OrtLayer2SessionGuard`):**
  - Verifies licence compatibility and pinned SHA-256 digest before calling `ort::session::Session::builder()`.
  - Returns `Layer2Error::UnverifiedModelHash` for MediaPipe Face Mesh until a canonical Apache-2.0 `.onnx` artifact and SHA-256 digest are pinned.
  - Maps missing `libonnxruntime` dynamic library errors to `Layer2Error::OrtRuntimeUnavailable`.
  - Never fabricates or fakes inference outputs.

---

## 3. Core Math & Burst Logic

- **Eyelid openness (relative intra-burst median):**
  - Extracts 6-point left eye (`[33, 160, 158, 133, 153, 144]`) and right eye (`[362, 385, 387, 263, 373, 380]`) coordinates from `FaceMesh468` and reuses `compute_eye_aspect_ratio`.
  - Computes `burst_median_ear` across all valid frames in the burst (requires at least 2 valid frames).
  - Computes `relative_ear_deviation = (mean_ear - burst_median_ear) / burst_median_ear`.
  - Rejects with `Layer2RejectionReason::RelativeEyelidClosure` **only** when `relative_ear_deviation < -max_relative_ear_drop` (default `0.35`).
  - **No fixed EAR threshold is used**, so naturally narrow eyes and squinted smiles are not penalised.
- **Pose shift (neighbouring-frame landmark delta):**
  - Uses 6 pose anchors (`[1, 152, 33, 263, 61, 291]`: nose tip, chin, outer eye corners, mouth corners).
  - Centres each frame's anchors around their 3D centroid and divides by inter-ocular distance (`|lm[33] - lm[263]|`).
  - Computes RMS 3D Euclidean delta between neighbouring frames (`prev`/`curr` and `curr`/`next`).
  - Rejects with `Layer2RejectionReason::ExcessivePoseShift` when `min_neighbor_pose_shift > max_neighbor_pose_shift` (default `0.25`).

---

## 4. Dry-Run Explainable Reporting

- `Layer2AnalysisConfig::default()` has `enabled = false` and `dry_run = true`.
- `evaluate_layer2_burst_landmarks` records:
  - `original_files_untouched = true` (never reads or modifies source photos)
  - `ort_feature_compiled` and `runtime_status`
  - `models` (per-model licence and SHA-256 verification status) and `rejected_models`
  - `kept_count`, `rejected_count`, `burst_median_ear`
  - Per-frame `decision`, `rejection_reasons`, EAR/pose metrics, and human-readable `rationales`.
- `render_layer2_report_text` renders the same report deterministically as plain text.

---

## 5. Remaining Blockers Before Live ONNX Inference

1. **Canonical MediaPipe 468-point Face Mesh `.onnx` hash:** Official `google-ai-edge/mediapipe` releases distribute `.tflite` weights; a verified, reproducible Apache-2.0 `.onnx` conversion and SHA-256 digest must be pinned before enabling downloads or loading.
2. **Dynamic `libonnxruntime` runtime:** Because `ort` uses `load-dynamic` to avoid build-time downloads, live inference requires a local `libonnxruntime` shared library matching the host platform.
3. **Test fixtures:** All tests in this increment use synthetic `FaceMesh468` landmarks only (no personal, client, or work photos).
