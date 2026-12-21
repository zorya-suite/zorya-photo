// PT-BR: Contrato plugável de provedor de IA com foco em segurança, gate desligado por padrão,
// cliente HTTP síncrono opcional (ureq + rustls), autenticação por variável de ambiente,
// redação de segredos, limites rígidos de transporte e guarda de egresso.
// EN-GB: Security-first pluggable AI provider contract with default-off gate,
// optional synchronous HTTP client (ureq + rustls), environment-variable authentication,
// secret redaction, hard transport limits, and egress guard.
// AI-CTX: Default builds keep zero HTTP dependencies and zero network calls; `--features ai-provider` enables OpenAiCompatibleHttpProvider via ureq (rustls).

use std::error::Error;
use std::fmt;
use std::time::Duration;

#[cfg(feature = "ai-provider")]
use std::io::Read;

#[cfg(feature = "ai-provider")]
use serde::{Deserialize, Serialize};

// PT-BR: Nome da feature Cargo que habilita o dispatch e o transporte HTTP de IA (desligada por padrão).
// EN-GB: Cargo feature name that enables AI provider dispatch and HTTP transport (disabled by default).
// AI-CTX: Matches `[features] ai-provider = ["dep:ureq"]` in Cargo.toml.
pub const AI_PROVIDER_FEATURE_NAME: &str = "ai-provider";

// PT-BR: Limites padrão de transporte HTTP (timeouts explícitos e tetos rígidos de bytes).
// EN-GB: Default HTTP transport limits (explicit timeouts and hard byte caps).
// AI-CTX: Conservative fail-closed defaults; configurable via HttpTransportLimits.
pub const DEFAULT_CONNECT_TIMEOUT_MS: u64 = 5_000;
pub const DEFAULT_READ_TIMEOUT_MS: u64 = 30_000;
pub const DEFAULT_MAX_INPUT_BYTES: usize = 65_536;
pub const DEFAULT_MAX_OUTPUT_BYTES: usize = 131_072;

#[cfg(feature = "ai-provider")]
const MAX_ERROR_BODY_SNIPPET_BYTES: usize = 512;

// PT-BR: Informa se a feature de compilação `ai-provider` foi habilitada explicitamente.
// EN-GB: Reports whether the compile-time `ai-provider` feature was explicitly enabled.
// AI-CTX: Always false under default builds (`default = []`).
#[must_use]
pub const fn is_ai_provider_feature_enabled() -> bool {
    cfg!(feature = "ai-provider")
}

// PT-BR: Modo de operação do provedor: inferência local em loopback ou endpoint remoto OpenAI-compatível.
// EN-GB: Provider operating mode: local loopback inference or remote OpenAI-compatible endpoint.
// AI-CTX: Vendor-agnostic enum; LocalLoopback may be keyless only when explicitly selected.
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
// AI-CTX: Default is fail-closed (`enabled: false`, `records_inputs_outputs: true`); custom Debug redacts suspicious fields.
#[derive(Clone, PartialEq, Eq)]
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

// PT-BR: Sanitiza uma URL para exibição segura em Debug, ocultando credenciais ou parâmetros de query.
// EN-GB: Sanitizes a URL for safe Debug output, hiding credentials or query parameters.
// AI-CTX: Prevents accidental canary leakage if a misconfigured credentialed URL is formatted with `{:?}`.
fn redacted_endpoint_for_debug(url: &str) -> &str {
    if url.contains('@') || url.contains('?') || url.contains('#') {
        "[REDACTED_URL]"
    } else {
        url
    }
}

impl fmt::Debug for AiProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let safe_env_var = self.api_key_env_var.as_deref().map(|name| {
            if validate_env_var_name(name).is_ok() {
                name
            } else {
                "[REDACTED]"
            }
        });
        f.debug_struct("AiProviderConfig")
            .field("enabled", &self.enabled)
            .field("mode", &self.mode)
            .field(
                "endpoint_url",
                &redacted_endpoint_for_debug(&self.endpoint_url),
            )
            .field("model_id", &self.model_id)
            .field("api_key_env_var", &safe_env_var)
            .field("records_inputs_outputs", &self.records_inputs_outputs)
            .finish()
    }
}

