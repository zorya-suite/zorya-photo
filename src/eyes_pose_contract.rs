//! Typed interfaces and deterministic stubs for face, eye, and head pose contracts.
//!
//! This module defines boundary-validated traits and DTOs without loading ML weights,
//! reading client photos, or accessing real catalogs.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::eyes::EyeState;

/// Schema version for the face, eye, and pose contract payload.
pub const EYES_POSE_CONTRACT_VERSION: &str = "0.1.0";

/// Errors returned by contract validation or stub/provider implementations.
#[derive(Debug, Error, Clone, PartialEq)]
pub enum ContractError {
    #[error("frame_id must not be empty")]
    EmptyFrameId,
    #[error("frame dimensions must be positive (got {width}x{height})")]
    InvalidDimensions { width: u32, height: u32 },
    #[error("face_id must not be empty")]
    InvalidFaceId,
    #[error("normalized bounding box out of bounds: x={x}, y={y}, width={width}, height={height}")]
    InvalidNormalizedBox {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    },
    #[error("confidence must be finite and within [0.0, 1.0] (got {value})")]
    InvalidConfidence { value: f32 },
    #[error("angle {name} must be finite and within [-180.0, 180.0] degrees (got {degrees})")]
    InvalidAngle { name: &'static str, degrees: f32 },
    #[error("eye aspect ratio must be finite and within [0.0, 2.0] (got {value})")]
    InvalidAspectRatio { value: f32 },
    #[error("component '{component}' is disabled by default")]
    DisabledByDefault { component: &'static str },
}

/// Metadata-only reference to an image frame (no raw pixels or client paths required).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameRef {
    pub frame_id: String,
    pub width: u32,
    pub height: u32,
}

impl FrameRef {
    /// Validates that the frame reference has a non-empty identifier and positive dimensions.
    pub fn validate(&self) -> Result<(), ContractError> {
        if self.frame_id.trim().is_empty() {
            return Err(ContractError::EmptyFrameId);
        }
        if self.width == 0 || self.height == 0 {
            return Err(ContractError::InvalidDimensions {
                width: self.width,
                height: self.height,
            });
        }
        Ok(())
    }
}

/// Normalized bounding box in `[0.0, 1.0]` image coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NormalizedBox {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl NormalizedBox {
    /// Validates that all coordinates are finite and contained within `[0.0, 1.0]`.
    pub fn validate(&self) -> Result<(), ContractError> {
        let valid = self.x.is_finite()
            && self.y.is_finite()
            && self.width.is_finite()
            && self.height.is_finite()
            && self.x >= 0.0
            && self.y >= 0.0
            && self.width > 0.0
            && self.height > 0.0
            && (self.x + self.width) <= 1.0
            && (self.y + self.height) <= 1.0;
        if !valid {
            return Err(ContractError::InvalidNormalizedBox {
                x: self.x,
                y: self.y,
                width: self.width,
                height: self.height,
            });
        }
        Ok(())
    }
}

/// Detected face contract entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FaceDetection {
    pub face_id: String,
    pub bbox: NormalizedBox,
    pub confidence: f32,
}

impl FaceDetection {
    /// Validates face identifier, bounding box, and confidence score.
    pub fn validate(&self) -> Result<(), ContractError> {
        if self.face_id.trim().is_empty() {
            return Err(ContractError::InvalidFaceId);
        }
        self.bbox.validate()?;
        validate_confidence(self.confidence)?;
        Ok(())
    }
}

/// Eye openness and state contract entry for a detected face.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EyeMetrics {
    pub face_id: String,
    pub left_ear: f32,
    pub right_ear: f32,
    pub state: EyeState,
    pub confidence: f32,
}

impl EyeMetrics {
    /// Validates face identifier, eye aspect ratios, and confidence score.
    pub fn validate(&self) -> Result<(), ContractError> {
        if self.face_id.trim().is_empty() {
            return Err(ContractError::InvalidFaceId);
        }
        validate_aspect_ratio(self.left_ear)?;
        validate_aspect_ratio(self.right_ear)?;
        validate_confidence(self.confidence)?;
        Ok(())
    }
}

/// Head pose estimation contract entry in degrees for a detected face.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeadPose {
    pub face_id: String,
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub roll_deg: f32,
    pub confidence: f32,
}

impl HeadPose {
    /// Validates face identifier, Euler angles, and confidence score.
    pub fn validate(&self) -> Result<(), ContractError> {
        if self.face_id.trim().is_empty() {
            return Err(ContractError::InvalidFaceId);
        }
        validate_angle("yaw_deg", self.yaw_deg)?;
        validate_angle("pitch_deg", self.pitch_deg)?;
        validate_angle("roll_deg", self.roll_deg)?;
        validate_confidence(self.confidence)?;
        Ok(())
    }
}

/// Consolidated contract output for a single frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FaceEyePoseSummary {
    pub contract_version: String,
    pub frame_id: String,
    pub faces: Vec<FaceDetection>,
    pub eyes: Vec<EyeMetrics>,
    pub poses: Vec<HeadPose>,
    pub is_stub: bool,
}

