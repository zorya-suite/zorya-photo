// PT-BR: Contrato plugável de provedor de IA com foco em segurança, gate desligado por padrão,
// autenticação exclusivamente por variável de ambiente, redação de segredos e guarda de egresso.
// EN-GB: Security-first pluggable AI provider contract with default-off gate,
// environment-variable-only authentication, secret redaction, and egress guard.
// AI-CTX: Pure-std Rust skeleton; zero external crates, zero live HTTP/network calls.

use std::error::Error;
use std::fmt;

// PT-BR: Nome da feature Cargo que habilita o dispatch de provedores de IA (desligada por padrão).
// EN-GB: Cargo feature name that enables AI provider dispatch (disabled by default).
// AI-CTX: Matches `[features] ai-provider = []` in Cargo.toml.
pub const AI_PROVIDER_FEATURE_NAME: &str = "ai-provider";

// PT-BR: Informa se a feature de compilação `ai-provider` foi habilitada explicitamente.
// EN-GB: Reports whether the compile-time `ai-provider` feature was explicitly enabled.
// AI-CTX: Always false under default builds (`default = []`).
#[must_use]
pub const fn is_ai_provider_feature_enabled() -> bool {
    cfg!(feature = "ai-provider")
}

// PT-BR: Modo de operação do provedor: inferência local em loopback ou endpoint remoto OpenAI-compatível.
// EN-GB: Provider operating mode: local loopback inference or remote OpenAI-compatible endpoint.
// AI-CTX: Vendor-agnostic enum; no vendor-specific SDK or lock-in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderMode {
    LocalLoopback,
    OpenAiCompatibleRemote,
}

// PT-BR: Classificação de sensibilidade do conteúdo enviado em uma requisição.
// EN-GB: Sensitivity classification of content carried by a request.
// AI-CTX: Restricted classes require explicit per-batch authorization and cannot use recording endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentClassification {
    Synthetic,
    Public,
    ClientPhoto,
    ExifGpsMetadata,
    PersonalData,
    SensitiveWorkData,
}

impl ContentClassification {
    // PT-BR: Retorna true para dados restritos que não podem sair da máquina sem autorização explícita.
    // EN-GB: Returns true for restricted data classes that must not leave the machine without explicit authorization.
    // AI-CTX: Synthetic and Public are non-restricted; all client/photo/EXIF/personal/work classes are restricted.
    #[must_use]
    pub const fn is_restricted(self) -> bool {
        matches!(
            self,
            Self::ClientPhoto
                | Self::ExifGpsMetadata
                | Self::PersonalData
                | Self::SensitiveWorkData
        )
    }
}

// PT-BR: Configuração do provedor de IA; armazena apenas o NOME da variável de ambiente, nunca o valor.
// EN-GB: AI provider configuration; stores only the environment-variable NAME, never the secret value.
// AI-CTX: Default is fail-closed (`enabled: false`, `records_inputs_outputs: true`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiProviderConfig {
    pub enabled: bool,
    pub mode: ProviderMode,
    pub endpoint_url: String,
    pub model_id: String,
    pub api_key_env_var: Option<String>,
    pub records_inputs_outputs: bool,
}

impl Default for AiProviderConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            mode: ProviderMode::LocalLoopback,
            endpoint_url: String::new(),
            model_id: String::new(),
            api_key_env_var: None,
            records_inputs_outputs: true,
        }
    }
}

// PT-BR: Autorização explícita por lote exigida antes de qualquer egresso de dados restritos.
// EN-GB: Explicit per-batch authorization required before any restricted data egress.
// AI-CTX: Must match request.batch_id exactly and list the exact ContentClassification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatchEgressAuthorization {
    pub batch_id: String,
    pub explicit_operator_opt_in: bool,
    pub allowed_content_classes: Vec<ContentClassification>,
}

// PT-BR: Requisição textual sintética enviada ao provedor plugável.
// EN-GB: Synthetic text request sent to the pluggable provider.
// AI-CTX: Text-only contract for Increment 1; no binary photo bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntheticTextRequest {
    pub request_id: String,
    pub prompt: String,
    pub max_tokens: u32,
    pub content_class: ContentClassification,
    pub batch_id: Option<String>,
}

// PT-BR: Resposta textual sintética retornada pelo provedor plugável.
// EN-GB: Synthetic text response returned by the pluggable provider.
// AI-CTX: Vendor-agnostic response payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntheticTextResponse {
    pub provider_id: String,
    pub model_id: String,
    pub output_text: String,
    pub synthetic_only: bool,
}