// PT-BR: Limites explícitos de transporte HTTP (timeouts de conexão/leitura e tetos de bytes).
// EN-GB: Explicit HTTP transport limits (connect/read timeouts and hard input/output byte caps).
// AI-CTX: Validated non-zero at provider construction to guarantee bounded I/O.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HttpTransportLimits {
    pub connect_timeout: Duration,
    pub read_timeout: Duration,
    pub max_input_bytes: usize,
    pub max_output_bytes: usize,
}

impl Default for HttpTransportLimits {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_millis(DEFAULT_CONNECT_TIMEOUT_MS),
            read_timeout: Duration::from_millis(DEFAULT_READ_TIMEOUT_MS),
            max_input_bytes: DEFAULT_MAX_INPUT_BYTES,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
        }
    }
}

// PT-BR: Abstração leve para resolução local de segredos (variável de ambiente ou cofre local futuro).
// EN-GB: Lightweight abstraction for local secret resolution (environment variable or future local vault).
// AI-CTX: Keeps secret lookup decoupled from config; EnvSecretProvider is the default local source.
pub trait SecretProvider {
    fn get_secret(&self, env_var_name: &str) -> Option<String>;
}

// PT-BR: Provedor padrão de segredos que lê exclusivamente de variáveis de ambiente do processo.
// EN-GB: Default secret provider that reads exclusively from process environment variables.
// AI-CTX: Never reads config files or repository files.
#[derive(Debug, Default, Clone, Copy)]
pub struct EnvSecretProvider;