/// Trait interface for face detection backends.
pub trait FaceDetector {
    fn detect_faces(&self, frame: &FrameRef) -> Result<Vec<FaceDetection>, ContractError>;
}

/// Trait interface for eye state / EAR analysis backends.
pub trait EyeStateAnalyzer {
    fn analyze_eyes(
        &self,
        frame: &FrameRef,
        faces: &[FaceDetection],
    ) -> Result<Vec<EyeMetrics>, ContractError>;
}

/// Trait interface for head pose estimation backends.
pub trait PoseEstimator {
    fn estimate_pose(
        &self,
        frame: &FrameRef,
        faces: &[FaceDetection],
    ) -> Result<Vec<HeadPose>, ContractError>;
}

/// Deterministic stub face detector for contract testing without ML models.
#[derive(Debug, Clone, Default)]
pub struct StubFaceDetector {
    fixture_faces: Vec<FaceDetection>,
}

impl StubFaceDetector {
    /// Creates a stub detector returning no faces.
    pub fn empty() -> Self {
        Self {
            fixture_faces: Vec::new(),
        }
    }

    /// Creates a stub detector returning validated synthetic fixture faces.
    pub fn with_fixtures(faces: Vec<FaceDetection>) -> Result<Self, ContractError> {
        for face in &faces {
            face.validate()?;
        }
        Ok(Self {
            fixture_faces: faces,
        })
    }
}

impl FaceDetector for StubFaceDetector {
    fn detect_faces(&self, frame: &FrameRef) -> Result<Vec<FaceDetection>, ContractError> {
        frame.validate()?;
        Ok(self.fixture_faces.clone())
    }
}

/// Deterministic stub eye analyzer returning `EyeState::Unknown` for each detected face.
#[derive(Debug, Clone, Copy, Default)]
pub struct StubEyeStateAnalyzer;

impl EyeStateAnalyzer for StubEyeStateAnalyzer {
    fn analyze_eyes(
        &self,
        frame: &FrameRef,
        faces: &[FaceDetection],
    ) -> Result<Vec<EyeMetrics>, ContractError> {
        frame.validate()?;
        let mut results = Vec::with_capacity(faces.len());
        for face in faces {
            face.validate()?;
            results.push(EyeMetrics {
                face_id: face.face_id.clone(),
                left_ear: 0.0,
                right_ear: 0.0,
                state: EyeState::Unknown,
                confidence: 0.0,
            });
        }
        Ok(results)
    }
}

/// Deterministic stub pose estimator returning neutral angles with zero confidence.
#[derive(Debug, Clone, Copy, Default)]
pub struct StubPoseEstimator;

impl PoseEstimator for StubPoseEstimator {
    fn estimate_pose(
        &self,
        frame: &FrameRef,
        faces: &[FaceDetection],
    ) -> Result<Vec<HeadPose>, ContractError> {
        frame.validate()?;
        let mut results = Vec::with_capacity(faces.len());
        for face in faces {
            face.validate()?;
            results.push(HeadPose {
                face_id: face.face_id.clone(),
                yaw_deg: 0.0,
                pitch_deg: 0.0,
                roll_deg: 0.0,
                confidence: 0.0,
            });
        }
        Ok(results)
    }
}

/// Runs the face, eye, and pose contracts in sequence with boundary validation on all outputs.
pub fn run_eyes_pose_contract(
    frame: &FrameRef,
    face_detector: &dyn FaceDetector,
    eye_analyzer: &dyn EyeStateAnalyzer,
    pose_estimator: &dyn PoseEstimator,
    is_stub: bool,
) -> Result<FaceEyePoseSummary, ContractError> {
    frame.validate()?;

    let faces = face_detector.detect_faces(frame)?;
    for face in &faces {
        face.validate()?;
    }

    let eyes = eye_analyzer.analyze_eyes(frame, &faces)?;
    for eye in &eyes {
        eye.validate()?;
    }

    let poses = pose_estimator.estimate_pose(frame, &faces)?;
    for pose in &poses {
        pose.validate()?;
    }

    Ok(FaceEyePoseSummary {
        contract_version: EYES_POSE_CONTRACT_VERSION.to_string(),
        frame_id: frame.frame_id.clone(),
        faces,
        eyes,
        poses,
        is_stub,
    })
}

fn validate_confidence(value: f32) -> Result<(), ContractError> {
    if !value.is_finite() || !(0.0..=1.0).contains(&value) {
        return Err(ContractError::InvalidConfidence { value });
    }
    Ok(())
}

fn validate_angle(name: &'static str, degrees: f32) -> Result<(), ContractError> {
    if !degrees.is_finite() || !(-180.0..=180.0).contains(&degrees) {
        return Err(ContractError::InvalidAngle { name, degrees });
    }
    Ok(())
}

fn validate_aspect_ratio(value: f32) -> Result<(), ContractError> {
    if !value.is_finite() || !(0.0..=2.0).contains(&value) {
        return Err(ContractError::InvalidAspectRatio { value });
    }
    Ok(())
}
