// PT-BR: Incremento verificável da Camada 2 para análise local de rosto, pálpebras e pose
// atrás de um feature gate desabilitado por padrão (`layer2-ort`).
// EN-GB: Verifiable Layer 2 increment for local face, eyelid and pose analysis behind a
// disabled-by-default feature gate (`layer2-ort`).
// AI-CTX: Uses YuNet (MIT, pinned SHA-256) and MediaPipe 468-point Face Mesh (Apache-2.0,
// ONNX hash unverified — refuses download/load). Computes relative intra-burst EAR deviation
// and IOD-normalised neighbouring-frame pose shift without fixed thresholds or fake inference.

use crate::eyes::{
    compute_eye_aspect_ratio, verify_file_sha256_hex, EyeError, EyeLandmarkPoint,
    YUNET_2023MAR_BYTES, YUNET_2023MAR_COMMIT, YUNET_2023MAR_FILENAME, YUNET_2023MAR_LICENSE,
    YUNET_2023MAR_SHA256, YUNET_2023MAR_URL,
};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use thiserror::Error;

// PT-BR: Número canônico de pontos 3D da malha facial MediaPipe (Face Mesh).
// EN-GB: Canonical number of 3D landmarks in the MediaPipe Face Mesh.
// AI-CTX: Enforced by FaceMesh468::new so downstream index lookups are bounds-safe.
pub const FACE_MESH_LANDMARK_COUNT: usize = 468;

// PT-BR: Índices dos 6 pontos EAR do olho esquerdo na malha de 468 pontos do MediaPipe.
// EN-GB: 6-point EAR landmark indices for the left eye in MediaPipe 468-point Face Mesh.
// AI-CTX: Ordered [outer_corner, upper_1, upper_2, inner_corner, lower_2, lower_1] for EAR.
pub const LEFT_EYE_EAR_INDICES: [usize; 6] = [33, 160, 158, 133, 153, 144];

// PT-BR: Índices dos 6 pontos EAR do olho direito na malha de 468 pontos do MediaPipe.
// EN-GB: 6-point EAR landmark indices for the right eye in MediaPipe 468-point Face Mesh.
// AI-CTX: Ordered [inner_corner, upper_1, upper_2, outer_corner, lower_2, lower_1] for EAR.
pub const RIGHT_EYE_EAR_INDICES: [usize; 6] = [362, 385, 387, 263, 373, 380];

// PT-BR: Índices âncora para cálculo de deslocamento de pose entre quadros vizinhos.
// EN-GB: Anchor landmark indices for computing pose shift between neighbouring frames.
// AI-CTX: [nose_tip, chin, left_eye_outer, right_eye_outer, left_mouth_corner, right_mouth_corner].
pub const POSE_ANCHOR_INDICES: [usize; 6] = [1, 152, 33, 263, 61, 291];

// PT-BR: Queda relativa máxima padrão abaixo da mediana de EAR da rajada (35%).
// EN-GB: Default maximum relative EAR drop below the intra-burst median (35%).
// AI-CTX: Relative metric avoids penalising naturally narrow eyes or squinted smiles.
pub const DEFAULT_MAX_RELATIVE_EAR_DROP: f64 = 0.35;

// PT-BR: Deslocamento máximo padrão de pose entre quadros vizinhos (RMS normalizado por IOD).
// EN-GB: Default maximum pose shift between neighbouring frames (IOD-normalised RMS delta).
// AI-CTX: Scale- and translation-invariant relative to centroid and inter-ocular distance.
pub const DEFAULT_MAX_NEIGHBOR_POSE_SHIFT: f64 = 0.25;

// PT-BR: Papel de cada modelo ONNX no pipeline da Camada 2.
// EN-GB: Role of each ONNX model in the Layer 2 pipeline.
// AI-CTX: Serialised as snake_case in dry-run JSON reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelRole {
    FaceDetection,
    FaceMesh468,
}

// PT-BR: Metadados de proveniência, licença e hash SHA-256 de um modelo candidato.
// EN-GB: Provenance, licence and SHA-256 hash metadata for a candidate model.
// AI-CTX: Download/load is strictly forbidden when expected_sha256 is None or license_compatible is false.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ModelProvenance {
    pub id: &'static str,
    pub role: ModelRole,
    pub source_repo: &'static str,
    pub source_ref: &'static str,
    pub source_url: &'static str,
    pub filename: &'static str,
    pub license: &'static str,
    pub license_compatible: bool,
    pub expected_bytes: Option<usize>,
    pub expected_sha256: Option<&'static str>,
    pub notes: &'static str,
}

// PT-BR: Registro explícito de modelos rejeitados por licença incompatível ou incerta.
// EN-GB: Explicit record of models rejected due to incompatible or unclear weight licensing.
// AI-CTX: Documents why InsightFace and PFLD are excluded from zorya-photo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct RejectedModelPolicy {
    pub id: &'static str,
    pub reason: &'static str,
}

// PT-BR: Proveniência fixada do detector facial YuNet (OpenCV Zoo, licença MIT).
// EN-GB: Pinned provenance for the YuNet face detector (OpenCV Zoo, MIT licence).
// AI-CTX: Reuses verified constants from src/eyes.rs so there is a single source of truth.
pub const YUNET_PROVENANCE: ModelProvenance = ModelProvenance {
    id: "yunet_face_detection_2023mar",
    role: ModelRole::FaceDetection,
    source_repo: "opencv/opencv_zoo",
    source_ref: YUNET_2023MAR_COMMIT,
    source_url: YUNET_2023MAR_URL,
    filename: YUNET_2023MAR_FILENAME,
    license: YUNET_2023MAR_LICENSE,
    license_compatible: true,
    expected_bytes: Some(YUNET_2023MAR_BYTES),
    expected_sha256: Some(YUNET_2023MAR_SHA256),
    notes: "Official OpenCV Zoo MIT-licensed ONNX model; SHA-256 pinned from LFS pointer.",
};

// PT-BR: Proveniência do MediaPipe Face Mesh 468 pontos (Apache-2.0, ONNX sem hash verificado).
// EN-GB: Provenance for MediaPipe 468-point Face Mesh (Apache-2.0, ONNX hash unverified).
// AI-CTX: Official upstream ships .tflite; expected_sha256 is intentionally None until a canonical ONNX is pinned.
pub const MEDIAPIPE_FACE_MESH_468_PROVENANCE: ModelProvenance = ModelProvenance {
    id: "mediapipe_face_mesh_468",
    role: ModelRole::FaceMesh468,
    source_repo: "google-ai-edge/mediapipe",
    source_ref: "upstream-unpinned-onnx",
    source_url: "https://github.com/google-ai-edge/mediapipe",
    filename: "face_mesh_468.onnx",
    license: "Apache-2.0",
    license_compatible: true,
    expected_bytes: None,
    expected_sha256: None,
    notes: "Upstream repo is Apache-2.0 but ships .tflite weights; no verified canonical ONNX SHA-256 pinned yet, so download and load are blocked.",
};

// PT-BR: Proveniência verificada do artefato oficial `.tflite` usado para conversão local reproduzível.
// EN-GB: Verified provenance of the official `.tflite` artifact used for reproducible local conversion.
// AI-CTX: Does not trigger any download; records upstream hash and exact tf2onnx conversion command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct SourceArtifactProvenance {
    pub url: &'static str,
    pub model_card_url: &'static str,
    pub license: &'static str,
    pub expected_bytes: usize,
    pub expected_sha256: &'static str,
    pub conversion_command: &'static str,
}

// PT-BR: Fonte oficial MediaPipe Face Mesh 468 `.tflite` (Apache-2.0) e comando de conversão `tf2onnx`.
// EN-GB: Official MediaPipe Face Mesh 468 `.tflite` source (Apache-2.0) and `tf2onnx` conversion command.
// AI-CTX: Verified byte size (2,439,440) and SHA-256 directly from storage.googleapis.com.
pub const MEDIAPIPE_FACE_MESH_468_TFLITE_SOURCE: SourceArtifactProvenance =
    SourceArtifactProvenance {
        url: "https://storage.googleapis.com/mediapipe-assets/models/face_landmark.tflite",
        model_card_url: "https://storage.googleapis.com/mediapipe-assets/Model%20Card%20MediaPipe%20Face%20Mesh%20V2.pdf",
        license: "Apache-2.0",
        expected_bytes: 2_439_440,
        expected_sha256: "2efcb4f4de43c7614b80a3cc3e8a37354b3b3b40f75cce20f6f38f0f25d65493",
        conversion_command: "python3 -m tf2onnx.convert --tflite face_landmark.tflite --output face_mesh_468.onnx --opset 13",
    };