// PT-BR: Credencial resolvida em memória com Debug redigido para evitar vazamento em logs ou erros.
// EN-GB: In-memory resolved credential with redacted Debug to prevent leaks in logs or errors.
// AI-CTX: Secret value is private; Debug always prints "[REDACTED]".
pub struct ResolvedAuth {
    secret: Option<String>,
}

impl ResolvedAuth {
    // PT-BR: Cria uma autenticação ausente (usada em endpoints locais sem chave).
    // EN-GB: Creates an absent authentication handle (used for keyless local loopback endpoints).
    // AI-CTX: Keeps secret as None.
    #[must_use]
    pub const fn none() -> Self {
        Self { secret: None }
    }

    // PT-BR: Envolve um segredo resolvido de variável de ambiente em um wrapper redigido.
    // EN-GB: Wraps a secret resolved from an environment variable in a redacted container.
    // AI-CTX: Internal constructor used after env_lookup succeeds.
    #[cfg(feature = "ai-provider")]
    #[must_use]
    fn from_secret(secret: String) -> Self {
        Self {
            secret: Some(secret),
        }
    }

    // PT-BR: Informa se há uma credencial presente sem expor seu valor.
    // EN-GB: Reports whether a credential is present without exposing its value.
    // AI-CTX: Safe boolean check for mock providers and diagnostics.
    #[must_use]
    pub fn is_present(&self) -> bool {
        self.secret.is_some()
    }

    // PT-BR: Retorna rótulo estático redigido seguro para logs e diagnósticos.
    // EN-GB: Returns a static redacted label safe for logs and diagnostics.
    // AI-CTX: Never returns the underlying secret.
    #[must_use]
    pub const fn as_redacted_label(&self) -> &'static str {
        "[REDACTED]"
    }

    #[cfg(feature = "ai-provider")]
    fn secret_str(&self) -> Option<&str> {
        self.secret.as_deref()
    }
}

impl fmt::Debug for ResolvedAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ResolvedAuth")
            .field("present", &self.secret.is_some())
            .field("value", &"[REDACTED]")
            .finish()
    }
}

// PT-BR: Erros estruturados e redigidos do contrato de provedor de IA (fail closed).
// EN-GB: Structured, redacted errors for the AI provider contract (fail closed).
// AI-CTX: Never echoes raw env-var inputs, raw URLs, or resolved secret values.
#[derive(Clone, PartialEq, Eq)]
pub enum AiProviderError {
    FeatureGateDisabled,
    RuntimeDisabled,
    InvalidConfig(&'static str),
    MissingAuth {
        env_var_name: String,
    },
    RecordingEndpointRestrictedContent(ContentClassification),
    EgressDenied {
        content_class: ContentClassification,
        reason: &'static str,
    },
    ProviderFailure(String),
}

impl fmt::Display for AiProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FeatureGateDisabled => write!(
                f,
                "AI provider feature gate `{AI_PROVIDER_FEATURE_NAME}` is disabled at compile time"
            ),
            Self::RuntimeDisabled => {
                write!(
                    f,
                    "AI provider is disabled at runtime (explicit opt-in required)"
                )
            }
            Self::InvalidConfig(reason) => write!(f, "invalid AI provider configuration: {reason}"),
            Self::MissingAuth { env_var_name } => write!(
                f,
                "missing or empty AI provider credential in environment variable `{env_var_name}`"
            ),
            Self::RecordingEndpointRestrictedContent(class) => write!(
                f,
                "restricted content ({class:?}) is forbidden on endpoints that record inputs/outputs"
            ),
            Self::EgressDenied {
                content_class,
                reason,
            } => write!(f, "egress denied for {content_class:?}: {reason}"),
            Self::ProviderFailure(msg) => write!(f, "AI provider failure: {msg}"),
        }
    }
}

impl fmt::Debug for AiProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FeatureGateDisabled => write!(f, "AiProviderError::FeatureGateDisabled"),
            Self::RuntimeDisabled => write!(f, "AiProviderError::RuntimeDisabled"),
            Self::InvalidConfig(reason) => f.debug_tuple("InvalidConfig").field(reason).finish(),
            Self::MissingAuth { env_var_name } => f
                .debug_struct("MissingAuth")
                .field("env_var_name", env_var_name)
                .finish(),
            Self::RecordingEndpointRestrictedContent(class) => f
                .debug_tuple("RecordingEndpointRestrictedContent")
                .field(class)
                .finish(),
            Self::EgressDenied {
                content_class,
                reason,
            } => f
                .debug_struct("EgressDenied")
                .field("content_class", content_class)
                .field("reason", reason)
                .finish(),
            Self::ProviderFailure(msg) => f.debug_tuple("ProviderFailure").field(msg).finish(),
        }
    }
}

