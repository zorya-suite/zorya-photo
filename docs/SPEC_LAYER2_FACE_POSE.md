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

## 5. Face Mesh 468 Provenance & Reproducible Conversion

Official `google-ai-edge/mediapipe` releases distribute `.tflite` weights rather than `.onnx`:

- **Source URL:** `https://storage.googleapis.com/mediapipe-assets/models/face_landmark.tflite`
- **Model card:** `https://storage.googleapis.com/mediapipe-assets/Model%20Card%20MediaPipe%20Face%20Mesh%20V2.pdf`
- **Licence:** `Apache-2.0`
- **Verified size:** `2439440` bytes
- **Verified SHA-256:** `2efcb4f4de43c7614b80a3cc3e8a37354b3b3b40f75cce20f6f38f0f25d65493`
- **Reproducible local conversion:**
  ```text
  python3 -m tf2onnx.convert --tflite face_landmark.tflite --output face_mesh_468.onnx --opset 13
  ```

`MEDIAPIPE_FACE_MESH_468_PROVENANCE.expected_sha256` remains intentionally `None` in source control so unverified/unpinned `.onnx` files are always refused as `UnverifiedHash`. Operators who convert the verified `.tflite` locally may pass `--layer2-face-mesh-sha256 <64-hex>` alongside `--layer2-face-mesh-model <PATH>`.

---

## 6. Safe Local `libonnxruntime` Discovery & Gated Simulation CLI

`discover_local_ort_library` checks strictly read-only, offline paths in precedence order:
1. Explicit config (`--layer2-ort-dylib <PATH>`) — fails closed if missing/empty.
2. `ORT_DYLIB_PATH` environment variable — fails closed if missing/empty.
3. Standard OS library directories (`/usr/local/lib`, `/usr/lib`, `/usr/lib/x86_64-linux-gnu`, `/usr/lib/aarch64-linux-gnu` on Linux; `/opt/homebrew/lib`, `/usr/local/lib` on macOS).

When compiled with `--features layer2-ort`, the CLI exposes disabled-by-default flags:
- `--layer2-simulate` (required parent flag, always `dry_run = true`, originals untouched)
- `--layer2-synthetic-calibration` (built-in 5-frame synthetic calibration burst)
- `--layer2-calibration-fixture <FILE>` (JSON synthetic/self-owned calibration fixture)
- `--layer2-ort-dylib <PATH>`, `--layer2-yunet-model <PATH>`, `--layer2-face-mesh-model <PATH>`, `--layer2-face-mesh-sha256 <HEX>`
- `--layer2-max-ear-drop <VAL>`, `--layer2-max-pose-shift <VAL>`, `--layer2-report-json <FILE>`

---

## 7. Remaining Blockers Before Live ONNX Inference

1. **Canonical MediaPipe 468-point Face Mesh `.onnx` hash:** No official upstream `.onnx` release exists; local conversion via `tf2onnx` is documented above, and unpinned `.onnx` loading remains refused by default.
2. **Dynamic `libonnxruntime` runtime:** Because `ort` uses `load-dynamic` to avoid build-time downloads, live inference requires a local `libonnxruntime` shared library matching the host platform.
3. **Test fixtures:** All tests in this increment use synthetic `FaceMesh468` landmarks only (no personal, client, or work photos).