impl SecretProvider for EnvSecretProvider {
    fn get_secret(&self, env_var_name: &str) -> Option<String> {
        std::env::var(env_var_name).ok()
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

// PT-BR: Requisição textual enviada ao provedor plugável.
// EN-GB: Plain-text request sent to the pluggable provider.
// AI-CTX: Text-only contract; no binary photo bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyntheticTextRequest {
    pub request_id: String,
    pub prompt: String,
    pub max_tokens: u32,
    pub content_class: ContentClassification,
    pub batch_id: Option<String>,
}

// PT-BR: Resposta textual retornada pelo provedor plugável.
// EN-GB: Plain-text response returned by the pluggable provider.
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
    InvalidUrl(&'static str),
    NonLoopbackHttp,
    MissingAuth {
        env_var_name: String,
    },
    RecordingEndpointRestrictedContent(ContentClassification),
    EgressDenied {
        content_class: ContentClassification,
        reason: &'static str,
    },
    RedirectRefused {
        status: u16,
    },
    Timeout(&'static str),
    InputTooLarge {
        bytes: usize,
        max_bytes: usize,
    },
    OutputTooLarge {
        max_bytes: usize,
    },
    HttpStatus {
        status: u16,
        detail: String,
    },
    MalformedResponse(&'static str),
    ProviderFailure(String),
}

impl fmt::Display for AiProviderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FeatureGateDisabled => write!(
                f,
                "AI provider feature gate `{AI_PROVIDER_FEATURE_NAME}` is disabled at compile time"
            ),
            Self::RuntimeDisabled => write!(
                f,
                "AI provider is disabled at runtime (explicit opt-in required)"
            ),
            Self::InvalidConfig(reason) => write!(f, "invalid AI provider configuration: {reason}"),
            Self::InvalidUrl(reason) => write!(f, "invalid AI provider endpoint URL: {reason}"),
            Self::NonLoopbackHttp => write!(
                f,
                "plain HTTP is refused for non-loopback hosts; use https:// or loopback (127.0.0.1, localhost, [::1])"
            ),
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
            Self::RedirectRefused { status } => write!(
                f,
                "HTTP redirect ({status}) refused without forwarding credentials"
            ),
            Self::Timeout(reason) => write!(f, "AI provider request timed out: {reason}"),
            Self::InputTooLarge { bytes, max_bytes } => write!(
                f,
                "serialized request payload ({bytes} bytes) exceeds limit ({max_bytes} bytes)"
            ),
            Self::OutputTooLarge { max_bytes } => write!(
                f,
                "response body exceeded maximum allowed size ({max_bytes} bytes)"
            ),
            Self::HttpStatus { status, detail } => {
                if detail.is_empty() {
                    write!(f, "AI provider returned HTTP status {status}")
                } else {
                    write!(f, "AI provider returned HTTP status {status}: {detail}")
                }
            }
            Self::MalformedResponse(reason) => {
                write!(f, "malformed AI provider response: {reason}")
            }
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
            Self::InvalidUrl(reason) => f.debug_tuple("InvalidUrl").field(reason).finish(),
            Self::NonLoopbackHttp => write!(f, "AiProviderError::NonLoopbackHttp"),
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
            Self::RedirectRefused { status } => f
                .debug_struct("RedirectRefused")
                .field("status", status)
                .finish(),
            Self::Timeout(reason) => f.debug_tuple("Timeout").field(reason).finish(),
            Self::InputTooLarge { bytes, max_bytes } => f
                .debug_struct("InputTooLarge")
                .field("bytes", bytes)
                .field("max_bytes", max_bytes)
                .finish(),
            Self::OutputTooLarge { max_bytes } => f
                .debug_struct("OutputTooLarge")
                .field("max_bytes", max_bytes)
                .finish(),
            Self::HttpStatus { status, detail } => f
                .debug_struct("HttpStatus")
                .field("status", status)
                .field("detail", detail)
                .finish(),
            Self::MalformedResponse(reason) => {
                f.debug_tuple("MalformedResponse").field(reason).finish()
            }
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

// PT-BR: Verifica se o host extraído corresponde exatamente a um endereço de loopback permitido.
// EN-GB: Checks whether the extracted host matches an allowed loopback address exactly.
// AI-CTX: Prevents prefix-bypass attacks such as `127.0.0.1.evil.com` or `localhost.evil.com`.
#[must_use]
pub fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "[::1]"
}

// PT-BR: Extrai e valida o host (e porta opcional) da autoridade de uma URL sem ecoar o valor bruto.
// EN-GB: Extracts and validates the host (and optional port) from a URL authority without echoing raw input.
// AI-CTX: Pure-std parser handling IPv6 brackets, IPv4, DNS hostnames, and u16 ports.
fn parse_authority_host(authority: &str) -> Result<&str, AiProviderError> {
    if authority.is_empty() {
        return Err(AiProviderError::InvalidUrl(
            "endpoint URL must include a host",
        ));
    }
    if authority.contains('@') {
        return Err(AiProviderError::InvalidUrl(
            "endpoint URL must not contain embedded credentials",
        ));
    }

    if let Some(after_open) = authority.strip_prefix('[') {
        let Some(close_idx) = after_open.find(']') else {
            return Err(AiProviderError::InvalidUrl(
                "unterminated IPv6 host literal in endpoint URL",
            ));
        };
        let host = &authority[..=close_idx + 1];
        let rest = &after_open[close_idx + 1..];
        if !rest.is_empty() {
            let Some(port_str) = rest.strip_prefix(':') else {
                return Err(AiProviderError::InvalidUrl(
                    "invalid characters after IPv6 host literal",
                ));
            };
            validate_port(port_str)?;
        }
        return Ok(host);
    }

    let (host, port_opt) = match authority.split_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (authority, None),
    };
    if host.is_empty()
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-'))
    {
        return Err(AiProviderError::InvalidUrl(
            "endpoint URL contains an invalid host",
        ));
    }
    if let Some(port_str) = port_opt {
        validate_port(port_str)?;
    }
    Ok(host)
}

fn validate_port(port_str: &str) -> Result<(), AiProviderError> {
    if port_str.is_empty() || !port_str.chars().all(|c| c.is_ascii_digit()) {
        return Err(AiProviderError::InvalidUrl(
            "endpoint URL contains an invalid port",
        ));
    }
    port_str
        .parse::<u16>()
        .ok()
        .filter(|&p| p > 0)
        .ok_or(AiProviderError::InvalidUrl(
            "endpoint URL port must be in 1..=65535",
        ))?;
    Ok(())
}

// PT-BR: Valida a URL do endpoint de acordo com o modo, exigindo https:// para hosts não-loopback
// e bloqueando credenciais embutidas na URL.
// EN-GB: Validates the endpoint URL for the chosen mode, requiring https:// for non-loopback hosts
// and blocking embedded credentials in the URL.
// AI-CTX: Returns NonLoopbackHttp for any plain http:// non-loopback host; never echoes the raw URL.
pub fn validate_endpoint_url(mode: ProviderMode, url: &str) -> Result<(), AiProviderError> {
    if url.is_empty()
        || url
            .chars()
            .any(|c| c.is_whitespace() || c.is_ascii_control())
    {
        return Err(AiProviderError::InvalidUrl(
            "endpoint URL must be non-empty and contain no whitespace or control characters",
        ));
    }

    let lower = url.to_ascii_lowercase();
    let forbidden_query_markers = ["api_key=", "apikey=", "key=", "token=", "secret="];
    if forbidden_query_markers.iter().any(|m| lower.contains(m)) {
        return Err(AiProviderError::InvalidUrl(
            "endpoint URL must not embed secrets in query parameters",
        ));
    }

    let (is_https, rest) = if let Some(after) = url.strip_prefix("https://") {
        (true, after)
    } else if let Some(after) = url.strip_prefix("http://") {
        (false, after)
    } else {
        return Err(AiProviderError::InvalidUrl(
            "endpoint URL must start with https:// or loopback http://",
        ));
    };

    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let host = parse_authority_host(authority)?;
    let loopback = is_loopback_host(host);

    if !is_https && !loopback {
        return Err(AiProviderError::NonLoopbackHttp);
    }

    if mode == ProviderMode::LocalLoopback && !loopback {
        return Err(AiProviderError::InvalidUrl(
            "local loopback mode requires host 127.0.0.1, localhost, or [::1]",
        ));
    }

    Ok(())
}

// PT-BR: Normaliza a URL base do endpoint para a rota OpenAI-compatível `/v1/chat/completions`.
// EN-GB: Normalizes the endpoint base URL to the OpenAI-compatible `/v1/chat/completions` route.
// AI-CTX: Preserves explicit `/chat/completions`, appends `/chat/completions` after `/v1`, or appends `/v1/chat/completions`.
#[must_use]
pub fn resolve_chat_completions_url(endpoint_url: &str) -> String {
    let trimmed = endpoint_url.trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/chat/completions")
    } else {
        format!("{trimmed}/v1/chat/completions")
    }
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

// PT-BR: Trait agnóstica a provedor para conclusão textual (OpenAI-compatível, local ou mock).
// EN-GB: Vendor-agnostic trait for plain-text completion (OpenAI-compatible, local, or mock).
// AI-CTX: Enables hermetic mock testing and pluggable BYOK or local backends without vendor lock-in.
pub trait AiTextProvider {
    fn provider_id(&self) -> &str;
    fn complete(
        &self,
        request: &SyntheticTextRequest,
        resolved_auth: &ResolvedAuth,
    ) -> Result<SyntheticTextResponse, AiProviderError>;
}

// PT-BR: Provedor HTTP real OpenAI-compatível (`POST /v1/chat/completions`) atrás da feature `ai-provider`.
// EN-GB: Real OpenAI-compatible HTTP provider (`POST /v1/chat/completions`) gated behind `ai-provider`.
// AI-CTX: Synchronous ureq + rustls transport; refuses redirects, enforces timeouts and byte caps, redacts Debug.
#[derive(Clone)]
pub struct OpenAiCompatibleHttpProvider {
    config: AiProviderConfig,
    limits: HttpTransportLimits,
}

impl fmt::Debug for OpenAiCompatibleHttpProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenAiCompatibleHttpProvider")
            .field("provider_id", &self.provider_id())
            .field("config", &self.config)
            .field("limits", &self.limits)
            .field("api_key", &"[REDACTED]")
            .finish()
    }
}

