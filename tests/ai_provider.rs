// PT-BR: Testes de integração herméticos (apenas mock local em 127.0.0.1:0, zero rede externa,
// zero segredos reais) do contrato e provedor HTTP plugável de IA.
// EN-GB: Hermetic integration tests (local 127.0.0.1:0 mock only, zero external network,
// zero real secrets) for the pluggable AI contract and HTTP provider.
// AI-CTX: Covers default-off gate, fail-closed auth, HTTPS/loopback rules, redirect refusal,
// timeouts, input/output byte caps, HTTP 401/500 redaction, egress guard, and canary hygiene.

#[cfg(feature = "ai-provider")]
use std::io::{ErrorKind, Read, Write};
#[cfg(feature = "ai-provider")]
use std::net::TcpListener;
#[cfg(feature = "ai-provider")]
use std::sync::mpsc;
#[cfg(feature = "ai-provider")]
use std::thread;
#[cfg(feature = "ai-provider")]
use std::time::Duration;

use zorya_photo::{
    dispatch_text_request, is_ai_provider_feature_enabled, AiProviderConfig, AiProviderError,
    AiTextProvider, ContentClassification, OpenAiCompatibleHttpProvider, ProviderMode,
    ResolvedAuth, SyntheticTextRequest, SyntheticTextResponse,
};
#[cfg(feature = "ai-provider")]
use zorya_photo::{BatchEgressAuthorization, HttpTransportLimits, SecretProvider};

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

#[cfg(feature = "ai-provider")]
struct CapturedHttpRequest {
    raw: String,
}

#[cfg(feature = "ai-provider")]
fn read_http_request(stream: &mut std::net::TcpStream) -> String {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    let mut header_end: Option<usize> = None;
    let mut content_length: usize = 0;

    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if header_end.is_none() {
                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let end = pos + 4;
                        header_end = Some(end);
                        let headers_str = String::from_utf8_lossy(&buf[..end]);
                        for line in headers_str.lines() {
                            if let Some((k, v)) = line.split_once(':') {
                                if k.trim().eq_ignore_ascii_case("content-length") {
                                    content_length = v.trim().parse::<usize>().unwrap_or(0);
                                }
                            }
                        }
                    }
                }
                if let Some(end) = header_end {
                    if buf.len() >= end + content_length {
                        break;
                    }
                }
            }
            Err(_) => break,
        }
    }

    String::from_utf8_lossy(&buf).into_owned()
}

#[cfg(feature = "ai-provider")]
fn spawn_single_response_server(
    raw_http_response: String,
) -> (String, thread::JoinHandle<CapturedHttpRequest>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local mock listener");
    let addr = listener.local_addr().expect("listener local_addr");
    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept mock connection");
        let raw = read_http_request(&mut stream);
        let _ = stream.write_all(raw_http_response.as_bytes());
        let _ = stream.flush();
        CapturedHttpRequest { raw }
    });
    (format!("http://127.0.0.1:{}", addr.port()), handle)
}

#[cfg(feature = "ai-provider")]
struct StaticTestSecretProvider {
    expected_var: &'static str,
    secret: &'static str,
}