impl Error for AiProviderError {}

// PT-BR: Valida que o nome da variável de ambiente segue [A-Z_][A-Z0-9_]* e não é uma chave colada.
// EN-GB: Validates that an environment variable name matches [A-Z_][A-Z0-9_]* and is not a pasted key.
// AI-CTX: Returns static error messages only so rejected raw keys are never echoed.
pub fn validate_env_var_name(name: &str) -> Result<(), AiProviderError> {
    if name.is_empty() {
        return Err(AiProviderError::InvalidConfig(
            "environment variable name must not be empty",
        ));
    }
    let forbidden_prefixes = ["sk-", "nvapi-", "AIza", "ghp_", "Bearer ", "bearer "];
    if forbidden_prefixes.iter().any(|p| name.starts_with(p)) {
        return Err(AiProviderError::InvalidConfig(
            "raw API key detected; supply an environment variable name only",
        ));
    }
    let mut chars = name.chars();
    let first = chars.next().unwrap_or('\0');
    if !(first.is_ascii_uppercase() || first == '_') {
        return Err(AiProviderError::InvalidConfig(
            "environment variable name must start with A-Z or '_'",
        ));
    }
    if !chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') {
        return Err(AiProviderError::InvalidConfig(
            "environment variable name may contain only A-Z, 0-9, and '_'",
        ));
    }
    Ok(())
}

// PT-BR: Valida a URL do endpoint de acordo com o modo, bloqueando credenciais embutidas na URL.
// EN-GB: Validates the endpoint URL for the chosen mode, blocking embedded credentials in the URL.
// AI-CTX: Never echoes the raw URL in error messages to prevent secret leakage.
pub fn validate_endpoint_url(mode: ProviderMode, url: &str) -> Result<(), AiProviderError> {
    if url.is_empty() || url.chars().any(char::is_whitespace) {
        return Err(AiProviderError::InvalidConfig(
            "endpoint URL must be non-empty and contain no whitespace",
        ));
    }

    let rest = match mode {
        ProviderMode::LocalLoopback => {
            if let Some(after) = url.strip_prefix("http://127.0.0.1") {
                after
            } else if let Some(after) = url.strip_prefix("http://localhost") {
                after
            } else if let Some(after) = url.strip_prefix("http://[::1]") {
                after
            } else {
                return Err(AiProviderError::InvalidConfig(
                    "local endpoint URL must use loopback http://127.0.0.1, http://localhost, or http://[::1]",
                ));
            }
        }
        ProviderMode::OpenAiCompatibleRemote => match url.strip_prefix("https://") {
            Some(after) if !after.is_empty() && !after.starts_with('/') => after,
            _ => {
                return Err(AiProviderError::InvalidConfig(
                    "remote OpenAI-compatible endpoint URL must use https:// with a valid host",
                ));
            }
        },
    };

    // PT-BR: Rejeita credenciais embutidas na autoridade (ex.: user:pass@host) ou na query string.
    // EN-GB: Rejects credentials embedded in the URL authority (e.g. user:pass@host) or query string.
    // AI-CTX: Prevents credentialed URLs from ever being accepted or logged.
    let authority = rest.split('/').next().unwrap_or(rest);
    if authority.contains('@') {
        return Err(AiProviderError::InvalidConfig(
            "endpoint URL must not contain embedded credentials",
        ));
    }
    let lower = url.to_ascii_lowercase();
    let forbidden_query_markers = ["api_key=", "apikey=", "key=", "token=", "secret="];
    if forbidden_query_markers.iter().any(|m| lower.contains(m)) {
        return Err(AiProviderError::InvalidConfig(
            "endpoint URL must not embed secrets in query parameters",
        ));
    }

    Ok(())
}

// PT-BR: Substitui qualquer ocorrência não vazia de um segredo por "[REDACTED]".
// EN-GB: Replaces any non-empty occurrence of a secret string with "[REDACTED]".
// AI-CTX: Used to sanitize provider error strings before returning them to callers.
#[must_use]
pub fn redact_secret(input: &str, secret: &str) -> String {
    if secret.is_empty() {
        return input.to_string();
    }
    input.replace(secret, "[REDACTED]")
}