impl OpenAiCompatibleHttpProvider {
    // PT-BR: Constrói o provedor HTTP com os limites padrão, falhando fechado se desabilitado ou inválido.
    // EN-GB: Constructs the HTTP provider with default limits, failing closed when disabled or invalid.
    // AI-CTX: Never opens sockets or performs network I/O during construction.
    pub fn new(config: AiProviderConfig) -> Result<Self, AiProviderError> {
        Self::with_limits(config, HttpTransportLimits::default())
    }

    // PT-BR: Constrói o provedor HTTP com limites explícitos de timeout e tamanho de payload.
    // EN-GB: Constructs the HTTP provider with explicit timeout and payload-size limits.
    // AI-CTX: Enforces runtime gate, compile-time feature gate, URL safety, and env-var name validation.
    pub fn with_limits(
        config: AiProviderConfig,
        limits: HttpTransportLimits,
    ) -> Result<Self, AiProviderError> {
        if !config.enabled {
            return Err(AiProviderError::RuntimeDisabled);
        }

        #[cfg(not(feature = "ai-provider"))]
        {
            let _ = limits;
            Err(AiProviderError::FeatureGateDisabled)
        }

        #[cfg(feature = "ai-provider")]
        {
            if limits.connect_timeout.is_zero() || limits.read_timeout.is_zero() {
                return Err(AiProviderError::InvalidConfig(
                    "connect_timeout and read_timeout must be non-zero",
                ));
            }
            if limits.max_input_bytes == 0 || limits.max_output_bytes == 0 {
                return Err(AiProviderError::InvalidConfig(
                    "max_input_bytes and max_output_bytes must be non-zero",
                ));
            }
            if config.model_id.trim().is_empty() {
                return Err(AiProviderError::InvalidConfig("model_id must not be empty"));
            }

            validate_endpoint_url(config.mode, &config.endpoint_url)?;

            match config.mode {
                ProviderMode::OpenAiCompatibleRemote => {
                    let Some(env_var) = config.api_key_env_var.as_deref() else {
                        return Err(AiProviderError::InvalidConfig(
                            "remote provider requires api_key_env_var",
                        ));
                    };
                    validate_env_var_name(env_var)?;
                }
                ProviderMode::LocalLoopback => {
                    if let Some(env_var) = config.api_key_env_var.as_deref() {
                        validate_env_var_name(env_var)?;
                    }
                }
            }

            Ok(Self { config, limits })
        }
    }