#[cfg(feature = "ai-provider")]
impl SecretProvider for StaticTestSecretProvider {
    fn get_secret(&self, env_var_name: &str) -> Option<String> {
        if env_var_name == self.expected_var {
            Some(String::from(self.secret))
        } else {
            None
        }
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

    let ctor_err = OpenAiCompatibleHttpProvider::new(cfg).unwrap_err();
    assert_eq!(ctor_err, AiProviderError::RuntimeDisabled);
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

    let ctor_err = OpenAiCompatibleHttpProvider::new(cfg).unwrap_err();
    assert_eq!(ctor_err, AiProviderError::FeatureGateDisabled);
}

#[cfg(feature = "ai-provider")]
#[test]
fn missing_auth_and_non_loopback_http_fail_closed_before_request() {
    assert!(is_ai_provider_feature_enabled());
    let req = sample_request(ContentClassification::Synthetic, None);

    // Non-blocking listener verifies zero TCP connections are attempted when auth is missing.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
    listener
        .set_nonblocking(true)
        .expect("set_nonblocking on listener");
    let port = listener.local_addr().expect("local_addr").port();

    let cfg = AiProviderConfig {
        enabled: true,
        mode: ProviderMode::OpenAiCompatibleRemote,
        endpoint_url: format!("http://127.0.0.1:{port}/v1"),
        model_id: String::from("synthetic/model-v1"),
        api_key_env_var: Some(String::from("ZORYA_BYOK_TEST_VAR")),
        records_inputs_outputs: false,
    };
    let provider = OpenAiCompatibleHttpProvider::new(cfg).expect("valid config");
    let err = provider
        .complete_with_authz(&req, None, |_| None)
        .unwrap_err();
    assert_eq!(
        err,
        AiProviderError::MissingAuth {
            env_var_name: String::from("ZORYA_BYOK_TEST_VAR")
        }
    );
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        ErrorKind::WouldBlock,
        "missing key must fail before opening any TCP connection"
    );

    // Non-HTTPS non-loopback endpoint fails closed with NonLoopbackHttp.
    let mut http_cfg = remote_cfg(false);
    http_cfg.endpoint_url = String::from("http://api.example.invalid/v1");
    let err = OpenAiCompatibleHttpProvider::new(http_cfg).unwrap_err();
    assert_eq!(err, AiProviderError::NonLoopbackHttp);

    // HTTPS remote config validates and resolves route cleanly without live TLS.
    let https_cfg = remote_cfg(true);
    let https_provider =
        OpenAiCompatibleHttpProvider::new(https_cfg).expect("https remote config must be accepted");
    assert_eq!(
        https_provider.resolved_completions_url(),
        "https://api.example.invalid/v1/chat/completions"
    );
}

#[cfg(feature = "ai-provider")]
#[test]
fn valid_mock_chat_completion_parses_for_remote_and_keyless_local() {
    let body = r#"{"id":"chatcmpl-mock","object":"chat.completion","model":"synthetic/model-v1","choices":[{"index":0,"message":{"role":"assistant","content":"synthetic completion ok"},"finish_reason":"stop"}]}"#;
    let raw_resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );

    // 1. Remote OpenAI-compatible mode with Bearer token via SecretProvider.
    let (base_url, handle) = spawn_single_response_server(raw_resp.clone());
    let cfg = AiProviderConfig {
        enabled: true,
        mode: ProviderMode::OpenAiCompatibleRemote,
        endpoint_url: format!("{base_url}/v1"),
        model_id: String::from("synthetic/model-v1"),
        api_key_env_var: Some(String::from("ZORYA_BYOK_TEST_VAR")),
        records_inputs_outputs: true,
    };
    let provider = OpenAiCompatibleHttpProvider::new(cfg).expect("construct remote provider");
    let secrets = StaticTestSecretProvider {
        expected_var: "ZORYA_BYOK_TEST_VAR",
        secret: CANARY_SECRET,
    };
    let req = sample_request(ContentClassification::Synthetic, None);
    let resp = provider
        .complete_with_secret_provider(&req, None, &secrets)
        .expect("valid mock completion should parse");

    assert_eq!(resp.provider_id, "openai-compatible-http");
    assert_eq!(resp.model_id, "synthetic/model-v1");
    assert_eq!(resp.output_text, "synthetic completion ok");
    assert!(resp.synthetic_only);

    let captured = handle.join().expect("server thread join");
    assert!(captured
        .raw
        .starts_with("POST /v1/chat/completions HTTP/1.1\r\n"));
    assert!(captured.raw.to_ascii_lowercase().contains(&format!(
        "authorization: bearer {}",
        CANARY_SECRET.to_ascii_lowercase()
    )));

    // 2. Local loopback mode keyless (no Authorization header sent).
    let (local_base_url, local_handle) = spawn_single_response_server(raw_resp);
    let local_cfg = AiProviderConfig {
        enabled: true,
        mode: ProviderMode::LocalLoopback,
        endpoint_url: local_base_url,
        model_id: String::from("local/synthetic-model"),
        api_key_env_var: None,
        records_inputs_outputs: false,
    };
    let local_provider =
        OpenAiCompatibleHttpProvider::new(local_cfg).expect("construct local provider");
    let local_resp = local_provider
        .complete_with_authz(&req, None, |_| None)
        .expect("keyless local loopback completion should succeed");
    assert_eq!(local_resp.provider_id, "local-loopback-http");
    assert_eq!(local_resp.output_text, "synthetic completion ok");

    let local_captured = local_handle.join().expect("local server thread join");
    assert!(!local_captured
        .raw
        .to_ascii_lowercase()
        .contains("authorization:"));
}