// PT-BR: Aplica a política de egresso antes de qualquer chamada ao provedor.
// EN-GB: Enforces the egress policy before any provider invocation.
// AI-CTX: Denies restricted data on recording endpoints unconditionally, and denies remote egress without exact per-batch authorization.
pub fn check_egress_policy(
    config: &AiProviderConfig,
    request: &SyntheticTextRequest,
    authz: Option<&BatchEgressAuthorization>,
) -> Result<(), AiProviderError> {
    if !request.content_class.is_restricted() {
        return Ok(());
    }

    if config.records_inputs_outputs {
        return Err(AiProviderError::RecordingEndpointRestrictedContent(
            request.content_class,
        ));
    }

    if config.mode == ProviderMode::LocalLoopback {
        return Ok(());
    }

    let Some(grant) = authz else {
        return Err(AiProviderError::EgressDenied {
            content_class: request.content_class,
            reason: "exact per-batch authorization is required for restricted data",
        });
    };

    if !grant.explicit_operator_opt_in {
        return Err(AiProviderError::EgressDenied {
            content_class: request.content_class,
            reason: "explicit operator opt-in is required",
        });
    }

    let Some(req_batch_id) = request.batch_id.as_deref() else {
        return Err(AiProviderError::EgressDenied {
            content_class: request.content_class,
            reason: "request must specify a non-empty batch_id",
        });
    };

    if req_batch_id.is_empty() || grant.batch_id.is_empty() || req_batch_id != grant.batch_id {
        return Err(AiProviderError::EgressDenied {
            content_class: request.content_class,
            reason: "batch_id does not match per-batch authorization",
        });
    }

    if !grant
        .allowed_content_classes
        .contains(&request.content_class)
    {
        return Err(AiProviderError::EgressDenied {
            content_class: request.content_class,
            reason: "content classification is not authorized for this batch",
        });
    }

    Ok(())
}

// PT-BR: Trait agnóstica a provedor para conclusão textual sintética (sem HTTP neste incremento).
// EN-GB: Vendor-agnostic trait for synthetic text completion (no live HTTP in this increment).
// AI-CTX: Enables hermetic mock testing and future BYOK or local backends without lock-in.
pub trait AiTextProvider {
    fn provider_id(&self) -> &str;
    fn complete(
        &self,
        request: &SyntheticTextRequest,
        resolved_auth: &ResolvedAuth,
    ) -> Result<SyntheticTextResponse, AiProviderError>;
}