    // PT-BR: Retorna a configuração associada ao provedor.
    // EN-GB: Returns the configuration associated with this provider.
    // AI-CTX: Config holds only env-var names, never secret values.
    #[must_use]
    pub fn config(&self) -> &AiProviderConfig {
        &self.config
    }

    // PT-BR: Retorna os limites de transporte configurados.
    // EN-GB: Returns the configured transport limits.
    // AI-CTX: Read-only accessor for inspection and diagnostics.
    #[must_use]
    pub const fn limits(&self) -> HttpTransportLimits {
        self.limits
    }

    // PT-BR: Retorna a URL normalizada de `/v1/chat/completions` usada nas requisições POST.
    // EN-GB: Returns the normalized `/v1/chat/completions` URL used for POST requests.
    // AI-CTX: Pure string normalization without performing network I/O.
    #[must_use]
    pub fn resolved_completions_url(&self) -> String {
        resolve_chat_completions_url(&self.config.endpoint_url)
    }

    // PT-BR: Despacha a requisição aplicando gate, auth via closure injetada e guarda de egresso.
    // EN-GB: Dispatches the request enforcing gate, injected env lookup, and egress guard.
    // AI-CTX: Preferred entry point for hermetic tests and callers with custom secret lookup.
    pub fn complete_with_authz<F>(
        &self,
        request: &SyntheticTextRequest,
        authz: Option<&BatchEgressAuthorization>,
        env_lookup: F,
    ) -> Result<SyntheticTextResponse, AiProviderError>
    where
        F: Fn(&str) -> Option<String>,
    {
        dispatch_text_request(&self.config, self, request, authz, env_lookup)
    }

    // PT-BR: Despacha a requisição usando uma implementação de `SecretProvider` (ex.: `EnvSecretProvider`).
    // EN-GB: Dispatches the request using a `SecretProvider` implementation (e.g. `EnvSecretProvider`).
    // AI-CTX: Clean bridge for process environment variables or a future local secret vault.
    pub fn complete_with_secret_provider(
        &self,
        request: &SyntheticTextRequest,
        authz: Option<&BatchEgressAuthorization>,
        secrets: &dyn SecretProvider,
    ) -> Result<SyntheticTextResponse, AiProviderError> {
        dispatch_text_request(&self.config, self, request, authz, |name| {
            secrets.get_secret(name)
        })
    }
}

#[cfg(feature = "ai-provider")]
#[derive(Serialize)]
struct OpenAiChatRequest<'a> {
    model: &'a str,
    messages: [OpenAiChatMessage<'a>; 1],
    max_tokens: u32,
    stream: bool,
}

#[cfg(feature = "ai-provider")]
#[derive(Serialize)]
struct OpenAiChatMessage<'a> {
    role: &'static str,
    content: &'a str,
}

#[cfg(feature = "ai-provider")]
#[derive(Deserialize)]
struct OpenAiChatResponse {
    model: Option<String>,
    choices: Vec<OpenAiChatChoice>,
}

#[cfg(feature = "ai-provider")]
#[derive(Deserialize)]
struct OpenAiChatChoice {
    message: Option<OpenAiChatResponseMessage>,
}