#[cfg(feature = "ai-provider")]
#[test]
fn redirect_3xx_is_refused_without_forwarding_credentials() {
    let target_listener = TcpListener::bind("127.0.0.1:0").expect("bind redirect target");
    target_listener
        .set_nonblocking(true)
        .expect("set_nonblocking on target");
    let target_port = target_listener.local_addr().expect("target addr").port();

    let redirect_resp = format!(
        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{target_port}/v1/chat/completions\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    let (base_url, handle) = spawn_single_response_server(redirect_resp);

    let cfg = AiProviderConfig {
        enabled: true,
        mode: ProviderMode::OpenAiCompatibleRemote,
        endpoint_url: format!("{base_url}/v1"),
        model_id: String::from("synthetic/model-v1"),
        api_key_env_var: Some(String::from("ZORYA_BYOK_TEST_VAR")),
        records_inputs_outputs: false,
    };
    let provider = OpenAiCompatibleHttpProvider::new(cfg).expect("construct provider");
    let req = sample_request(ContentClassification::Synthetic, None);

    let err = provider
        .complete_with_authz(&req, None, |_| Some(String::from(CANARY_SECRET)))
        .unwrap_err();
    assert_eq!(err, AiProviderError::RedirectRefused { status: 302 });
    assert!(!format!("{err}").contains(CANARY_SECRET));
    assert!(!format!("{err:?}").contains(CANARY_SECRET));

    let _ = handle.join().expect("redirect server join");
    assert_eq!(
        target_listener.accept().unwrap_err().kind(),
        ErrorKind::WouldBlock,
        "redirect target must never receive a forwarded request or credential"
    );
}

#[cfg(feature = "ai-provider")]
#[test]
fn http_401_and_500_errors_do_not_leak_canary() {
    for status in [401u16, 500u16] {
        let reason = if status == 401 {
            "Unauthorized"
        } else {
            "Internal Server Error"
        };
        let body = format!("upstream rejected token {CANARY_SECRET}");
        let raw_resp = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let (base_url, handle) = spawn_single_response_server(raw_resp);
        let cfg = AiProviderConfig {
            enabled: true,
            mode: ProviderMode::OpenAiCompatibleRemote,
            endpoint_url: format!("{base_url}/v1"),
            model_id: String::from("synthetic/model-v1"),
            api_key_env_var: Some(String::from("ZORYA_BYOK_TEST_VAR")),
            records_inputs_outputs: false,
        };
        let provider = OpenAiCompatibleHttpProvider::new(cfg).expect("construct provider");
        let req = sample_request(ContentClassification::Synthetic, None);

        let err = provider
            .complete_with_authz(&req, None, |_| Some(String::from(CANARY_SECRET)))
            .unwrap_err();
        assert!(matches!(err, AiProviderError::HttpStatus { status: s, .. } if s == status));
        let display = format!("{err}");
        let debug = format!("{err:?}");
        assert!(!display.contains(CANARY_SECRET));
        assert!(!debug.contains(CANARY_SECRET));
        assert!(display.contains("[REDACTED]"));

        let _ = handle.join().expect("server thread join");
    }
}

#[cfg(feature = "ai-provider")]
#[test]
fn input_over_cap_and_output_over_cap_are_refused() {
    // 1. Input over cap fails before any TCP connection.
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
    listener
        .set_nonblocking(true)
        .expect("set_nonblocking on listener");
    let port = listener.local_addr().expect("local_addr").port();

    let cfg = AiProviderConfig {
        enabled: true,
        mode: ProviderMode::LocalLoopback,
        endpoint_url: format!("http://127.0.0.1:{port}/v1"),
        model_id: String::from("local/synthetic-model"),
        api_key_env_var: None,
        records_inputs_outputs: false,
    };
    let limits = HttpTransportLimits {
        connect_timeout: Duration::from_secs(2),
        read_timeout: Duration::from_secs(2),
        max_input_bytes: 64,
        max_output_bytes: 64,
    };
    let provider = OpenAiCompatibleHttpProvider::with_limits(cfg, limits).expect("provider");
    let mut big_req = sample_request(ContentClassification::Synthetic, None);
    big_req.prompt = "A".repeat(256);

    let err = provider
        .complete_with_authz(&big_req, None, |_| None)
        .unwrap_err();
    assert!(matches!(
        err,
        AiProviderError::InputTooLarge { max_bytes: 64, .. }
    ));
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        ErrorKind::WouldBlock,
        "oversized input must fail before opening any TCP connection"
    );

    // 2. Output over cap without Content-Length (streaming EOF) is stopped by capped reader.
    let oversized_body = format!(
        r#"{{"choices":[{{"message":{{"content":"{}"}}}}]}}"#,
        "B".repeat(256)
    );
    let raw_resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{oversized_body}"
    );
    let (base_url, handle) = spawn_single_response_server(raw_resp);
    let out_cfg = AiProviderConfig {
        enabled: true,
        mode: ProviderMode::LocalLoopback,
        endpoint_url: format!("{base_url}/v1"),
        model_id: String::from("local/synthetic-model"),
        api_key_env_var: None,
        records_inputs_outputs: false,
    };
    let out_limits = HttpTransportLimits {
        connect_timeout: Duration::from_secs(2),
        read_timeout: Duration::from_secs(2),
        max_input_bytes: 4096,
        max_output_bytes: 64,
    };
    let out_provider =
        OpenAiCompatibleHttpProvider::with_limits(out_cfg, out_limits).expect("out provider");
    let small_req = sample_request(ContentClassification::Synthetic, None);
    let err = out_provider
        .complete_with_authz(&small_req, None, |_| None)
        .unwrap_err();
    assert_eq!(err, AiProviderError::OutputTooLarge { max_bytes: 64 });
    let _ = handle.join().expect("server thread join");
}