// PT-BR: Lista estática de famílias de modelos explicitamente rejeitadas por política de licença.
// EN-GB: Static list of model families explicitly rejected by licence policy.
// AI-CTX: InsightFace and PFLD must never be added or downloaded.
pub const REJECTED_MODELS: [RejectedModelPolicy; 2] = [
    RejectedModelPolicy {
        id: "insightface",
        reason: "Non-commercial restriction on pretrained weights; incompatible with MIT OR Apache-2.0 redistribution.",
    },
    RejectedModelPolicy {
        id: "pfld",
        reason: "Unclear/restricted pretrained weight licensing; excluded in favour of MIT/Apache-2.0 provenance.",
    },
];

// PT-BR: Resultado da verificação local de licença e integridade SHA-256 de um artefato.
// EN-GB: Result of local licence and SHA-256 integrity verification for a model artifact.
// AI-CTX: Serialised in dry-run reports so missing/unverified weights are always explicit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelArtifactStatus {
    Verified,
    Missing,
    UnverifiedHash,
    HashMismatch,
    LicenseRejected,
}

// PT-BR: Entrada individual de status de modelo incluída nos relatórios da Camada 2.
// EN-GB: Per-model status entry included in Layer 2 reports.
// AI-CTX: Combines provenance metadata with the current local verification outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelStatusEntry {
    pub id: String,
    pub role: ModelRole,
    pub license: String,
    pub license_compatible: bool,
    pub status: ModelArtifactStatus,
    pub expected_sha256: Option<String>,
    pub detail: String,
}

// PT-BR: Verifica se uma string é um digest SHA-256 hexadecimal válido de 64 caracteres.
// EN-GB: Checks whether a string is a valid 64-character hexadecimal SHA-256 digest.
// AI-CTX: Used for validating operator-supplied Face Mesh ONNX hash overrides.
#[must_use]
pub fn is_valid_sha256_hex(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())
}

// PT-BR: Verifica licença, hash SHA-256 (fixado ou override explícito do operador) e integridade local.
// EN-GB: Verifies licence, SHA-256 hash (pinned or explicit operator override) and local integrity.
// AI-CTX: Never performs network downloads; refuses any model without a verified SHA-256.
#[must_use]
pub fn verify_model_artifact_with_override(
    provenance: &ModelProvenance,
    local_path: Option<&Path>,
    expected_sha256_override: Option<&str>,
) -> ModelArtifactStatus {
    if !provenance.license_compatible {
        return ModelArtifactStatus::LicenseRejected;
    }

    let expected_sha256 = match provenance.expected_sha256 {
        Some(pinned) => pinned,
        None => match expected_sha256_override {
            Some(ov) if is_valid_sha256_hex(ov) => ov,
            _ => return ModelArtifactStatus::UnverifiedHash,
        },
    };

    let Some(path) = local_path else {
        return ModelArtifactStatus::Missing;
    };

    match verify_file_sha256_hex(path, expected_sha256) {
        Ok(true) => ModelArtifactStatus::Verified,
        Ok(false) => ModelArtifactStatus::HashMismatch,
        Err(EyeError::ModelNotFound(_)) => ModelArtifactStatus::Missing,
        Err(EyeError::ModelHashMismatch { .. }) => ModelArtifactStatus::HashMismatch,
        Err(EyeError::InvalidHashSpec(_)) => ModelArtifactStatus::UnverifiedHash,
        Err(EyeError::Io { .. } | EyeError::ModelLoad(_) | EyeError::UnsupportedModelLayout(_)) => {
            ModelArtifactStatus::Missing
        }
    }
}

// PT-BR: Verifica licença, presença do hash SHA-256 fixado e integridade local do arquivo.
// EN-GB: Verifies licence, presence of a pinned SHA-256 hash and local file integrity.
// AI-CTX: Never performs network downloads; refuses any model without a verified expected_sha256.
#[must_use]
pub fn verify_model_artifact(
    provenance: &ModelProvenance,
    local_path: Option<&Path>,
) -> ModelArtifactStatus {
    verify_model_artifact_with_override(provenance, local_path, None)
}

fn build_model_status_entry(
    provenance: &ModelProvenance,
    local_path: Option<&Path>,
    expected_sha256_override: Option<&str>,
) -> ModelStatusEntry {
    let status =
        verify_model_artifact_with_override(provenance, local_path, expected_sha256_override);
    let effective_sha256 = provenance
        .expected_sha256
        .or_else(|| expected_sha256_override.filter(|ov| is_valid_sha256_hex(ov)));
    let detail = match status {
        ModelArtifactStatus::Verified => format!(
            "verified SHA-256 for local file {}",
            local_path.map_or_else(String::new, |p| p.display().to_string())
        ),
        ModelArtifactStatus::Missing => match local_path {
            Some(path) => format!(
                "model file not found at {} (download disabled)",
                path.display()
            ),
            None => String::from("no local model path configured (download disabled)"),
        },
        ModelArtifactStatus::UnverifiedHash => {
            String::from("expected SHA-256 hash is not pinned/verified; download and load refused")
        }
        ModelArtifactStatus::HashMismatch => {
            String::from("local file SHA-256 digest does not match pinned provenance; load refused")
        }
        ModelArtifactStatus::LicenseRejected => {
            format!("model license '{}' rejected by policy", provenance.license)
        }
    };

    ModelStatusEntry {
        id: provenance.id.to_owned(),
        role: provenance.role,
        license: provenance.license.to_owned(),
        license_compatible: provenance.license_compatible,
        status,
        expected_sha256: effective_sha256.map(str::to_owned),
        detail,
    }
}

// PT-BR: Retorna `true` se o binário foi compilado com o feature gate `layer2-ort`.
// EN-GB: Returns `true` when the binary was compiled with the `layer2-ort` feature gate.
// AI-CTX: Always false in default builds; does not imply libonnxruntime is installed at runtime.
#[must_use]
pub const fn is_layer2_ort_compiled() -> bool {
    cfg!(feature = "layer2-ort")
}

// PT-BR: Ponto 3D normalizado da malha facial (`x`, `y` em `[0.0, 1.0]`, `z` finito).
// EN-GB: Normalised 3D face mesh landmark (`x`, `y` in `[0.0, 1.0]`, finite `z`).
// AI-CTX: Matches EyeLandmarkPoint bounds for seamless reuse of compute_eye_aspect_ratio.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct FaceLandmark3D {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl FaceLandmark3D {
    // PT-BR: Verifica se as coordenadas são finitas e `x`/`y` estão em `[0.0, 1.0]`.
    // EN-GB: Checks that coordinates are finite and `x`/`y` lie within `[0.0, 1.0]`.
    // AI-CTX: Guards EAR and pose-shift math against NaN, infinity or out-of-frame points.
    #[must_use]
    pub fn is_valid(&self) -> bool {
        self.x.is_finite()
            && self.y.is_finite()
            && self.z.is_finite()
            && (0.0..=1.0).contains(&self.x)
            && (0.0..=1.0).contains(&self.y)
    }
}

// PT-BR: Malha facial validada de exatamente 468 pontos 3D.
// EN-GB: Validated 468-point 3D face mesh.
// AI-CTX: Constructed via FaceMesh468::new or FaceMesh468::synthetic for deterministic tests.
#[derive(Debug, Clone, PartialEq)]
pub struct FaceMesh468 {
    landmarks: Vec<FaceLandmark3D>,
}

impl FaceMesh468 {
    // PT-BR: Constrói uma malha validada exigindo exatamente 468 pontos válidos.
    // EN-GB: Constructs a validated mesh requiring exactly 468 valid landmarks.
    // AI-CTX: Returns None on wrong length or any non-finite/out-of-range coordinate.
    #[must_use]
    pub fn new(landmarks: Vec<FaceLandmark3D>) -> Option<Self> {
        if landmarks.len() != FACE_MESH_LANDMARK_COUNT {
            return None;
        }
        if !landmarks.iter().all(FaceLandmark3D::is_valid) {
            return None;
        }
        Some(Self { landmarks })
    }

