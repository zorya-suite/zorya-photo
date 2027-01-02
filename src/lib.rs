pub mod ai_provider;
pub mod burst_cull;
pub mod colab_offload;
pub mod csv_export;
pub mod delivery;
pub mod eyes;
pub mod eyes_pose_contract;
pub mod focus;
pub mod handoff;
pub mod lab_export;
pub mod layer2_face_pose;
pub mod lightroom_ai;
pub mod model;
pub mod perf_harness;
pub mod picks_export;
pub mod raw_meta;
pub mod retouch;
pub mod scanner;
pub mod selector;
pub mod viewer;

use std::path::Path;

pub use ai_provider::{
    check_egress_policy, dispatch_text_request, is_ai_provider_feature_enabled, is_loopback_host,
    redact_secret, resolve_chat_completions_url, validate_endpoint_url,
    validate_env_var_name as validate_ai_provider_env_var_name, AiProviderConfig, AiProviderError,
    AiTextProvider, BatchEgressAuthorization, ContentClassification, EnvSecretProvider,
    HttpTransportLimits, OpenAiCompatibleHttpProvider, ProviderMode, ResolvedAuth, SecretProvider,
    SyntheticTextRequest, SyntheticTextResponse, AI_PROVIDER_FEATURE_NAME,
    DEFAULT_CONNECT_TIMEOUT_MS, DEFAULT_MAX_INPUT_BYTES, DEFAULT_MAX_OUTPUT_BYTES,
    DEFAULT_READ_TIMEOUT_MS,
};
pub use burst_cull::{
    analyze_layer1_frames, compute_dhash_64, compute_edge_signature, compute_luma_histogram,
    compute_phash_64, downsample_luma_area, edge_cosine_similarity,
    execute_or_simulate_kept_copies, hamming_distance_u64, histogram_intersection,
    parse_timestamp_to_unix_ms, render_layer1_report_text, run_layer1_burst_cull,
    write_layer1_report_json, BurstCullError, BurstFrameDecision, BurstFrameDecisionStatus,
    BurstRejectionReason, CopyPlanEntry, CopyPlanStatus, FrameVisualFeatures, Layer1BurstConfig,
    Layer1BurstReport, Layer1FrameInput, MlGateStatus, NearDuplicateGroup, NeighborSimilarity,
    DEFAULT_BURST_MAX_GAP_MS, DEFAULT_MAX_DHASH_DISTANCE, DEFAULT_MAX_PHASH_DISTANCE,
    DEFAULT_MIN_EDGE_SIMILARITY, DEFAULT_MIN_HISTOGRAM_SIMILARITY,
};
pub use colab_offload::{
    dispatch_colab_job, evaluate_colab_consent, is_colab_offload_feature_enabled,
    validate_colab_config, validate_colab_control_csv, validate_colab_manifest,
    validate_safe_relative_path, ColabConsentRecord, ColabJobInputItem, ColabJobManifest,
    ColabJobReceipt, ColabOffloadConfig, ColabOffloadError, ColabReceiptStatus, ColabTaskKind,
    ColabWorker, DisabledColabWorker, DryRunColabWorker, COLAB_OFFLOAD_FEATURE_NAME,
    COLAB_OFFLOAD_SCHEMA_VERSION, DEFAULT_JOB_TIMEOUT_SECS, DEFAULT_MAX_BATCH_ITEMS,
    DEFAULT_MAX_PAYLOAD_BYTES,
};
pub use csv_export::{
    escape_csv_field, neutralize_csv_formula, render_selection_csv, write_selection_csv,
    CsvExportError, SELECTION_CSV_HEADER,
};
pub use delivery::{
    parse_selections_json, render_client_gallery_html, render_selections_json, run_delivery_export,
    strip_jpeg_metadata, validate_selections_manifest, verify_selection_item_checksum,
    DeliveryError, DeliveryExportItem, DeliveryItemStatus, DeliveryOptions, DeliveryReport,
    DeliverySelectionItem, MetadataStripError, SelectionsManifest, SelectionsValidationError,
    StrippedJpeg, DEFAULT_GALLERY_TITLE, SELECTIONS_SCHEMA_VERSION,
};
pub use handoff::{
    build_handoff_outputs, validate_and_build_handoff, validate_handoff_json,
    validate_handoff_manifest, HandoffOutput, HandoffRejectionEntry, HandoffRejectionReport,
    HandoffValidationError, HANDOFF_REJECTION_REPORT_VERSION,
};
pub use lab_export::{
    build_darktable_batch_contract, plan_lab_export_filename, run_lab_batch_export,
    validate_darktable_batch_contract, validate_darktable_policy, validate_lab_prefix,
    write_darktable_contract, write_lab_manifest, DarktableBatchContract,
    DarktableIntegrationPolicy, DarktableJobSpec, DarktableOutputFormat, LabBatchItem,
    LabBatchReport, LabExportError, LabExportMode, LabExportOptions, LabExportStatus,
    DARKTABLE_CONTRACT_SCHEMA_VERSION,
};
pub use layer2_face_pose::{
    built_in_synthetic_calibration_burst, compute_eyelid_openness, compute_median,
    compute_pose_shift_between_frames, crop_and_resize_rgb_roi, decode_yunet_top_face_box,
    discover_local_ort_library, discover_local_ort_library_with_env,
    evaluate_layer2_burst_landmarks, inspect_layer2_status, is_layer2_ort_compiled,
    is_valid_sha256_hex, load_layer2_calibration_fixture, parse_face_mesh_468_output,
    render_layer2_report_text, verify_model_artifact, verify_model_artifact_with_override,
    write_layer2_report_json, EyelidOpennessMetrics, FaceLandmark3D, FaceMesh468,
    Layer2AnalysisConfig, Layer2BurstReport, Layer2CalibrationFixture,
    Layer2CalibrationFrameFixture, Layer2Error, Layer2FrameDecision, Layer2FrameInput,
    Layer2FrameReport, Layer2RejectionReason, Layer2RuntimeStatus, Layer2StatusSummary,
    ModelArtifactStatus, ModelProvenance, ModelRole, ModelStatusEntry, OrtLibraryDiscovery,
    OrtLibrarySource, OrtLibraryStatus, RejectedModelPolicy, SourceArtifactProvenance,
    DEFAULT_MAX_NEIGHBOR_POSE_SHIFT, DEFAULT_MAX_RELATIVE_EAR_DROP, FACE_MESH_LANDMARK_COUNT,
    LEFT_EYE_EAR_INDICES, MEDIAPIPE_FACE_MESH_468_PROVENANCE,
    MEDIAPIPE_FACE_MESH_468_TFLITE_SOURCE, POSE_ANCHOR_INDICES, REJECTED_MODELS,
    RIGHT_EYE_EAR_INDICES, YUNET_PROVENANCE,
};
#[cfg(feature = "layer2-ort")]
pub use layer2_face_pose::{run_layer2_ort_pipeline, OrtLayer2SessionGuard};
pub use lightroom_ai::{
    build_lightroom_crs_xmp_packet, compute_photometric_stats, propose_develop_settings,
    render_lightroom_ai_report_text, run_lightroom_ai, validate_lightroom_crs_xmp_packet,
    write_lightroom_ai_report_json, LightroomAiConfig, LightroomAiError, LightroomAiItem,
    LightroomAiItemStatus, LightroomAiReport, LightroomDevelopSettings, PhotometricStats,
    LIGHTROOM_AI_VERSION,
};
pub use perf_harness::{
    parse_nvidia_smi_csv, parse_proc_self_status, render_perf_report_text, sample_process_memory,
    write_perf_report_json, BudgetStatus, LocalPerfHarness, MemorySample, NoopVramProbe,
    PerfBudget, PerfHarnessError, PerfHarnessReport, StaticVramProbe, TelemetryStage, VramProbe,
    VramSample, PERF_HARNESS_SCHEMA_VERSION,
};
pub use picks_export::{
    render_picks_list, try_render_picks_list, write_picks_list, PicksExportError,
};