#[cfg(feature = "ai-provider")]
#[test]
fn timeout_returns_clear_typed_error() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind timeout listener");
    let port = listener.local_addr().expect("local_addr").port();
    let (done_tx, done_rx) = mpsc::channel::<()>();

    let handle = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("accept timeout connection");
        let _ = read_http_request(&mut stream);
        // Hold the socket open without responding until the client times out.
        let _ = done_rx.recv_timeout(Duration::from_secs(3));
    });

    let cfg = AiProviderConfig {
        enabled: true,
        mode: ProviderMode::LocalLoopback,
        endpoint_url: format!("http://127.0.0.1:{port}/v1"),
        model_id: String::from("local/synthetic-model"),
        api_key_env_var: None,
        records_inputs_outputs: false,
    };
    let limits = HttpTransportLimits {
        connect_timeout: Duration::from_millis(500),
        read_timeout: Duration::from_millis(150),
        max_input_bytes: 4096,
        max_output_bytes: 4096,
    };
    let provider = OpenAiCompatibleHttpProvider::with_limits(cfg, limits).expect("provider");
    let req = sample_request(ContentClassification::Synthetic, None);

    let err = provider
        .complete_with_authz(&req, None, |_| None)
        .unwrap_err();
    let _ = done_tx.send(());
    let _ = handle.join();

    assert!(
        matches!(err, AiProviderError::Timeout(_)),
        "expected Timeout error, got {err:?}"
    );
}

