// PT-BR: Testes de integração herméticos (zero rede, zero segredos reais) do contrato plugável de IA.
// EN-GB: Hermetic integration tests (zero network, zero real secrets) for the pluggable AI contract.
// AI-CTX: Verifies default-off gate, fail-closed auth, egress guard, and canary secret redaction.

#[cfg(feature = "ai-provider")]
use zorya_photo::BatchEgressAuthorization;
use zorya_photo::{
    dispatch_text_request, is_ai_provider_feature_enabled, AiProviderConfig, AiProviderError,
    AiTextProvider, ContentClassification, ProviderMode, ResolvedAuth, SyntheticTextRequest,
    SyntheticTextResponse,
};

const CANARY_SECRET: &str = "ZORYA_INTEGRATION_CANARY_9999_DO_NOT_LEAK";

struct MockProvider {
    leak_canary_in_error: bool,
}

impl AiTextProvider for MockProvider {
    fn provider_id(&self) -> &str {
        "mock-integration-provider"
    }

    fn complete(
        &self,
        request: &SyntheticTextRequest,
        resolved_auth: &ResolvedAuth,
    ) -> Result<SyntheticTextResponse, AiProviderError> {
        let auth_debug = format!("{resolved_auth:?}");
        assert!(
            !auth_debug.contains(CANARY_SECRET),
            "ResolvedAuth Debug must never leak secret"
        );
        assert_eq!(resolved_auth.as_redacted_label(), "[REDACTED]");

        if self.leak_canary_in_error {
            return Err(AiProviderError::ProviderFailure(format!(
                "mock upstream error mentioning {CANARY_SECRET}"
            )));
        }

        Ok(SyntheticTextResponse {
            provider_id: self.provider_id().to_string(),
            model_id: String::from("synthetic/test-model"),
            output_text: format!("synthetic-ok:{}", request.request_id),
            synthetic_only: true,
        })
    }
}

fn sample_request(class: ContentClassification, batch_id: Option<&str>) -> SyntheticTextRequest {
    SyntheticTextRequest {
        request_id: String::from("req-001"),
        prompt: String::from("synthetic placeholder text"),
        max_tokens: 32,
        content_class: class,
        batch_id: batch_id.map(String::from),
    }
}

fn remote_cfg(records_inputs_outputs: bool) -> AiProviderConfig {
    AiProviderConfig {
        enabled: true,
        mode: ProviderMode::OpenAiCompatibleRemote,
        endpoint_url: String::from("https://api.example.invalid/v1"),
        model_id: String::from("synthetic/model-v1"),
        api_key_env_var: Some(String::from("ZORYA_BYOK_TEST_VAR")),
        records_inputs_outputs,
    }
}

#[test]
fn runtime_opt_in_is_off_by_default() {
    let cfg = AiProviderConfig::default();
    assert!(!cfg.enabled);
    let provider = MockProvider {
        leak_canary_in_error: false,
    };
    let req = sample_request(ContentClassification::Synthetic, None);
    let err = dispatch_text_request(&cfg, &provider, &req, None, |_| None).unwrap_err();
    assert_eq!(err, AiProviderError::RuntimeDisabled);
}

#[cfg(not(feature = "ai-provider"))]
#[test]
fn feature_gate_is_off_by_default() {
    assert!(!is_ai_provider_feature_enabled());
    let cfg = remote_cfg(true);
    let provider = MockProvider {
        leak_canary_in_error: false,
    };
    let req = sample_request(ContentClassification::Synthetic, None);
    let err = dispatch_text_request(&cfg, &provider, &req, None, |_| {
        Some(String::from(CANARY_SECRET))
    })
    .unwrap_err();
    assert_eq!(err, AiProviderError::FeatureGateDisabled);
}

