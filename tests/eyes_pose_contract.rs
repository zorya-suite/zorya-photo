use zorya_photo::{
    run_eyes_pose_contract, ContractError, EyeMetrics, EyeState, FaceDetection, FaceEyePoseSummary,
    FrameRef, HeadPose, NormalizedBox, StubEyeStateAnalyzer, StubFaceDetector, StubPoseEstimator,
    EYES_POSE_CONTRACT_VERSION,
};

fn synthetic_frame() -> FrameRef {
    FrameRef {
        frame_id: "synth-frame-001".to_string(),
        width: 1920,
        height: 1280,
    }
}

fn synthetic_face(id: &str) -> FaceDetection {
    FaceDetection {
        face_id: id.to_string(),
        bbox: NormalizedBox {
            x: 0.25,
            y: 0.20,
            width: 0.30,
            height: 0.40,
        },
        confidence: 0.92,
    }
}

#[test]
fn empty_stubs_produce_valid_summary() {
    let frame = synthetic_frame();
    let detector = StubFaceDetector::empty();
    let eyes = StubEyeStateAnalyzer;
    let pose = StubPoseEstimator;

    let summary = run_eyes_pose_contract(&frame, &detector, &eyes, &pose, true)
        .expect("empty stub contract should succeed");

    assert_eq!(summary.contract_version, EYES_POSE_CONTRACT_VERSION);
    assert_eq!(summary.frame_id, "synth-frame-001");
    assert!(summary.is_stub);
    assert!(summary.faces.is_empty());
    assert!(summary.eyes.is_empty());
    assert!(summary.poses.is_empty());
}

#[test]
fn fixture_stubs_preserve_face_ids_and_return_neutral_defaults() {
    let frame = synthetic_frame();
    let detector =
        StubFaceDetector::with_fixtures(vec![synthetic_face("face-a"), synthetic_face("face-b")])
            .expect("synthetic fixtures should be valid");
    let eyes = StubEyeStateAnalyzer;
    let pose = StubPoseEstimator;

    let summary = run_eyes_pose_contract(&frame, &detector, &eyes, &pose, true)
        .expect("fixture stub contract should succeed");

    assert_eq!(summary.faces.len(), 2);
    assert_eq!(summary.eyes.len(), 2);
    assert_eq!(summary.poses.len(), 2);

    assert_eq!(summary.eyes[0].face_id, "face-a");
    assert_eq!(summary.eyes[0].state, EyeState::Unknown);
    assert_eq!(summary.eyes[0].confidence, 0.0);

    assert_eq!(summary.poses[1].face_id, "face-b");
    assert_eq!(summary.poses[1].yaw_deg, 0.0);
    assert_eq!(summary.poses[1].pitch_deg, 0.0);
    assert_eq!(summary.poses[1].roll_deg, 0.0);
    assert_eq!(summary.poses[1].confidence, 0.0);

    let json = serde_json::to_string(&summary).expect("serialize summary");
    let roundtrip: FaceEyePoseSummary = serde_json::from_str(&json).expect("deserialize summary");
    assert_eq!(roundtrip, summary);
}

#[test]
fn validation_rejects_invalid_inputs() {
    let bad_frame = FrameRef {
        frame_id: "   ".to_string(),
        width: 100,
        height: 100,
    };
    assert_eq!(bad_frame.validate(), Err(ContractError::EmptyFrameId));

    let zero_dim = FrameRef {
        frame_id: "synth-0".to_string(),
        width: 0,
        height: 100,
    };
    assert_eq!(
        zero_dim.validate(),
        Err(ContractError::InvalidDimensions {
            width: 0,
            height: 100
        })
    );

    let bad_box = NormalizedBox {
        x: 0.8,
        y: 0.1,
        width: 0.3,
        height: 0.2,
    };
    assert!(matches!(
        bad_box.validate(),
        Err(ContractError::InvalidNormalizedBox { .. })
    ));

    let bad_eye = EyeMetrics {
        face_id: "face-1".to_string(),
        left_ear: -0.1,
        right_ear: 0.3,
        state: EyeState::Open,
        confidence: 0.5,
    };
    assert!(matches!(
        bad_eye.validate(),
        Err(ContractError::InvalidAspectRatio { .. })
    ));

    let bad_pose = HeadPose {
        face_id: "face-1".to_string(),
        yaw_deg: 200.0,
        pitch_deg: 0.0,
        roll_deg: 0.0,
        confidence: 0.5,
    };
    assert!(matches!(
        bad_pose.validate(),
        Err(ContractError::InvalidAngle {
            name: "yaw_deg",
            ..
        })
    ));

    let bad_face = FaceDetection {
        face_id: "".to_string(),
        bbox: NormalizedBox {
            x: 0.1,
            y: 0.1,
            width: 0.2,
            height: 0.2,
        },
        confidence: 0.9,
    };
    assert_eq!(bad_face.validate(), Err(ContractError::InvalidFaceId));
}