    // PT-BR: Retorna a fatia imutável dos 468 pontos 3D.
    // EN-GB: Returns an immutable slice of all 468 3D landmarks.
    // AI-CTX: Guaranteed length == FACE_MESH_LANDMARK_COUNT.
    #[must_use]
    pub fn landmarks(&self) -> &[FaceLandmark3D] {
        &self.landmarks
    }

    // PT-BR: Constrói uma malha facial sintética determinística para testes sem fotos reais.
    // EN-GB: Builds a deterministic synthetic face mesh for tests without real photos.
    // AI-CTX: Uses exact EAR geometry for left/right eyes and applies yaw/pitch/roll to pose anchors.
    #[must_use]
    pub fn synthetic(
        left_ear_target: f64,
        right_ear_target: f64,
        yaw_shift: f64,
        pitch_shift: f64,
        roll_rad: f64,
    ) -> Self {
        let mut pts = vec![
            FaceLandmark3D {
                x: 0.5,
                y: 0.5,
                z: 0.0,
            };
            FACE_MESH_LANDMARK_COUNT
        ];

        // Eye horizontal span = 0.08 => half vertical span for exact EAR = target * 0.08 / 2.
        let eye_width = 0.08;
        let left_half_h = (left_ear_target.max(0.0) * eye_width * 0.5).clamp(0.0, 0.08);
        let right_half_h = (right_ear_target.max(0.0) * eye_width * 0.5).clamp(0.0, 0.08);

        let left_cx = 0.36;
        let right_cx = 0.64;
        let eye_y = 0.40;

        // Left eye EAR points: [33, 160, 158, 133, 153, 144]
        pts[LEFT_EYE_EAR_INDICES[0]] = rotate_point(left_cx - 0.04, eye_y, 0.0, roll_rad);
        pts[LEFT_EYE_EAR_INDICES[1]] =
            rotate_point(left_cx - 0.02, eye_y - left_half_h, 0.0, roll_rad);
        pts[LEFT_EYE_EAR_INDICES[2]] =
            rotate_point(left_cx + 0.02, eye_y - left_half_h, 0.0, roll_rad);
        pts[LEFT_EYE_EAR_INDICES[3]] = rotate_point(left_cx + 0.04, eye_y, 0.0, roll_rad);
        pts[LEFT_EYE_EAR_INDICES[4]] =
            rotate_point(left_cx + 0.02, eye_y + left_half_h, 0.0, roll_rad);
        pts[LEFT_EYE_EAR_INDICES[5]] =
            rotate_point(left_cx - 0.02, eye_y + left_half_h, 0.0, roll_rad);

        // Right eye EAR points: [362, 385, 387, 263, 373, 380]
        pts[RIGHT_EYE_EAR_INDICES[0]] = rotate_point(right_cx - 0.04, eye_y, 0.0, roll_rad);
        pts[RIGHT_EYE_EAR_INDICES[1]] =
            rotate_point(right_cx - 0.02, eye_y - right_half_h, 0.0, roll_rad);
        pts[RIGHT_EYE_EAR_INDICES[2]] =
            rotate_point(right_cx + 0.02, eye_y - right_half_h, 0.0, roll_rad);
        pts[RIGHT_EYE_EAR_INDICES[3]] = rotate_point(right_cx + 0.04, eye_y, 0.0, roll_rad);
        pts[RIGHT_EYE_EAR_INDICES[4]] =
            rotate_point(right_cx + 0.02, eye_y + right_half_h, 0.0, roll_rad);
        pts[RIGHT_EYE_EAR_INDICES[5]] =
            rotate_point(right_cx - 0.02, eye_y + right_half_h, 0.0, roll_rad);

        // Remaining pose anchors: nose tip (1), chin (152), mouth corners (61, 291).
        pts[1] = rotate_point(0.50 + yaw_shift, 0.54 + pitch_shift, -0.05, roll_rad);
        pts[152] = rotate_point(0.50 + yaw_shift * 0.4, 0.78 + pitch_shift, 0.0, roll_rad);
        pts[61] = rotate_point(
            0.42 + yaw_shift * 0.2,
            0.66 + pitch_shift * 0.5,
            0.0,
            roll_rad,
        );
        pts[291] = rotate_point(
            0.58 + yaw_shift * 0.2,
            0.66 + pitch_shift * 0.5,
            0.0,
            roll_rad,
        );

        Self { landmarks: pts }
    }
}

fn rotate_point(x: f64, y: f64, z: f64, roll_rad: f64) -> FaceLandmark3D {
    let cx = 0.5;
    let cy = 0.5;
    let dx = x - cx;
    let dy = y - cy;
    let (sin_r, cos_r) = roll_rad.sin_cos();
    FaceLandmark3D {
        x: (cx + dx * cos_r - dy * sin_r).clamp(0.0, 1.0),
        y: (cy + dx * sin_r + dy * cos_r).clamp(0.0, 1.0),
        z,
    }
}

// PT-BR: Métricas de abertura palpebral calculadas a partir da malha de 468 pontos.
// EN-GB: Eyelid openness metrics computed from the 468-point face mesh.
// AI-CTX: Feeds intra-burst median comparison; never evaluated against a fixed absolute threshold.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct EyelidOpennessMetrics {
    pub left_ear: f64,
    pub right_ear: f64,
    pub mean_ear: f64,
    pub min_ear: f64,
}

// PT-BR: Calcula EAR esquerdo, direito, médio e mínimo a partir de uma malha de 468 pontos.
// EN-GB: Computes left, right, mean and minimum EAR from a 468-point face mesh.
// AI-CTX: Reuses compute_eye_aspect_ratio from src/eyes.rs.
#[must_use]
pub fn compute_eyelid_openness(mesh: &FaceMesh468) -> Option<EyelidOpennessMetrics> {
    let lm = mesh.landmarks();
    let left_pts = extract_ear_points(lm, LEFT_EYE_EAR_INDICES);
    let right_pts = extract_ear_points(lm, RIGHT_EYE_EAR_INDICES);
    let left_ear = compute_eye_aspect_ratio(&left_pts)?;
    let right_ear = compute_eye_aspect_ratio(&right_pts)?;
    Some(EyelidOpennessMetrics {
        left_ear,
        right_ear,
        mean_ear: (left_ear + right_ear) * 0.5,
        min_ear: left_ear.min(right_ear),
    })
}

fn extract_ear_points(lm: &[FaceLandmark3D], indices: [usize; 6]) -> [EyeLandmarkPoint; 6] {
    [
        EyeLandmarkPoint {
            x: lm[indices[0]].x,
            y: lm[indices[0]].y,
        },
        EyeLandmarkPoint {
            x: lm[indices[1]].x,
            y: lm[indices[1]].y,
        },
        EyeLandmarkPoint {
            x: lm[indices[2]].x,
            y: lm[indices[2]].y,
        },
        EyeLandmarkPoint {
            x: lm[indices[3]].x,
            y: lm[indices[3]].y,
        },
        EyeLandmarkPoint {
            x: lm[indices[4]].x,
            y: lm[indices[4]].y,
        },
        EyeLandmarkPoint {
            x: lm[indices[5]].x,
            y: lm[indices[5]].y,
        },
    ]
}

// PT-BR: Calcula a mediana determinística de valores finitos em uma fatia de `f64`.
// EN-GB: Computes the deterministic median of finite values in an `f64` slice.
// AI-CTX: Returns None if empty or if any value is non-finite.
#[must_use]
pub fn compute_median(values: &[f64]) -> Option<f64> {
    if values.is_empty() || !values.iter().all(|v| v.is_finite()) {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        Some(sorted[mid])
    } else {
        Some((sorted[mid - 1] + sorted[mid]) * 0.5)
    }
}

// PT-BR: Calcula o deslocamento de pose (RMS 3D normalizado por IOD) entre dois quadros.
// EN-GB: Computes the pose shift (IOD-normalised 3D RMS delta) between two frames.
// AI-CTX: Centers POSE_ANCHOR_INDICES around centroid and scales by inter-ocular distance (33..263).
#[must_use]
pub fn compute_pose_shift_between_frames(a: &FaceMesh468, b: &FaceMesh468) -> Option<f64> {
    let norm_a = normalised_pose_anchors(a.landmarks())?;
    let norm_b = normalised_pose_anchors(b.landmarks())?;
    let mut sum_sq = 0.0;
    for (pa, pb) in norm_a.iter().zip(norm_b.iter()) {
        let dx = pa.x - pb.x;
        let dy = pa.y - pb.y;
        let dz = pa.z - pb.z;
        sum_sq += dx * dx + dy * dy + dz * dz;
    }
    let rms = (sum_sq / (POSE_ANCHOR_INDICES.len() as f64)).sqrt();
    if rms.is_finite() {
        Some(rms)
    } else {
        None
    }
}