#[cfg(feature = "ai-provider")]
#[test]
fn missing_auth_and_invalid_config_fail_closed() {
    assert!(is_ai_provider_feature_enabled());
    let provider = MockProvider {
        leak_canary_in_error: false,
    };
    let req = sample_request(ContentClassification::Synthetic, None);

    // Missing env var fails closed.
    let cfg = remote_cfg(false);
    let err = dispatch_text_request(&cfg, &provider, &req, None, |_| None).unwrap_err();
    assert_eq!(
        err,
        AiProviderError::MissingAuth {
            env_var_name: String::from("ZORYA_BYOK_TEST_VAR")
        }
    );

    // Non-HTTPS remote endpoint fails closed.
    let mut http_cfg = remote_cfg(false);
    http_cfg.endpoint_url = String::from("http://api.example.invalid/v1");
    let err = dispatch_text_request(&http_cfg, &provider, &req, None, |_| {
        Some(String::from(CANARY_SECRET))
    })
    .unwrap_err();
    assert!(matches!(err, AiProviderError::InvalidConfig(_)));

    // Local loopback with synthetic request succeeds with zero network calls.
    let local_cfg = AiProviderConfig {
        enabled: true,
        mode: ProviderMode::LocalLoopback,
        endpoint_url: String::from("http://127.0.0.1:11434/v1"),
        model_id: String::from("local/synthetic-model"),
        api_key_env_var: None,
        records_inputs_outputs: false,
    };
    let resp = dispatch_text_request(&local_cfg, &provider, &req, None, |_| None)
        .expect("local loopback mock should succeed");
    assert_eq!(resp.output_text, "synthetic-ok:req-001");
}

#[cfg(feature = "ai-provider")]
#[test]
fn photo_and_client_data_egress_denied_without_exact_per_batch_authz() {
    let provider = MockProvider {
        leak_canary_in_error: false,
    };
    let cfg = remote_cfg(false);

    for class in [
        ContentClassification::ClientPhoto,
        ContentClassification::ExifGpsMetadata,
        ContentClassification::PersonalData,
        ContentClassification::SensitiveWorkData,
    ] {
        let req = sample_request(class, Some("batch-alpha"));
        let err = dispatch_text_request(&cfg, &provider, &req, None, |_| {
            Some(String::from(CANARY_SECRET))
        })
        .unwrap_err();
        assert!(matches!(err, AiProviderError::EgressDenied { .. }));
    }

    // Exact per-batch authorization succeeds on non-recording endpoint, but fails on recording endpoint.
    let authz = BatchEgressAuthorization {
        batch_id: String::from("batch-alpha"),
        explicit_operator_opt_in: true,
        allowed_content_classes: vec![ContentClassification::ExifGpsMetadata],
    };
    let req = sample_request(ContentClassification::ExifGpsMetadata, Some("batch-alpha"));
    let ok = dispatch_text_request(&cfg, &provider, &req, Some(&authz), |_| {
        Some(String::from(CANARY_SECRET))
    })
    .expect("exact per-batch authorization should permit non-recording remote call");
    assert!(ok.synthetic_only);

    let recording_cfg = remote_cfg(true);
    let err = dispatch_text_request(&recording_cfg, &provider, &req, Some(&authz), |_| {
        Some(String::from(CANARY_SECRET))
    })
    .unwrap_err();
    assert_eq!(
        err,
        AiProviderError::RecordingEndpointRestrictedContent(ContentClassification::ExifGpsMetadata)
    );
}

#[cfg(feature = "ai-provider")]
#[test]
fn canary_secret_never_leaks_in_display_or_debug() {
    let provider = MockProvider {
        leak_canary_in_error: true,
    };
    let req = sample_request(ContentClassification::Synthetic, None);

    // Provider error redaction.
    let cfg = remote_cfg(false);
    let err = dispatch_text_request(&cfg, &provider, &req, None, |_| {
        Some(String::from(CANARY_SECRET))
    })
    .unwrap_err();
    assert!(!format!("{err}").contains(CANARY_SECRET));
    assert!(!format!("{err:?}").contains(CANARY_SECRET));
    assert!(format!("{err}").contains("[REDACTED]"));

    // Query-string secret rejection does not echo canary.
    let mut query_cfg = remote_cfg(false);
    query_cfg.endpoint_url = format!("https://api.example.invalid/v1?api_key={CANARY_SECRET}");
    let err = dispatch_text_request(&query_cfg, &provider, &req, None, |_| None).unwrap_err();
    assert!(!format!("{err}").contains(CANARY_SECRET));
    assert!(!format!("{err:?}").contains(CANARY_SECRET));
}