#[cfg(feature = "ml-eyes")]
pub use eyes::TractEyeAnalyzer;
pub use eyes::{
    analyze_with_fallback, compute_eye_aspect_ratio, expected_yunet_output_shapes,
    preprocess_luma_to_yunet_nchw, sha256_hex, validate_eye_state_tag,
    validate_yunet_output_shapes, verify_file_sha256_hex, verify_sha256_hex, EyeAnalysisReport,
    EyeAnalyzer, EyeError, EyeLandmarkPoint, EyeObservation, EyeState, ManualEyeAnnotation,
    DEFAULT_EYE_AR_OPEN_THRESHOLD, YUNET_2023MAR_BYTES, YUNET_2023MAR_COMMIT,
    YUNET_2023MAR_FILENAME, YUNET_2023MAR_LICENSE, YUNET_2023MAR_SHA256, YUNET_2023MAR_URL,
    YUNET_DEFAULT_INPUT_SIZE,
};
pub use eyes_pose_contract::{
    run_eyes_pose_contract, ContractError, EyeMetrics, EyeStateAnalyzer, FaceDetection,
    FaceDetector, FaceEyePoseSummary, FrameRef, HeadPose, NormalizedBox, PoseEstimator,
    StubEyeStateAnalyzer, StubFaceDetector, StubPoseEstimator, EYES_POSE_CONTRACT_VERSION,
};
pub use focus::{
    compute_grayscale_focus_score, compute_jpeg_preview_focus_score, compute_region_focus_score,
    decode_jpeg_to_luma, FocusScore,
};
pub use model::{
    normalize_extension, BurstGroup, DuplicateGroup, EmbeddedJpegPreviewInfo, EvaluatedPhoto,
    FaceRegion, FavoritesSummary, PhotoCandidate, RejectionReason, SelectionCriteria,
    SelectionDecision, SelectionReport, SelectionXmpWriteSummary, SidecarWriteErrorEntry,
    XmpSummary, DEFAULT_ALLOWED_EXTENSIONS,
};
pub use raw_meta::{
    build_selection_xmp_packet, build_xmp_packet, escape_xml, extract_embedded_jpeg_preview,
    extract_embedded_xmp, extract_exif_datetime_original_from_jpeg,
    extract_raw_metadata_from_bytes, extract_raw_metadata_from_file,
    extract_raw_metadata_from_file_in_root, extract_sidecar_xmp_for_raw, find_sidecar_xmp_path,
    fnv1a_64, is_raw_extension, parse_mwg_face_regions, parse_xmp_summary,
    plan_preview_export_path, preview_export_filename, write_selection_sidecars,
    write_sidecar_xmp_atomic, write_sidecar_xmp_for_raw_atomic, EmbeddedJpegPreview, RawMetadata,
    SidecarXmpMetadata, XmpWriteError, MAX_RAW_META_BYTES, MAX_SIDECAR_XMP_BYTES, RAW_EXTENSIONS,
};
pub use retouch::{
    apply_retouch_to_rgb, compute_photo_metrics, decode_bmp_24, encode_bmp_24,
    evaluate_ai_suggestion_gate, load_single_photo_rgb, plan_skin_retouch_dry_run,
    render_retouch_report_text, request_ai_suggestion, run_single_photo_retouch,
    undo_retouch_output, validate_env_var_name, validate_local_endpoint_url, validate_vault_path,
    write_retouch_report_json, AiProviderKind, AiSuggestionGateConfig, AiSuggestionGateStatus,
    AiSuggestionGateSummary, BeforeAfterMetadata, CredentialSource, MetricsDelta,
    PhotoMetricsSnapshot, RetouchAdjustments, RetouchError, RetouchOptions, RetouchRecipe,
    RetouchReport, RetouchSafetyPolicy, RetouchSuggestion, RetouchSuggestionProvider,
    RetouchSuggestionRequest, RetouchUndoReport, RetouchUndoStep, RgbImage, SkinRetouchDryRunPlan,
    SkinRetouchParams, SkinRetouchPipelinePolicy, SkinRetouchStage, SkinRetouchStagePlan,
    SkinRetouchStageStatus, MAX_EXPOSURE_EV, MAX_SATURATION_DELTA, MAX_SHARPEN_AMOUNT,
    MAX_SKIN_SHINE_REDUCTION, MAX_SKIN_TEXTURE_PRESERVATION, MAX_SKIN_TONE_EVENNESS,
    MAX_TEMPERATURE_SHIFT, MAX_TINT_SHIFT, MIN_EXPOSURE_EV, MIN_SATURATION_DELTA,
    MIN_SHARPEN_AMOUNT, MIN_SKIN_SHINE_REDUCTION, MIN_SKIN_TEXTURE_PRESERVATION,
    MIN_SKIN_TONE_EVENNESS, MIN_TEMPERATURE_SHIFT, MIN_TINT_SHIFT, RETOUCH_RECIPE_SCHEMA_VERSION,
    RETOUCH_REPORT_SCHEMA_VERSION, RETOUCH_SKIN_DRY_RUN_SCHEMA_VERSION,
};
pub use scanner::{scan_directory, ScanError};
pub use selector::{
    apply_favorites, apply_sort, count_rejection_reasons, detect_burst_groups,
    detect_duplicate_groups, evaluate_candidate, evaluate_candidates, load_favorites_file,
    parse_favorites, FavoritesError, SortMode, BURST_TIMESTAMP_MAX_GAP_SECS,
};
pub use viewer::{
    escape_html, render_selection_html, render_selection_html_with_options, ViewerOptions,
    OFFLINE_HTML_CSP,
};

/// Scans `root` according to `criteria.recursive` and evaluates all discovered candidates.
pub fn scan_and_select(
    root: &Path,
    criteria: &SelectionCriteria,
) -> Result<SelectionReport, ScanError> {
    let candidates = scan_directory(root, criteria.recursive)?;
    Ok(evaluate_candidates(&candidates, criteria))
}