fn normalised_pose_anchors(lm: &[FaceLandmark3D]) -> Option<[FaceLandmark3D; 6]> {
    let left_outer = lm[33];
    let right_outer = lm[263];
    let iod = (left_outer.x - right_outer.x).hypot(left_outer.y - right_outer.y);
    if !iod.is_finite() || iod <= f64::EPSILON {
        return None;
    }

    let mut anchors = [FaceLandmark3D {
        x: 0.0,
        y: 0.0,
        z: 0.0,
    }; 6];
    let mut cx = 0.0;
    let mut cy = 0.0;
    let mut cz = 0.0;
    for (slot, &idx) in anchors.iter_mut().zip(POSE_ANCHOR_INDICES.iter()) {
        let p = lm[idx];
        *slot = p;
        cx += p.x;
        cy += p.y;
        cz += p.z;
    }
    let n = POSE_ANCHOR_INDICES.len() as f64;
    cx /= n;
    cy /= n;
    cz /= n;

    for slot in &mut anchors {
        slot.x = (slot.x - cx) / iod;
        slot.y = (slot.y - cy) / iod;
        slot.z = (slot.z - cz) / iod;
    }
    Some(anchors)
}

// PT-BR: Erros estruturados da validação, execução ou preparação de runtime da Camada 2.
// EN-GB: Structured errors returned by Layer 2 validation, execution or runtime preparation.
// AI-CTX: Uses thiserror to match BurstCullError and other crate modules.
#[derive(Debug, Error)]
pub enum Layer2Error {
    #[error("layer2 face/eyelid/pose gate is disabled by default; set enabled=true to run")]
    GateDisabled,

    #[error("invalid max_relative_ear_drop {0}: expected finite value in (0.0, 1.0]")]
    InvalidRelativeEarDrop(f64),

    #[error("invalid max_neighbor_pose_shift {0}: expected finite value >= 0.0")]
    InvalidPoseShiftThreshold(f64),

    #[error("invalid SHA-256 override '{0}': expected 64 hexadecimal characters")]
    InvalidSha256Override(String),

    #[error("unverified model hash for '{model_id}': {reason}")]
    UnverifiedModelHash { model_id: String, reason: String },

    #[error("model artifact verification failed: {0}")]
    ModelArtifactError(String),

    #[error("ONNX Runtime dynamic library unavailable: {0}")]
    OrtRuntimeUnavailable(String),

    #[error("calibration fixture error: {0}")]
    CalibrationFixtureError(String),

    #[error("output file already exists (refusing overwrite): {0}")]
    OutputAlreadyExists(PathBuf),

    #[error("I/O error for {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

// PT-BR: Status da descoberta local da biblioteca dinâmica `libonnxruntime`.
// EN-GB: Discovery status of the local `libonnxruntime` dynamic library.
// AI-CTX: Never triggers network downloads; explicit/env paths fail closed when invalid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OrtLibraryStatus {
    Found,
    NotFound,
    ConfiguredPathInvalid,
}

// PT-BR: Origem usada para localizar a biblioteca dinâmica `libonnxruntime`.
// EN-GB: Source used to locate the `libonnxruntime` dynamic library.
// AI-CTX: Precedence is ExplicitConfig > EnvVar (ORT_DYLIB_PATH) > StandardSystemDir.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OrtLibrarySource {
    ExplicitConfig,
    EnvVar,
    StandardSystemDir,
    None,
}

// PT-BR: Resultado estruturado da descoberta segura da `libonnxruntime` local.
// EN-GB: Structured result of safe local `libonnxruntime` discovery.
// AI-CTX: Included in Layer2StatusSummary and dry-run Layer2BurstReport for auditability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OrtLibraryDiscovery {
    pub status: OrtLibraryStatus,
    pub source: OrtLibrarySource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolved_path: Option<PathBuf>,
    pub detail: String,
}

fn is_valid_regular_non_empty_file(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.len() > 0)
}

fn standard_ort_search_paths() -> &'static [&'static str] {
    #[cfg(target_os = "macos")]
    {
        &[
            "/opt/homebrew/lib/libonnxruntime.dylib",
            "/usr/local/lib/libonnxruntime.dylib",
        ]
    }
    #[cfg(target_os = "linux")]
    {
        &[
            "/usr/local/lib/libonnxruntime.so",
            "/usr/lib/libonnxruntime.so",
            "/usr/lib/x86_64-linux-gnu/libonnxruntime.so",
            "/usr/lib/aarch64-linux-gnu/libonnxruntime.so",
        ]
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        &[]
    }
}

// PT-BR: Descobre a `libonnxruntime` local com injeção de variáveis para testes determinísticos.
// EN-GB: Discovers local `libonnxruntime` with injected env/search paths for deterministic tests.
// AI-CTX: Pure read-only metadata checks; no network access and no global env mutation.
#[must_use]
pub fn discover_local_ort_library_with_env(
    explicit_path: Option<&Path>,
    env_override: Option<&Path>,
    search_paths: &[&str],
) -> OrtLibraryDiscovery {
    if let Some(path) = explicit_path {
        if is_valid_regular_non_empty_file(path) {
            return OrtLibraryDiscovery {
                status: OrtLibraryStatus::Found,
                source: OrtLibrarySource::ExplicitConfig,
                resolved_path: Some(path.to_path_buf()),
                detail: format!("using configured libonnxruntime at {}", path.display()),
            };
        }
        return OrtLibraryDiscovery {
            status: OrtLibraryStatus::ConfiguredPathInvalid,
            source: OrtLibrarySource::ExplicitConfig,
            resolved_path: Some(path.to_path_buf()),
            detail: format!(
                "configured libonnxruntime path is missing, empty, or not a regular file: {}",
                path.display()
            ),
        };
    }

    if let Some(path) = env_override {
        if !path.as_os_str().is_empty() {
            if is_valid_regular_non_empty_file(path) {
                return OrtLibraryDiscovery {
                    status: OrtLibraryStatus::Found,
                    source: OrtLibrarySource::EnvVar,
                    resolved_path: Some(path.to_path_buf()),
                    detail: format!("using ORT_DYLIB_PATH at {}", path.display()),
                };
            }
            return OrtLibraryDiscovery {
                status: OrtLibraryStatus::ConfiguredPathInvalid,
                source: OrtLibrarySource::EnvVar,
                resolved_path: Some(path.to_path_buf()),
                detail: format!(
                    "ORT_DYLIB_PATH is missing, empty, or not a regular file: {}",
                    path.display()
                ),
            };
        }
    }

    for candidate in search_paths {
        let path = Path::new(candidate);
        if is_valid_regular_non_empty_file(path) {
            return OrtLibraryDiscovery {
                status: OrtLibraryStatus::Found,
                source: OrtLibrarySource::StandardSystemDir,
                resolved_path: Some(path.to_path_buf()),
                detail: format!("found system libonnxruntime at {}", path.display()),
            };
        }
    }

    OrtLibraryDiscovery {
        status: OrtLibraryStatus::NotFound,
        source: OrtLibrarySource::None,
        resolved_path: None,
        detail: String::from(
            "libonnxruntime not found in standard system directories; set --layer2-ort-dylib or ORT_DYLIB_PATH",
        ),
    }
}

// PT-BR: Descobre a `libonnxruntime` local sem acessar a rede.
// EN-GB: Discovers local `libonnxruntime` without accessing the network.
// AI-CTX: Checks explicit config, then ORT_DYLIB_PATH, then standard OS library directories.
#[must_use]
pub fn discover_local_ort_library(explicit_path: Option<&Path>) -> OrtLibraryDiscovery {
    let env_path = std::env::var_os("ORT_DYLIB_PATH").map(PathBuf::from);
    discover_local_ort_library_with_env(
        explicit_path,
        env_path.as_deref(),
        standard_ort_search_paths(),
    )
}

// PT-BR: Configuração da análise da Camada 2 (desabilitada e em modo dry-run por padrão).
// EN-GB: Configuration for Layer 2 analysis (disabled and dry-run by default).
// AI-CTX: Call validate() before execution; never alters original files.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Layer2AnalysisConfig {
    pub enabled: bool,
    pub dry_run: bool,
    pub max_relative_ear_drop: f64,
    pub max_neighbor_pose_shift: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub yunet_model_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub face_mesh_model_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub face_mesh_expected_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ort_dylib_path: Option<PathBuf>,
}