#[cfg(feature = "ai-provider")]
#[test]
fn malformed_response_returns_clear_typed_error() {
    let body = r#"{"choices":[]}"#;
    let raw_resp = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
        body.len(),
        body
    );
    let (base_url, handle) = spawn_single_response_server(raw_resp);
    let cfg = AiProviderConfig {
        enabled: true,
        mode: ProviderMode::LocalLoopback,
        endpoint_url: format!("{base_url}/v1"),
        model_id: String::from("local/synthetic-model"),
        api_key_env_var: None,
        records_inputs_outputs: false,
    };
    let provider = OpenAiCompatibleHttpProvider::new(cfg).expect("provider");
    let req = sample_request(ContentClassification::Synthetic, None);
    let err = provider
        .complete_with_authz(&req, None, |_| None)
        .unwrap_err();
    assert!(matches!(err, AiProviderError::MalformedResponse(_)));
    let _ = handle.join();
}

#[cfg(feature = "ai-provider")]
#[test]
fn photo_and_client_data_egress_denied_without_exact_per_batch_authz() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
    listener
        .set_nonblocking(true)
        .expect("set_nonblocking on listener");
    let port = listener.local_addr().expect("local_addr").port();

    let cfg = AiProviderConfig {
        enabled: true,
        mode: ProviderMode::OpenAiCompatibleRemote,
        endpoint_url: format!("http://127.0.0.1:{port}/v1"),
        model_id: String::from("synthetic/model-v1"),
        api_key_env_var: Some(String::from("ZORYA_BYOK_TEST_VAR")),
        records_inputs_outputs: false,
    };
    let provider = OpenAiCompatibleHttpProvider::new(cfg).expect("provider");

    for class in [
        ContentClassification::ClientPhoto,
        ContentClassification::ExifGpsMetadata,
        ContentClassification::PersonalData,
        ContentClassification::SensitiveWorkData,
    ] {
        let req = sample_request(class, Some("batch-alpha"));
        let err = provider
            .complete_with_authz(&req, None, |_| Some(String::from(CANARY_SECRET)))
            .unwrap_err();
        assert!(matches!(err, AiProviderError::EgressDenied { .. }));
    }
    assert_eq!(
        listener.accept().unwrap_err().kind(),
        ErrorKind::WouldBlock,
        "denied egress must never open a TCP connection"
    );

    // Exact per-batch authorization succeeds on non-recording endpoint, but fails on recording endpoint.
    let authz = BatchEgressAuthorization {
        batch_id: String::from("batch-alpha"),
        explicit_operator_opt_in: true,
        allowed_content_classes: vec![ContentClassification::ExifGpsMetadata],
    };
    let req = sample_request(ContentClassification::ExifGpsMetadata, Some("batch-alpha"));
    let mock_provider = MockProvider {
        leak_canary_in_error: false,
    };
    let ok = dispatch_text_request(
        &remote_cfg(false),
        &mock_provider,
        &req,
        Some(&authz),
        |_| Some(String::from(CANARY_SECRET)),
    )
    .expect("exact per-batch authorization should permit non-recording remote call");
    assert!(ok.synthetic_only);

    let recording_cfg = remote_cfg(true);
    let err = dispatch_text_request(&recording_cfg, &mock_provider, &req, Some(&authz), |_| {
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

    // Query-string secret rejection does not echo canary, nor does config Debug.
    let mut query_cfg = remote_cfg(false);
    query_cfg.endpoint_url = format!("https://api.example.invalid/v1?api_key={CANARY_SECRET}");
    assert!(!format!("{query_cfg:?}").contains(CANARY_SECRET));
    let err = dispatch_text_request(&query_cfg, &provider, &req, None, |_| None).unwrap_err();
    assert!(!format!("{err}").contains(CANARY_SECRET));
    assert!(!format!("{err:?}").contains(CANARY_SECRET));

    // Real HTTP provider Debug never leaks canary.
    let real_provider = OpenAiCompatibleHttpProvider::new(remote_cfg(false)).expect("provider");
    let real_debug = format!("{real_provider:?}");
    assert!(!real_debug.contains(CANARY_SECRET));
    assert!(real_debug.contains("[REDACTED]"));
}