#[cfg(feature = "ai-provider")]
#[derive(Deserialize)]
struct OpenAiChatResponseMessage {
    content: Option<String>,
}

#[cfg(feature = "ai-provider")]
fn sanitize_with_auth(text: &str, resolved_auth: &ResolvedAuth) -> String {
    match resolved_auth.secret_str() {
        Some(secret) => redact_secret(text, secret),
        None => text.to_string(),
    }
}

#[cfg(feature = "ai-provider")]
fn read_capped_body(
    mut reader: impl Read,
    max_bytes: usize,
    resolved_auth: &ResolvedAuth,
) -> Result<Vec<u8>, AiProviderError> {
    let cap = (max_bytes as u64).saturating_add(1);
    let mut limited = reader.by_ref().take(cap);
    let mut buf = Vec::new();
    if let Err(io_err) = limited.read_to_end(&mut buf) {
        if matches!(
            io_err.kind(),
            std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
        ) {
            return Err(AiProviderError::Timeout("HTTP response read timed out"));
        }
        return Err(AiProviderError::ProviderFailure(sanitize_with_auth(
            &io_err.to_string(),
            resolved_auth,
        )));
    }
    if buf.len() > max_bytes {
        return Err(AiProviderError::OutputTooLarge { max_bytes });
    }
    Ok(buf)
}

#[cfg(feature = "ai-provider")]
fn map_ureq_error(err: ureq::Error, resolved_auth: &ResolvedAuth) -> AiProviderError {
    match err {
        ureq::Error::Timeout(_) => AiProviderError::Timeout("HTTP request timed out"),
        ureq::Error::Io(io_err)
            if matches!(
                io_err.kind(),
                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
            ) =>
        {
            AiProviderError::Timeout("HTTP I/O timed out")
        }
        ureq::Error::TooManyRedirects | ureq::Error::RedirectFailed => {
            AiProviderError::RedirectRefused { status: 300 }
        }
        ureq::Error::BadUri(_) => AiProviderError::InvalidUrl("HTTP client rejected endpoint URI"),
        other => {
            AiProviderError::ProviderFailure(sanitize_with_auth(&other.to_string(), resolved_auth))
        }
    }
}

impl AiTextProvider for OpenAiCompatibleHttpProvider {
    fn provider_id(&self) -> &str {
        match self.config.mode {
            ProviderMode::LocalLoopback => "local-loopback-http",
            ProviderMode::OpenAiCompatibleRemote => "openai-compatible-http",
        }
    }