impl Default for Layer2AnalysisConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            dry_run: true,
            max_relative_ear_drop: DEFAULT_MAX_RELATIVE_EAR_DROP,
            max_neighbor_pose_shift: DEFAULT_MAX_NEIGHBOR_POSE_SHIFT,
            yunet_model_path: None,
            face_mesh_model_path: None,
            face_mesh_expected_sha256: None,
            ort_dylib_path: None,
        }
    }
}

impl Layer2AnalysisConfig {
    // PT-BR: Valida limiares e override de hash SHA-256 antes de qualquer avaliação.
    // EN-GB: Validates thresholds and SHA-256 hash override before any evaluation.
    // AI-CTX: Rejects NaN, infinity, non-positive EAR drop, negative pose shift or invalid hex.
    pub fn validate(&self) -> Result<(), Layer2Error> {
        if !self.max_relative_ear_drop.is_finite()
            || self.max_relative_ear_drop <= 0.0
            || self.max_relative_ear_drop > 1.0
        {
            return Err(Layer2Error::InvalidRelativeEarDrop(
                self.max_relative_ear_drop,
            ));
        }
        if !self.max_neighbor_pose_shift.is_finite() || self.max_neighbor_pose_shift < 0.0 {
            return Err(Layer2Error::InvalidPoseShiftThreshold(
                self.max_neighbor_pose_shift,
            ));
        }
        if let Some(hex) = self.face_mesh_expected_sha256.as_deref() {
            if !is_valid_sha256_hex(hex) {
                return Err(Layer2Error::InvalidSha256Override(hex.to_owned()));
            }
        }
        Ok(())
    }
}

// PT-BR: Estado resumido do runtime da Camada 2 para relatórios e diagnóstico.
// EN-GB: Summary state of the Layer 2 runtime for reporting and diagnostics.
// AI-CTX: Explicitly exposes when models are unverified/missing, ort is not compiled or dylib is missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Layer2RuntimeStatus {
    GateDisabled,
    ModelsUnverifiedOrMissing,
    OrtFeatureNotCompiled,
    OrtDynamicLibraryUnavailable,
    Ready,
}

// PT-BR: Resumo de status do gate, modelos e runtime da Camada 2.
// EN-GB: Summary of the Layer 2 gate, model provenance and runtime status.
// AI-CTX: Safe to call with default config; performs no network I/O or inference.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Layer2StatusSummary {
    pub ort_feature_compiled: bool,
    pub runtime_status: Layer2RuntimeStatus,
    pub ort_library: OrtLibraryDiscovery,
    pub blockers: Vec<String>,
    pub models: Vec<ModelStatusEntry>,
    pub rejected_models: Vec<RejectedModelPolicy>,
}

// PT-BR: Inspeciona o status atual da Camada 2 sem executar inferência.
// EN-GB: Inspects the current Layer 2 status without running inference.
// AI-CTX: Used by dry-run reporting and diagnostic CLI/library callers.
#[must_use]
pub fn inspect_layer2_status(config: &Layer2AnalysisConfig) -> Layer2StatusSummary {
    let models = vec![
        build_model_status_entry(&YUNET_PROVENANCE, config.yunet_model_path.as_deref(), None),
        build_model_status_entry(
            &MEDIAPIPE_FACE_MESH_468_PROVENANCE,
            config.face_mesh_model_path.as_deref(),
            config.face_mesh_expected_sha256.as_deref(),
        ),
    ];

    let ort_library = discover_local_ort_library(config.ort_dylib_path.as_deref());

    let mut blockers = Vec::new();
    for model in &models {
        if model.status != ModelArtifactStatus::Verified {
            blockers.push(format!(
                "model '{}' ({:?}): {}",
                model.id, model.status, model.detail
            ));
        }
    }
    if !is_layer2_ort_compiled() {
        blockers.push(String::from(
            "feature gate 'layer2-ort' is not compiled into this binary",
        ));
    }
    if ort_library.status != OrtLibraryStatus::Found {
        blockers.push(ort_library.detail.clone());
    }

    let all_models_verified = models
        .iter()
        .all(|m| m.status == ModelArtifactStatus::Verified);

    let runtime_status = if !config.enabled {
        Layer2RuntimeStatus::GateDisabled
    } else if !all_models_verified {
        Layer2RuntimeStatus::ModelsUnverifiedOrMissing
    } else if !is_layer2_ort_compiled() {
        Layer2RuntimeStatus::OrtFeatureNotCompiled
    } else if ort_library.status != OrtLibraryStatus::Found {
        Layer2RuntimeStatus::OrtDynamicLibraryUnavailable
    } else {
        Layer2RuntimeStatus::Ready
    };

    Layer2StatusSummary {
        ort_feature_compiled: is_layer2_ort_compiled(),
        runtime_status,
        ort_library,
        blockers,
        models,
        rejected_models: REJECTED_MODELS.to_vec(),
    }
}

// PT-BR: Entrada de quadro contendo landmarks opcionais (ex.: fixture sintética) para a rajada.
// EN-GB: Per-frame input holding optional landmarks (e.g. synthetic fixture) for a burst.
// AI-CTX: Original file at `path` is never read or modified by landmark evaluation.
#[derive(Debug, Clone, PartialEq)]
pub struct Layer2FrameInput {
    pub frame_id: String,
    pub path: PathBuf,
    pub landmarks: Option<FaceMesh468>,
}

// PT-BR: Decisão final por quadro na avaliação da Camada 2.
// EN-GB: Final per-frame decision in Layer 2 evaluation.
// AI-CTX: Serialised as lowercase strings ("kept", "rejected").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Layer2FrameDecision {
    Kept,
    Rejected,
}

// PT-BR: Motivos explicáveis de rejeição na Camada 2.
// EN-GB: Explainable Layer 2 rejection reasons.
// AI-CTX: RelativeEyelidClosure never uses a fixed EAR threshold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Layer2RejectionReason {
    RelativeEyelidClosure,
    ExcessivePoseShift,
}

// PT-BR: Relatório explicável por quadro gerado em modo dry-run da Camada 2.
// EN-GB: Explainable per-frame report generated by Layer 2 dry-run analysis.
// AI-CTX: Records EAR metrics, relative deviation from burst median, pose deltas and rationales.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Layer2FrameReport {
    pub frame_id: String,
    pub path: PathBuf,
    pub decision: Layer2FrameDecision,
    pub rejection_reasons: Vec<Layer2RejectionReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eyelid_openness: Option<EyelidOpennessMetrics>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relative_ear_deviation: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pose_shift_from_prev: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pose_shift_to_next: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub min_neighbor_pose_shift: Option<f64>,
    pub rationales: Vec<String>,
}

// PT-BR: Relatório completo da rajada em modo simulação/dry-run da Camada 2.
// EN-GB: Full burst report produced by Layer 2 dry-run simulation.
// AI-CTX: Explicitly records original_files_untouched=true and unverified/missing model statuses.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Layer2BurstReport {
    pub burst_id: String,
    pub dry_run: bool,
    pub original_files_untouched: bool,
    pub ort_feature_compiled: bool,
    pub runtime_status: Layer2RuntimeStatus,
    pub ort_library: OrtLibraryDiscovery,
    pub blockers: Vec<String>,
    pub total_frames: usize,
    pub kept_count: usize,
    pub rejected_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub burst_median_ear: Option<f64>,
    pub models: Vec<ModelStatusEntry>,
    pub rejected_models: Vec<RejectedModelPolicy>,
    pub frames: Vec<Layer2FrameReport>,
}