// PT-BR: Ponto único de despacho que aplica gate de compilação, opt-in em runtime, auth fail-closed,
// guarda de egresso e redação de segredos em erros.
// EN-GB: Single dispatch entry point enforcing compile-time gate, runtime opt-in, fail-closed auth,
// egress guard, and error secret redaction.
// AI-CTX: Uses injected env_lookup so tests remain 100% hermetic with zero network or env mutation.
pub fn dispatch_text_request<F>(
    config: &AiProviderConfig,
    provider: &dyn AiTextProvider,
    request: &SyntheticTextRequest,
    authz: Option<&BatchEgressAuthorization>,
    env_lookup: F,
) -> Result<SyntheticTextResponse, AiProviderError>
where
    F: Fn(&str) -> Option<String>,
{
    if !config.enabled {
        return Err(AiProviderError::RuntimeDisabled);
    }

    #[cfg(not(feature = "ai-provider"))]
    {
        let _ = (provider, request, authz, env_lookup);
        Err(AiProviderError::FeatureGateDisabled)
    }

    #[cfg(feature = "ai-provider")]
    {
        if config.model_id.trim().is_empty() {
            return Err(AiProviderError::InvalidConfig("model_id must not be empty"));
        }

        validate_endpoint_url(config.mode, &config.endpoint_url)?;

        let resolved_auth = match config.mode {
            ProviderMode::OpenAiCompatibleRemote => {
                let Some(env_var) = config.api_key_env_var.as_deref() else {
                    return Err(AiProviderError::InvalidConfig(
                        "remote provider requires api_key_env_var",
                    ));
                };
                validate_env_var_name(env_var)?;
                match env_lookup(env_var) {
                    Some(val) if !val.trim().is_empty() => ResolvedAuth::from_secret(val),
                    _ => {
                        return Err(AiProviderError::MissingAuth {
                            env_var_name: env_var.to_string(),
                        });
                    }
                }
            }
            ProviderMode::LocalLoopback => match config.api_key_env_var.as_deref() {
                None => ResolvedAuth::none(),
                Some(env_var) => {
                    validate_env_var_name(env_var)?;
                    match env_lookup(env_var) {
                        Some(val) if !val.trim().is_empty() => ResolvedAuth::from_secret(val),
                        _ => {
                            return Err(AiProviderError::MissingAuth {
                                env_var_name: env_var.to_string(),
                            });
                        }
                    }
                }
            },
        };

        check_egress_policy(config, request, authz)?;

        match provider.complete(request, &resolved_auth) {
            Ok(resp) => Ok(resp),
            Err(AiProviderError::ProviderFailure(msg)) => {
                let sanitized = match resolved_auth.secret_str() {
                    Some(secret) => redact_secret(&msg, secret),
                    None => msg,
                };
                Err(AiProviderError::ProviderFailure(sanitized))
            }
            Err(other) => Err(other),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANARY_SECRET: &str = "ZORYA_CANARY_SECRET_0000_DO_NOT_LEAK";

    struct MockTextProvider {
        fail_with_secret: Option<String>,
    }

    impl AiTextProvider for MockTextProvider {
        fn provider_id(&self) -> &str {
            "mock-synthetic-provider"
        }

        fn complete(
            &self,
            request: &SyntheticTextRequest,
            resolved_auth: &ResolvedAuth,
        ) -> Result<SyntheticTextResponse, AiProviderError> {
            let debug_auth = format!("{resolved_auth:?}");
            assert!(
                !debug_auth.contains(CANARY_SECRET),
                "ResolvedAuth Debug must never leak canary secret"
            );
            if let Some(secret) = &self.fail_with_secret {
                return Err(AiProviderError::ProviderFailure(format!(
                    "upstream rejected token {secret} on synthetic call"
                )));
            }
            Ok(SyntheticTextResponse {
                provider_id: self.provider_id().to_string(),
                model_id: "synthetic-model".to_string(),
                output_text: format!("ok:{}", request.request_id),
                synthetic_only: true,
            })
        }
    }

    fn synthetic_request(
        class: ContentClassification,
        batch_id: Option<&str>,
    ) -> SyntheticTextRequest {
        SyntheticTextRequest {
            request_id: String::from("req-synthetic-001"),
            prompt: String::from("synthetic placeholder prompt"),
            max_tokens: 64,
            content_class: class,
            batch_id: batch_id.map(String::from),
        }
    }

    fn remote_config(records_inputs_outputs: bool) -> AiProviderConfig {
        AiProviderConfig {
            enabled: true,
            mode: ProviderMode::OpenAiCompatibleRemote,
            endpoint_url: String::from("https://api.example.invalid/v1"),
            model_id: String::from("synthetic/model-v1"),
            api_key_env_var: Some(String::from("ZORYA_TEST_API_KEY")),
            records_inputs_outputs,
        }
    }

    #[test]
    fn default_config_is_disabled_and_fails_closed() {
        let cfg = AiProviderConfig::default();
        assert!(!cfg.enabled);
        assert!(cfg.records_inputs_outputs);
        let provider = MockTextProvider {
            fail_with_secret: None,
        };
        let req = synthetic_request(ContentClassification::Synthetic, None);
        let err = dispatch_text_request(&cfg, &provider, &req, None, |_| None).unwrap_err();
        assert_eq!(err, AiProviderError::RuntimeDisabled);
    }

    #[cfg(not(feature = "ai-provider"))]
    #[test]
    fn compile_time_gate_is_off_by_default() {
        assert!(!is_ai_provider_feature_enabled());
        let cfg = remote_config(true);
        let provider = MockTextProvider {
            fail_with_secret: None,
        };
        let req = synthetic_request(ContentClassification::Synthetic, None);
        let err = dispatch_text_request(&cfg, &provider, &req, None, |_| {
            Some(String::from(CANARY_SECRET))
        })
        .unwrap_err();
        assert_eq!(err, AiProviderError::FeatureGateDisabled);
    }

    #[cfg(feature = "ai-provider")]
    #[test]
    fn missing_auth_fails_closed() {
        assert!(is_ai_provider_feature_enabled());
        let cfg = remote_config(false);
        let provider = MockTextProvider {
            fail_with_secret: None,
        };
        let req = synthetic_request(ContentClassification::Synthetic, None);

        let err = dispatch_text_request(&cfg, &provider, &req, None, |_| None).unwrap_err();
        assert_eq!(
            err,
            AiProviderError::MissingAuth {
                env_var_name: String::from("ZORYA_TEST_API_KEY")
            }
        );

        let err_blank =
            dispatch_text_request(&cfg, &provider, &req, None, |_| Some(String::from("   ")))
                .unwrap_err();
        assert_eq!(
            err_blank,
            AiProviderError::MissingAuth {
                env_var_name: String::from("ZORYA_TEST_API_KEY")
            }
        );
    }

    #[cfg(feature = "ai-provider")]
    #[test]
    fn egress_guard_denies_restricted_data_without_exact_per_batch_authz() {
        let cfg = remote_config(false);
        let provider = MockTextProvider {
            fail_with_secret: None,
        };
        let req = synthetic_request(ContentClassification::ClientPhoto, Some("batch-001"));

        // Denied with no authorization.
        let err = dispatch_text_request(&cfg, &provider, &req, None, |_| {
            Some(String::from(CANARY_SECRET))
        })
        .unwrap_err();
        assert!(matches!(err, AiProviderError::EgressDenied { .. }));

        // Denied with mismatched batch_id.
        let wrong_batch = BatchEgressAuthorization {
            batch_id: String::from("batch-999"),
            explicit_operator_opt_in: true,
            allowed_content_classes: vec![ContentClassification::ClientPhoto],
        };
        let err = dispatch_text_request(&cfg, &provider, &req, Some(&wrong_batch), |_| {
            Some(String::from(CANARY_SECRET))
        })
        .unwrap_err();
        assert!(matches!(err, AiProviderError::EgressDenied { .. }));

        // Allowed only with exact matching per-batch authorization on a non-recording endpoint.
        let exact = BatchEgressAuthorization {
            batch_id: String::from("batch-001"),
            explicit_operator_opt_in: true,
            allowed_content_classes: vec![ContentClassification::ClientPhoto],
        };
        let resp = dispatch_text_request(&cfg, &provider, &req, Some(&exact), |_| {
            Some(String::from(CANARY_SECRET))
        })
        .expect("exact per-batch authorization should allow non-recording remote call");
        assert!(resp.synthetic_only);

        // Recording trial endpoint denies restricted content even with exact authorization.
        let recording_cfg = remote_config(true);
        let err = dispatch_text_request(&recording_cfg, &provider, &req, Some(&exact), |_| {
            Some(String::from(CANARY_SECRET))
        })
        .unwrap_err();
        assert_eq!(
            err,
            AiProviderError::RecordingEndpointRestrictedContent(ContentClassification::ClientPhoto)
        );
    }

    #[cfg(feature = "ai-provider")]
    #[test]
    fn canary_secret_never_leaks_in_error_display_or_debug() {
        let provider = MockTextProvider {
            fail_with_secret: Some(String::from(CANARY_SECRET)),
        };
        let req = synthetic_request(ContentClassification::Synthetic, None);

        // 1. Raw key pasted as env var name.
        let mut bad_env_cfg = remote_config(false);
        bad_env_cfg.api_key_env_var = Some(format!("sk-{CANARY_SECRET}"));
        let err = dispatch_text_request(&bad_env_cfg, &provider, &req, None, |_| None).unwrap_err();
        assert!(!format!("{err}").contains(CANARY_SECRET));
        assert!(!format!("{err:?}").contains(CANARY_SECRET));

        // 2. Credentialed URL.
        let mut bad_url_cfg = remote_config(false);
        bad_url_cfg.endpoint_url = format!("https://user:{CANARY_SECRET}@api.example.invalid/v1");
        let err = dispatch_text_request(&bad_url_cfg, &provider, &req, None, |_| None).unwrap_err();
        assert!(!format!("{err}").contains(CANARY_SECRET));
        assert!(!format!("{err:?}").contains(CANARY_SECRET));

        // 3. Provider failure containing canary secret gets redacted.
        let ok_cfg = remote_config(false);
        let err = dispatch_text_request(&ok_cfg, &provider, &req, None, |_| {
            Some(String::from(CANARY_SECRET))
        })
        .unwrap_err();
        let display = format!("{err}");
        let debug = format!("{err:?}");
        assert!(!display.contains(CANARY_SECRET));
        assert!(!debug.contains(CANARY_SECRET));
        assert!(display.contains("[REDACTED]"));
    }
}