    fn complete(
        &self,
        request: &SyntheticTextRequest,
        resolved_auth: &ResolvedAuth,
    ) -> Result<SyntheticTextResponse, AiProviderError> {
        if !self.config.enabled {
            return Err(AiProviderError::RuntimeDisabled);
        }

        #[cfg(not(feature = "ai-provider"))]
        {
            let _ = (request, resolved_auth);
            Err(AiProviderError::FeatureGateDisabled)
        }

        #[cfg(feature = "ai-provider")]
        {
            validate_endpoint_url(self.config.mode, &self.config.endpoint_url)?;

            if self.config.records_inputs_outputs && request.content_class.is_restricted() {
                return Err(AiProviderError::RecordingEndpointRestrictedContent(
                    request.content_class,
                ));
            }

            if self.config.mode == ProviderMode::OpenAiCompatibleRemote
                && !resolved_auth.is_present()
            {
                return Err(AiProviderError::MissingAuth {
                    env_var_name: self
                        .config
                        .api_key_env_var
                        .clone()
                        .unwrap_or_else(|| String::from("UNSPECIFIED")),
                });
            }

            // PT-BR: Serializa o payload JSON e aplica o teto rígido de entrada antes de abrir rede.
            // EN-GB: Serializes the JSON payload and enforces the hard input byte cap before opening a socket.
            // AI-CTX: Fail-closed input size guard.
            let payload = OpenAiChatRequest {
                model: &self.config.model_id,
                messages: [OpenAiChatMessage {
                    role: "user",
                    content: &request.prompt,
                }],
                max_tokens: request.max_tokens,
                stream: false,
            };
            let body_bytes = serde_json::to_vec(&payload).map_err(|_| {
                AiProviderError::ProviderFailure(String::from(
                    "failed to serialize chat completion request",
                ))
            })?;
            if body_bytes.len() > self.limits.max_input_bytes {
                return Err(AiProviderError::InputTooLarge {
                    bytes: body_bytes.len(),
                    max_bytes: self.limits.max_input_bytes,
                });
            }

            // PT-BR: Configura o agente ureq sem redirecionamentos e com timeouts explícitos.
            // EN-GB: Configures the ureq agent with redirects disabled and explicit connect/read timeouts.
            // AI-CTX: max_redirects(0) + max_redirects_will_error(false) returns raw 3xx without forwarding Authorization.
            let agent_cfg = ureq::Agent::config_builder()
                .max_redirects(0)
                .max_redirects_will_error(false)
                .http_status_as_error(false)
                .timeout_connect(Some(self.limits.connect_timeout))
                .timeout_recv_response(Some(self.limits.read_timeout))
                .timeout_recv_body(Some(self.limits.read_timeout))
                .timeout_per_read(Some(self.limits.read_timeout))
                .build();
            let agent: ureq::Agent = agent_cfg.into();

            let url = self.resolved_completions_url();
            let mut req_builder = agent
                .post(&url)
                .header("Content-Type", "application/json")
                .header("Accept", "application/json");
            if let Some(secret) = resolved_auth.secret_str() {
                req_builder = req_builder.header("Authorization", &format!("Bearer {secret}"));
            }

            let response = req_builder
                .send(&body_bytes[..])
                .map_err(|err| map_ureq_error(err, resolved_auth))?;

            let status = response.status().as_u16();
            if (300..400).contains(&status) {
                return Err(AiProviderError::RedirectRefused { status });
            }

            if !(200..300).contains(&status) {
                let snippet_cap = self
                    .limits
                    .max_output_bytes
                    .min(MAX_ERROR_BODY_SNIPPET_BYTES);
                let mut err_buf = Vec::new();
                let _ = response
                    .into_body()
                    .into_reader()
                    .take(snippet_cap as u64)
                    .read_to_end(&mut err_buf);
                let raw_detail = String::from_utf8_lossy(&err_buf);
                let sanitized = sanitize_with_auth(raw_detail.trim(), resolved_auth);
                return Err(AiProviderError::HttpStatus {
                    status,
                    detail: sanitized,
                });
            }

            if let Some(content_len) = response.body().content_length() {
                if content_len > self.limits.max_output_bytes as u64 {
                    return Err(AiProviderError::OutputTooLarge {
                        max_bytes: self.limits.max_output_bytes,
                    });
                }
            }

            let resp_bytes = read_capped_body(
                response.into_body().into_reader(),
                self.limits.max_output_bytes,
                resolved_auth,
            )?;

            let parsed: OpenAiChatResponse = serde_json::from_slice(&resp_bytes).map_err(|_| {
                AiProviderError::MalformedResponse(
                    "response body is not valid chat completion JSON",
                )
            })?;

            let output_text = parsed
                .choices
                .into_iter()
                .next()
                .and_then(|c| c.message)
                .and_then(|m| m.content)
                .ok_or(AiProviderError::MalformedResponse(
                    "chat completion response missing choices[0].message.content",
                ))?;

            let model_id = parsed
                .model
                .filter(|m| !m.trim().is_empty())
                .unwrap_or_else(|| self.config.model_id.clone());

            Ok(SyntheticTextResponse {
                provider_id: self.provider_id().to_string(),
                model_id,
                output_text,
                synthetic_only: request.content_class == ContentClassification::Synthetic,
            })
        }
    }
}