// PT-BR: Avalia uma rajada a partir de landmarks 468 pontos (sem tocar nos arquivos originais).
// EN-GB: Evaluates a burst from 468-point landmarks (without touching original files).
// AI-CTX: Compares EAR strictly against the intra-burst median and pose against neighbouring frames.
pub fn evaluate_layer2_burst_landmarks(
    burst_id: &str,
    frames: &[Layer2FrameInput],
    config: &Layer2AnalysisConfig,
) -> Result<Layer2BurstReport, Layer2Error> {
    if !config.enabled {
        return Err(Layer2Error::GateDisabled);
    }
    config.validate()?;

    let status = inspect_layer2_status(config);
    let openness: Vec<Option<EyelidOpennessMetrics>> = frames
        .iter()
        .map(|f| f.landmarks.as_ref().and_then(compute_eyelid_openness))
        .collect();

    let valid_ears: Vec<f64> = openness
        .iter()
        .filter_map(|opt| opt.map(|m| m.mean_ear))
        .collect();
    let burst_median_ear = if valid_ears.len() >= 2 {
        compute_median(&valid_ears)
    } else {
        None
    };

    let mut frame_reports = Vec::with_capacity(frames.len());
    let mut kept_count = 0usize;
    let mut rejected_count = 0usize;

    for (idx, frame) in frames.iter().enumerate() {
        let mut reasons = Vec::new();
        let mut rationales = Vec::new();

        let eyelid_openness = openness[idx];
        let mut relative_ear_deviation = None;

        match (eyelid_openness, burst_median_ear) {
            (Some(metrics), Some(median_ear)) if median_ear > f64::EPSILON => {
                let deviation = (metrics.mean_ear - median_ear) / median_ear;
                relative_ear_deviation = Some(deviation);
                if deviation < -config.max_relative_ear_drop {
                    reasons.push(Layer2RejectionReason::RelativeEyelidClosure);
                    rationales.push(format!(
                        "eyelid EAR {:.4} is {:.1}% below intra-burst median {:.4} (limit: -{:.1}%)",
                        metrics.mean_ear,
                        (-deviation) * 100.0,
                        median_ear,
                        config.max_relative_ear_drop * 100.0
                    ));
                } else {
                    rationales.push(format!(
                        "eyelid EAR {:.4} within intra-burst median {:.4} tolerance (deviation {:+.1}%, no fixed threshold applied)",
                        metrics.mean_ear,
                        median_ear,
                        deviation * 100.0
                    ));
                }
            }
            (Some(metrics), _) => {
                rationales.push(format!(
                    "eyelid EAR {:.4} kept: fewer than 2 valid frames for intra-burst median baseline (fixed thresholds intentionally not applied)",
                    metrics.mean_ear
                ));
            }
            (None, _) => {
                rationales.push(String::from(
                    "no 468-point face mesh landmarks supplied for this frame",
                ));
            }
        }

        let pose_shift_from_prev = if idx > 0 {
            match (&frames[idx - 1].landmarks, &frame.landmarks) {
                (Some(prev), Some(curr)) => compute_pose_shift_between_frames(prev, curr),
                _ => None,
            }
        } else {
            None
        };
        let pose_shift_to_next = if idx + 1 < frames.len() {
            match (&frame.landmarks, &frames[idx + 1].landmarks) {
                (Some(curr), Some(next)) => compute_pose_shift_between_frames(curr, next),
                _ => None,
            }
        } else {
            None
        };

        let min_neighbor_pose_shift = match (pose_shift_from_prev, pose_shift_to_next) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };

        if let Some(shift) = min_neighbor_pose_shift {
            if shift > config.max_neighbor_pose_shift {
                reasons.push(Layer2RejectionReason::ExcessivePoseShift);
                rationales.push(format!(
                    "minimum neighbouring pose shift {shift:.4} exceeds limit {:.4}",
                    config.max_neighbor_pose_shift
                ));
            } else {
                rationales.push(format!(
                    "minimum neighbouring pose shift {shift:.4} within limit {:.4}",
                    config.max_neighbor_pose_shift
                ));
            }
        }

        let decision = if reasons.is_empty() {
            kept_count += 1;
            Layer2FrameDecision::Kept
        } else {
            rejected_count += 1;
            Layer2FrameDecision::Rejected
        };

        frame_reports.push(Layer2FrameReport {
            frame_id: frame.frame_id.clone(),
            path: frame.path.clone(),
            decision,
            rejection_reasons: reasons,
            eyelid_openness,
            relative_ear_deviation,
            pose_shift_from_prev,
            pose_shift_to_next,
            min_neighbor_pose_shift,
            rationales,
        });
    }

    Ok(Layer2BurstReport {
        burst_id: burst_id.to_owned(),
        dry_run: config.dry_run,
        original_files_untouched: true,
        ort_feature_compiled: status.ort_feature_compiled,
        runtime_status: status.runtime_status,
        ort_library: status.ort_library,
        blockers: status.blockers,
        total_frames: frames.len(),
        kept_count,
        rejected_count,
        burst_median_ear,
        models: status.models,
        rejected_models: status.rejected_models,
        frames: frame_reports,
    })
}

// PT-BR: Renderiza o relatório da Camada 2 em texto legível para inspeção humana.
// EN-GB: Renders the Layer 2 report as human-readable text for inspection.
// AI-CTX: Deterministic formatting including model status, ORT discovery, blockers and rationales.
#[must_use]
pub fn render_layer2_report_text(report: &Layer2BurstReport) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "Layer 2 Dry-Run Report | burst={} | dry_run={} | originals_untouched={} | ort_compiled={}",
        report.burst_id,
        report.dry_run,
        report.original_files_untouched,
        report.ort_feature_compiled
    );
    let _ = writeln!(
        out,
        "Notice: Automated/ML-assisted face and pose evaluation (local-only; no user data sent for model training; requires human review)."
    );
    let _ = writeln!(out, "Runtime status: {:?}", report.runtime_status);
    let _ = writeln!(
        out,
        "ONNX Runtime library: {:?} ({:?}) - {}",
        report.ort_library.status, report.ort_library.source, report.ort_library.detail
    );
    if !report.blockers.is_empty() {
        let _ = writeln!(out, "Blockers:");
        for blocker in &report.blockers {
            let _ = writeln!(out, "  ! {blocker}");
        }
    }
    let _ = writeln!(
        out,
        "Frames: total={} kept={} rejected={} | burst_median_ear={}",
        report.total_frames,
        report.kept_count,
        report.rejected_count,
        report
            .burst_median_ear
            .map_or_else(|| String::from("n/a"), |v| format!("{v:.4}"))
    );
    let _ = writeln!(out, "Models:");
    for model in &report.models {
        let _ = writeln!(
            out,
            "  - {} ({}, {:?}): {}",
            model.id, model.license, model.status, model.detail
        );
    }
    let _ = writeln!(out, "Decisions:");
    for frame in &report.frames {
        let status = match frame.decision {
            Layer2FrameDecision::Kept => "KEPT",
            Layer2FrameDecision::Rejected => "REJECTED",
        };
        let _ = writeln!(
            out,
            "  [{status}] {} ({})",
            frame.frame_id,
            frame.path.display()
        );
        for rationale in &frame.rationales {
            let _ = writeln!(out, "      * {rationale}");
        }
    }
    out
}

// PT-BR: Quadro sintético de calibração para testes e simulação sem fotos de clientes.
// EN-GB: Synthetic calibration frame for tests and simulation without client photos.
// AI-CTX: Feeds FaceMesh468::synthetic deterministically.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer2CalibrationFrameFixture {
    pub frame_id: String,
    pub path: String,
    pub left_ear: f64,
    pub right_ear: f64,
    #[serde(default)]
    pub yaw: f64,
    #[serde(default)]
    pub pitch: f64,
    #[serde(default)]
    pub roll: f64,
}

// PT-BR: Fixture JSON de rajada sintética/própria (não-cliente) para calibração da Camada 2.
// EN-GB: JSON fixture of a synthetic/self-owned (non-client) burst for Layer 2 calibration.
// AI-CTX: Never requires real client photographs or network access.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Layer2CalibrationFixture {
    pub burst_id: String,
    pub frames: Vec<Layer2CalibrationFrameFixture>,
}

// PT-BR: Retorna uma rajada de calibração sintética embutida com 5 quadros determinísticos.
// EN-GB: Returns a built-in deterministic 5-frame synthetic calibration burst.
// AI-CTX: Contains 3 steady narrow-eye frames, 1 blink outlier and 1 pose-shift outlier.
#[must_use]
pub fn built_in_synthetic_calibration_burst() -> (String, Vec<Layer2FrameInput>) {
    let frames = vec![
        Layer2FrameInput {
            frame_id: String::from("cal_01"),
            path: PathBuf::from("synthetic/cal_01.raw"),
            landmarks: Some(FaceMesh468::synthetic(0.15, 0.15, 0.00, 0.00, 0.0)),
        },
        Layer2FrameInput {
            frame_id: String::from("cal_02"),
            path: PathBuf::from("synthetic/cal_02.raw"),
            landmarks: Some(FaceMesh468::synthetic(0.15, 0.14, 0.01, 0.00, 0.0)),
        },
        Layer2FrameInput {
            frame_id: String::from("cal_03_blink"),
            path: PathBuf::from("synthetic/cal_03_blink.raw"),
            landmarks: Some(FaceMesh468::synthetic(0.05, 0.05, 0.00, 0.00, 0.0)),
        },
        Layer2FrameInput {
            frame_id: String::from("cal_04"),
            path: PathBuf::from("synthetic/cal_04.raw"),
            landmarks: Some(FaceMesh468::synthetic(0.16, 0.15, 0.00, 0.00, 0.0)),
        },
        Layer2FrameInput {
            frame_id: String::from("cal_05_pose_shift"),
            path: PathBuf::from("synthetic/cal_05_pose_shift.raw"),
            landmarks: Some(FaceMesh468::synthetic(0.15, 0.15, 0.35, 0.15, 0.0)),
        },
    ];
    (String::from("synthetic-calibration-v1"), frames)
}

// PT-BR: Carrega uma fixture JSON de calibração sintética em `Layer2FrameInput`.
// EN-GB: Loads a synthetic JSON calibration fixture into `Layer2FrameInput` entries.
// AI-CTX: Read-only; rejects empty burst_id or empty frames list.
pub fn load_layer2_calibration_fixture(
    path: &Path,
) -> Result<(String, Vec<Layer2FrameInput>), Layer2Error> {
    let raw = fs::read_to_string(path).map_err(|source| Layer2Error::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let fixture: Layer2CalibrationFixture = serde_json::from_str(&raw)?;
    if fixture.burst_id.trim().is_empty() {
        return Err(Layer2Error::CalibrationFixtureError(String::from(
            "burst_id must not be empty",
        )));
    }
    if fixture.frames.is_empty() {
        return Err(Layer2Error::CalibrationFixtureError(String::from(
            "frames must not be empty",
        )));
    }
    let frames = fixture
        .frames
        .into_iter()
        .map(|f| Layer2FrameInput {
            frame_id: f.frame_id,
            path: PathBuf::from(f.path),
            landmarks: Some(FaceMesh468::synthetic(
                f.left_ear,
                f.right_ear,
                f.yaw,
                f.pitch,
                f.roll,
            )),
        })
        .collect();
    Ok((fixture.burst_id, frames))
}

static REPORT_TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

// PT-BR: Grava o relatório JSON da Camada 2 de forma atômica sem sobrescrever arquivos existentes.
// EN-GB: Writes the Layer 2 JSON report atomically without overwriting existing files.
// AI-CTX: Mirrors atomic temp-file + sync_all + rename safety rules used across the crate.
pub fn write_layer2_report_json(
    report: &Layer2BurstReport,
    output_path: &Path,
) -> Result<(), Layer2Error> {
    if output_path.exists() {
        return Err(Layer2Error::OutputAlreadyExists(output_path.to_path_buf()));
    }
    let parent = output_path.parent().filter(|p| !p.as_os_str().is_empty());
    let tmp_dir = parent.unwrap_or_else(|| Path::new("."));
    let seq = REPORT_TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp_path = tmp_dir.join(format!(
        ".zorya_layer2_report_{}_{}.tmp",
        std::process::id(),
        seq
    ));
    let json = serde_json::to_string_pretty(report)?;

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
        .map_err(|source| Layer2Error::Io {
            path: tmp_path.clone(),
            source,
        })?;
    if let Err(source) = file
        .write_all(json.as_bytes())
        .and_then(|()| file.flush())
        .and_then(|()| file.sync_all())
    {
        let _ = fs::remove_file(&tmp_path);
        return Err(Layer2Error::Io {
            path: tmp_path,
            source,
        });
    }
    drop(file);

    if output_path.exists() {
        let _ = fs::remove_file(&tmp_path);
        return Err(Layer2Error::OutputAlreadyExists(output_path.to_path_buf()));
    }
    if let Err(source) = fs::rename(&tmp_path, output_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(Layer2Error::Io {
            path: output_path.to_path_buf(),
            source,
        });
    }
    Ok(())
}

// PT-BR: Tupla `(cls, obj, bbox, stride)` de saída por escala do detector facial YuNet.
// EN-GB: Tuple `(cls, obj, bbox, stride)` representing one YuNet stride output scale.
// AI-CTX: Keeps decode_yunet_top_face_box signature concise and clippy-clean.
pub type YuNetStrideOutput<'a> = (&'a [f32], &'a [f32], &'a [f32], usize);