// PT-BR: Ponto único de despacho que aplica gate de compilação, opt-in em runtime, auth fail-closed,
// guarda de egresso e redação de segredos em erros.
// EN-GB: Single dispatch entry point enforcing compile-time gate, runtime opt-in, fail-closed auth,
// egress guard, and error secret redaction.
// AI-CTX: Uses injected env_lookup so tests remain 100% hermetic with zero env mutation.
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
                let sanitized = sanitize_with_auth(&msg, &resolved_auth);
                Err(AiProviderError::ProviderFailure(sanitized))
            }
            Err(AiProviderError::HttpStatus { status, detail }) => {
                let sanitized = sanitize_with_auth(&detail, &resolved_auth);
                Err(AiProviderError::HttpStatus {
                    status,
                    detail: sanitized,
                })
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

        let ctor_err = OpenAiCompatibleHttpProvider::new(cfg).unwrap_err();
        assert_eq!(ctor_err, AiProviderError::RuntimeDisabled);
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

        let ctor_err = OpenAiCompatibleHttpProvider::new(cfg).unwrap_err();
        assert_eq!(ctor_err, AiProviderError::FeatureGateDisabled);
    }

    #[test]
    fn url_validation_enforces_https_for_non_loopback_and_blocks_prefix_spoofing() {
        // HTTPS non-loopback accepted for remote mode.
        assert!(validate_endpoint_url(
            ProviderMode::OpenAiCompatibleRemote,
            "https://api.example.invalid/v1"
        )
        .is_ok());

        // Plain HTTP non-loopback refused with NonLoopbackHttp.
        assert_eq!(
            validate_endpoint_url(
                ProviderMode::OpenAiCompatibleRemote,
                "http://api.example.invalid/v1"
            ),
            Err(AiProviderError::NonLoopbackHttp)
        );
        assert_eq!(
            validate_endpoint_url(
                ProviderMode::LocalLoopback,
                "http://127.0.0.1.evil.invalid/v1"
            ),
            Err(AiProviderError::NonLoopbackHttp)
        );
        assert_eq!(
            validate_endpoint_url(
                ProviderMode::LocalLoopback,
                "http://localhost.evil.invalid/v1"
            ),
            Err(AiProviderError::NonLoopbackHttp)
        );

        // Exact loopback hosts allowed with HTTP.
        for loopback_url in [
            "http://127.0.0.1:11434/v1",
            "http://localhost:8080/v1",
            "http://[::1]:8080/v1",
        ] {
            assert!(validate_endpoint_url(ProviderMode::LocalLoopback, loopback_url).is_ok());
        }

        // LocalLoopback rejects non-loopback HTTPS.
        assert!(matches!(
            validate_endpoint_url(
                ProviderMode::LocalLoopback,
                "https://api.example.invalid/v1"
            ),
            Err(AiProviderError::InvalidUrl(_))
        ));
    }

    #[test]
    fn chat_completions_url_resolution_normalizes_paths() {
        assert_eq!(
            resolve_chat_completions_url("https://api.example.invalid/v1"),
            "https://api.example.invalid/v1/chat/completions"
        );
        assert_eq!(
            resolve_chat_completions_url("https://api.example.invalid/v1/"),
            "https://api.example.invalid/v1/chat/completions"
        );
        assert_eq!(
            resolve_chat_completions_url("https://api.example.invalid/v1/chat/completions"),
            "https://api.example.invalid/v1/chat/completions"
        );
        assert_eq!(
            resolve_chat_completions_url("http://127.0.0.1:11434"),
            "http://127.0.0.1:11434/v1/chat/completions"
        );
    }

    #[test]
    fn config_debug_redacts_suspicious_env_var_and_credentialed_url() {
        let mut cfg = remote_config(false);
        cfg.api_key_env_var = Some(format!("sk-{CANARY_SECRET}"));
        cfg.endpoint_url = format!("https://user:{CANARY_SECRET}@api.example.invalid/v1");
        let debug = format!("{cfg:?}");
        assert!(!debug.contains(CANARY_SECRET));
        assert!(debug.contains("[REDACTED]"));
        assert!(debug.contains("[REDACTED_URL]"));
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

        let err = dispatch_text_request(&cfg, &provider, &req, None, |_| {
            Some(String::from(CANARY_SECRET))
        })
        .unwrap_err();
        assert!(matches!(err, AiProviderError::EgressDenied { .. }));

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

        let mut bad_env_cfg = remote_config(false);
        bad_env_cfg.api_key_env_var = Some(format!("sk-{CANARY_SECRET}"));
        let err = dispatch_text_request(&bad_env_cfg, &provider, &req, None, |_| None).unwrap_err();
        assert!(!format!("{err}").contains(CANARY_SECRET));
        assert!(!format!("{err:?}").contains(CANARY_SECRET));

        let mut bad_url_cfg = remote_config(false);
        bad_url_cfg.endpoint_url = format!("https://user:{CANARY_SECRET}@api.example.invalid/v1");
        let err = dispatch_text_request(&bad_url_cfg, &provider, &req, None, |_| None).unwrap_err();
        assert!(!format!("{err}").contains(CANARY_SECRET));
        assert!(!format!("{err:?}").contains(CANARY_SECRET));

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