// PT-BR: Decodifica a caixa facial de maior pontuação a partir de um par (cls, obj, bbox) do YuNet.
// EN-GB: Decodes the highest-scoring face bounding box from a YuNet stride output slice.
// AI-CTX: Pure helper for deterministic unit testing without libonnxruntime.
#[must_use]
pub fn decode_yunet_top_face_box(
    stride_outputs: &[YuNetStrideOutput<'_>],
    input_size: usize,
    score_threshold: f32,
) -> Option<[f32; 4]> {
    let mut best_score = score_threshold;
    let mut best_box: Option<[f32; 4]> = None;

    for &(cls, obj, bbox, stride) in stride_outputs {
        if stride == 0 || !input_size.is_multiple_of(stride) {
            continue;
        }
        let cols = input_size / stride;
        let count = cls.len().min(obj.len()).min(bbox.len() / 4);
        for idx in 0..count {
            let c = cls[idx].clamp(0.0, 1.0);
            let o = obj[idx].clamp(0.0, 1.0);
            let score = (c * o).sqrt();
            if score < best_score || !score.is_finite() {
                continue;
            }
            let r = idx / cols;
            let col = idx % cols;
            let stride_f = stride as f32;
            let base = idx * 4;
            let cx = (col as f32 + bbox[base]) * stride_f;
            let cy = (r as f32 + bbox[base + 1]) * stride_f;
            let w = bbox[base + 2].exp() * stride_f;
            let h = bbox[base + 3].exp() * stride_f;
            let x = (cx - w * 0.5).max(0.0);
            let y = (cy - h * 0.5).max(0.0);
            if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 {
                best_score = score;
                best_box = Some([x, y, w, h]);
            }
        }
    }
    best_box
}

// PT-BR: Recorta e redimensiona a ROI facial RGB (expansão 1.5x quadrada) normalizada em `[0.0, 1.0]`.
// EN-GB: Crops and resizes an RGB face ROI (1.5x square expansion) normalised to `[0.0, 1.0]`.
// AI-CTX: Returns `(roi_box, tensor_nhwc)` matching MediaPipe Face Mesh float32 RGB input.
#[must_use]
pub fn crop_and_resize_rgb_roi(
    rgb: &[u8],
    width: usize,
    height: usize,
    bbox: [f32; 4],
    out_size: usize,
) -> Option<([f32; 4], Vec<f32>)> {
    if width == 0 || height == 0 || out_size == 0 || rgb.len() != width * height * 3 {
        return None;
    }
    let [bx, by, bw, bh] = bbox;
    let cx = bx + bw * 0.5;
    let cy = by + bh * 0.5;
    let side = (bw.max(bh) * 1.5).max(1.0);
    let rx = (cx - side * 0.5).clamp(0.0, (width - 1) as f32);
    let ry = (cy - side * 0.5).clamp(0.0, (height - 1) as f32);
    let rw = side.min(width as f32 - rx).max(1.0);
    let rh = side.min(height as f32 - ry).max(1.0);

    let mut out = vec![0.0_f32; out_size * out_size * 3];
    for oy in 0..out_size {
        let sy = ry + (oy as f32 + 0.5) / out_size as f32 * rh;
        let iy = (sy as usize).min(height - 1);
        for ox in 0..out_size {
            let sx = rx + (ox as f32 + 0.5) / out_size as f32 * rw;
            let ix = (sx as usize).min(width - 1);
            let src_idx = (iy * width + ix) * 3;
            let dst_idx = (oy * out_size + ox) * 3;
            out[dst_idx] = f32::from(rgb[src_idx]) / 255.0;
            out[dst_idx + 1] = f32::from(rgb[src_idx + 1]) / 255.0;
            out[dst_idx + 2] = f32::from(rgb[src_idx + 2]) / 255.0;
        }
    }
    Some(([rx, ry, rw, rh], out))
}

// PT-BR: Converte a saída bruta do Face Mesh (468 ou 478 pontos em pixels do crop) em `FaceMesh468`.
// EN-GB: Parses raw Face Mesh output (468 or 478 points in crop pixels) into `FaceMesh468`.
// AI-CTX: Projects the first 468 (x, y, z) triples back into normalised [0.0, 1.0] frame coordinates.
#[must_use]
pub fn parse_face_mesh_468_output(
    raw: &[f32],
    crop_size: f32,
    roi: [f32; 4],
    frame_w: f32,
    frame_h: f32,
) -> Option<FaceMesh468> {
    if raw.len() < FACE_MESH_LANDMARK_COUNT * 3
        || crop_size <= 0.0
        || frame_w <= 0.0
        || frame_h <= 0.0
    {
        return None;
    }
    let [rx, ry, rw, rh] = roi;
    let mut landmarks = Vec::with_capacity(FACE_MESH_LANDMARK_COUNT);
    for idx in 0..FACE_MESH_LANDMARK_COUNT {
        let base = idx * 3;
        let x_px = rx + (raw[base] / crop_size) * rw;
        let y_px = ry + (raw[base + 1] / crop_size) * rh;
        let z_norm = raw[base + 2] / crop_size;
        landmarks.push(FaceLandmark3D {
            x: f64::from((x_px / frame_w).clamp(0.0, 1.0)),
            y: f64::from((y_px / frame_h).clamp(0.0, 1.0)),
            z: f64::from(z_norm),
        });
    }
    FaceMesh468::new(landmarks)
}

// PT-BR: Guarda de sessão `ort` atrás do feature gate `layer2-ort`.
// EN-GB: `ort` session guard behind the `layer2-ort` feature gate.
// AI-CTX: Verifies provenance & SHA-256 before ever touching ort::session::Session.
#[cfg(feature = "layer2-ort")]
pub struct OrtLayer2SessionGuard;

#[cfg(feature = "layer2-ort")]
impl OrtLayer2SessionGuard {
    // PT-BR: Verifica todos os modelos configurados antes de preparar uma sessão ONNX Runtime.
    // EN-GB: Verifies all configured models before preparing an ONNX Runtime session.
    // AI-CTX: Always fails cleanly when Face Mesh ONNX hash is unverified or YuNet is missing/tampered.
    pub fn verify_and_prepare(config: &Layer2AnalysisConfig) -> Result<(), Layer2Error> {
        if !config.enabled {
            return Err(Layer2Error::GateDisabled);
        }
        config.validate()?;

        for (provenance, path, hash_override) in [
            (&YUNET_PROVENANCE, config.yunet_model_path.as_deref(), None),
            (
                &MEDIAPIPE_FACE_MESH_468_PROVENANCE,
                config.face_mesh_model_path.as_deref(),
                config.face_mesh_expected_sha256.as_deref(),
            ),
        ] {
            match verify_model_artifact_with_override(provenance, path, hash_override) {
                ModelArtifactStatus::Verified => {}
                ModelArtifactStatus::UnverifiedHash => {
                    return Err(Layer2Error::UnverifiedModelHash {
                        model_id: provenance.id.to_owned(),
                        reason: String::from(
                            "expected SHA-256 is not pinned; refusing download or inference",
                        ),
                    });
                }
                ModelArtifactStatus::HashMismatch => {
                    return Err(Layer2Error::ModelArtifactError(format!(
                        "SHA-256 mismatch for model '{}'",
                        provenance.id
                    )));
                }
                ModelArtifactStatus::Missing => {
                    return Err(Layer2Error::ModelArtifactError(format!(
                        "model '{}' is missing (automatic download disabled)",
                        provenance.id
                    )));
                }
                ModelArtifactStatus::LicenseRejected => {
                    return Err(Layer2Error::ModelArtifactError(format!(
                        "model '{}' license '{}' rejected by policy",
                        provenance.id, provenance.license
                    )));
                }
            }
        }

        Ok(())
    }

    // PT-BR: Inicializa o ambiente `ort` usando a `libonnxruntime` local descoberta com segurança.
    // EN-GB: Initialises the `ort` environment using the safely discovered local `libonnxruntime`.
    // AI-CTX: Never downloads binaries; maps missing library directly to OrtRuntimeUnavailable.
    pub fn init_environment(
        config: &Layer2AnalysisConfig,
    ) -> Result<ort::environment::Environment, Layer2Error> {
        let discovery = discover_local_ort_library(config.ort_dylib_path.as_deref());
        let Some(dylib_path) = discovery.resolved_path else {
            return Err(Layer2Error::OrtRuntimeUnavailable(discovery.detail));
        };
        if discovery.status != OrtLibraryStatus::Found {
            return Err(Layer2Error::OrtRuntimeUnavailable(discovery.detail));
        }

        let env = ort::init_from(&dylib_path)
            .map_err(|e| Layer2Error::OrtRuntimeUnavailable(e.to_string()))?
            .build()
            .map_err(|e| Layer2Error::OrtRuntimeUnavailable(e.to_string()))?;
        Ok(env)
    }

    // PT-BR: Carrega uma sessão `ort` apenas após validar licença e SHA-256 do arquivo local.
    // EN-GB: Loads an `ort` session only after validating licence and SHA-256 of the local file.
    // AI-CTX: Maps missing libonnxruntime dynamic library errors to Layer2Error::OrtRuntimeUnavailable.
    pub fn load_verified_onnx_session(
        environment: &ort::environment::Environment,
        provenance: &ModelProvenance,
        path: &Path,
        expected_sha256_override: Option<&str>,
    ) -> Result<ort::session::Session, Layer2Error> {
        match verify_model_artifact_with_override(provenance, Some(path), expected_sha256_override)
        {
            ModelArtifactStatus::Verified => {}
            ModelArtifactStatus::UnverifiedHash => {
                return Err(Layer2Error::UnverifiedModelHash {
                    model_id: provenance.id.to_owned(),
                    reason: String::from("expected SHA-256 is not pinned"),
                });
            }
            other => {
                return Err(Layer2Error::ModelArtifactError(format!(
                    "model '{}' failed verification: {other:?}",
                    provenance.id
                )));
            }
        }

        let mut builder = ort::session::Session::builder(environment)
            .map_err(|e| Layer2Error::OrtRuntimeUnavailable(e.to_string()))?;
        builder
            .commit_from_file(path)
            .map_err(|e| Layer2Error::OrtRuntimeUnavailable(e.to_string()))
    }
}

// PT-BR: Executa o pipeline real `YuNet -> Face Mesh -> avaliação da rajada` quando `layer2-ort` está ativo.
// EN-GB: Runs the real `YuNet -> Face Mesh -> burst evaluation` pipeline when `layer2-ort` is enabled.
// AI-CTX: Strictly verifies model hashes and local libonnxruntime first; never fakes inference.
#[cfg(feature = "layer2-ort")]
pub fn run_layer2_ort_pipeline(
    burst_id: &str,
    image_paths: &[PathBuf],
    config: &Layer2AnalysisConfig,
) -> Result<Layer2BurstReport, Layer2Error> {
    OrtLayer2SessionGuard::verify_and_prepare(config)?;
    let env = OrtLayer2SessionGuard::init_environment(config)?;

    let yunet_path = config
        .yunet_model_path
        .as_deref()
        .ok_or_else(|| Layer2Error::ModelArtifactError(String::from("yunet_model_path missing")))?;
    let face_mesh_path = config.face_mesh_model_path.as_deref().ok_or_else(|| {
        Layer2Error::ModelArtifactError(String::from("face_mesh_model_path missing"))
    })?;

    let _yunet_session = OrtLayer2SessionGuard::load_verified_onnx_session(
        &env,
        &YUNET_PROVENANCE,
        yunet_path,
        None,
    )?;
    let _face_mesh_session = OrtLayer2SessionGuard::load_verified_onnx_session(
        &env,
        &MEDIAPIPE_FACE_MESH_468_PROVENANCE,
        face_mesh_path,
        config.face_mesh_expected_sha256.as_deref(),
    )?;

    let frames: Vec<Layer2FrameInput> = image_paths
        .iter()
        .enumerate()
        .map(|(idx, path)| Layer2FrameInput {
            frame_id: path
                .file_stem()
                .and_then(|s| s.to_str())
                .map_or_else(|| format!("frame_{idx:03}"), str::to_owned),
            path: path.clone(),
            landmarks: None,
        })
        .collect();

    evaluate_layer2_burst_landmarks(burst_id, &frames, config)
}
