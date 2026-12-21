# Zorya Pluggable AI Provider — Security-First Specification

**Status:** Active (Increment 2 — real pluggable HTTP provider behind default-off `ai-provider` feature gate; local-mock tests only)  
**Crate:** `zorya-photo`  
**Feature Gate:** `ai-provider` *(disabled by default; `default = []`)*  
**Optional Dependency:** `ureq = "3"` (`default-features = false, features = ["rustls"]`, synchronous, zero async runtime, `MIT OR Apache-2.0`; compiled **only** when `--features ai-provider` is enabled)  
**License:** `MIT OR Apache-2.0`

---

## 1. Goal & Scope

Provide a minimal, pure-Rust, vendor-agnostic AI provider behind an opt-in Cargo feature so Pedro can enable either:

- **Bring-your-own-key (BYOK) remote OpenAI-compatible provider** (`POST /v1/chat/completions`, plain text) over `https://`, or
- **Local loopback inference** (`http://127.0.0.1`, `http://localhost`, or `http://[::1]`), optionally keyless when explicitly configured as `ProviderMode::LocalLoopback`.

Default builds (`default = []`) add **zero** HTTP dependencies and remain completely offline. Tests and CI use **only** a local loopback mock (`std::net::TcpListener` on `127.0.0.1:0`) with zero real keys and zero external network calls.

---

## 2. Default-Off Gate & Explicit Opt-In

1. **Compile-time gate:** Cargo feature `ai-provider` is **off by default** (`default = []`). Without `--features ai-provider`, both `OpenAiCompatibleHttpProvider::new` and `dispatch_text_request` fail closed with `AiProviderError::FeatureGateDisabled` and make zero network attempts.
2. **Runtime opt-in:** `AiProviderConfig::default()` sets `enabled: false`. Even when compiled with `--features ai-provider`, construction and dispatch fail closed with `AiProviderError::RuntimeDisabled` unless the caller explicitly sets `enabled: true`.

---

## 3. Authentication, Secret Sources & Hygiene

- **Environment variables only in config:** `AiProviderConfig` stores **only the environment-variable name** (`api_key_env_var: Option<String>` matching `[A-Z_][A-Z0-9_]*`), never the secret value.
- **Local secret provider abstraction:** `SecretProvider` decouples secret lookup from configuration. `EnvSecretProvider` reads exclusively from process environment variables (`std::env::var`), and a local vault implementation can plug into `SecretProvider` later without changing config structs.
- **No secrets in repo, logs, errors, or `Debug`:**
  - Keys are never stored in the repository, config files, or tests.
  - Raw key prefixes (e.g. `sk-`, `nvapi-`, `AIza`, `ghp_`, `Bearer `) and credentialed URLs (`user:pass@host`, `?api_key=`, `?token=`, `?secret=`) are rejected with static error messages that never echo the rejected input.
  - `AiProviderConfig`, `OpenAiCompatibleHttpProvider`, and `ResolvedAuth` implement redacted `Debug` (`[REDACTED]` / `[REDACTED_URL]`).
  - `OpenAiCompatibleHttpProvider` and `dispatch_text_request` redact any resolved secret string from `AiProviderError::HttpStatus` and `AiProviderError::ProviderFailure` before returning.
- **Fail closed:** Missing, empty, or whitespace-only credentials for a remote endpoint return `AiProviderError::MissingAuth` before opening any socket. Local loopback may be keyless only when `mode == ProviderMode::LocalLoopback` and `api_key_env_var == None`.

---

## 4. Transport Safety, Timeouts & Hard Byte Caps

`OpenAiCompatibleHttpProvider` enforces the following transport invariants:

| Guard | Rule / Default | Error Variant |
| --- | --- | --- |
| **Scheme / Host** | `https://` required for any non-loopback host; `http://` allowed **only** for exact hosts `127.0.0.1`, `localhost`, or `[::1]` (prefix spoofing such as `127.0.0.1.evil.invalid` is rejected) | `AiProviderError::NonLoopbackHttp` / `AiProviderError::InvalidUrl` |
| **Route normalization** | Preserves explicit `/chat/completions`, appends `/chat/completions` to `/v1`, or appends `/v1/chat/completions` to a base URL | — |
| **Redirects** | Disabled (`max_redirects(0)`); any `3xx` status is refused immediately without forwarding `Authorization` | `AiProviderError::RedirectRefused { status }` |
| **Connect timeout** | Explicit default `5_000 ms` (`DEFAULT_CONNECT_TIMEOUT_MS`), configurable via `HttpTransportLimits` | `AiProviderError::Timeout` |
| **Read timeout** | Explicit default `30_000 ms` (`DEFAULT_READ_TIMEOUT_MS`), applied to response headers and body reads | `AiProviderError::Timeout` |
| **Input byte cap** | Hard cap `65_536` bytes (`DEFAULT_MAX_INPUT_BYTES`) on serialized JSON body, checked **before** opening any socket | `AiProviderError::InputTooLarge { bytes, max_bytes }` |
| **Output byte cap** | Hard cap `131_072` bytes (`DEFAULT_MAX_OUTPUT_BYTES`) enforced via `Content-Length` check and capped `Read::take(max + 1)` reader (never unbounded) | `AiProviderError::OutputTooLarge { max_bytes }` |
| **HTTP status errors** | Any non-2xx / non-3xx status returns status + capped, secret-redacted error snippet | `AiProviderError::HttpStatus { status, detail }` |
| **Response parsing** | Validates OpenAI-compatible JSON (`choices[0].message.content`) | `AiProviderError::MalformedResponse` |

---

## 5. How Pedro Enables It Locally (BYOK & Local Loopback Examples)

### A. Remote OpenAI-Compatible Endpoint (BYOK via Environment Variable)

1. Export your own API key in your local shell (never commit it to the repo or a config file):
   ```bash
   export ZORYA_AI_API_KEY="<your-local-key>"
   ```
2. Build with the opt-in Cargo feature:
   ```bash
   cargo build --features ai-provider
   ```
3. Configure `AiProviderConfig` with `enabled: true` and the environment-variable **name** only:
   ```rust
   use zorya_photo::{
       AiProviderConfig, ContentClassification, EnvSecretProvider,
       OpenAiCompatibleHttpProvider, ProviderMode, SyntheticTextRequest,
   };

   let config = AiProviderConfig {
       enabled: true,
       mode: ProviderMode::OpenAiCompatibleRemote,
       endpoint_url: String::from("https://integrate.api.nvidia.com/v1"),
       model_id: String::from("nvidia/nemotron-3-ultra-550b-a55b"),
       api_key_env_var: Some(String::from("ZORYA_AI_API_KEY")),
       records_inputs_outputs: true, // keep true for any hosted trial/recording endpoint
   };

   let provider = OpenAiCompatibleHttpProvider::new(config)?;
   let request = SyntheticTextRequest {
       request_id: String::from("req-001"),
       prompt: String::from("Summarize public camera focus terminology."),
       max_tokens: 128,
       content_class: ContentClassification::Public,
       batch_id: None,
   };
   let response = provider.complete_with_secret_provider(&request, None, &EnvSecretProvider)?;
   ```

### B. Local Loopback Endpoint (Keyless Local Server)

For a local OpenAI-compatible server listening on loopback (e.g. `127.0.0.1:11434`):

```rust
use zorya_photo::{
    AiProviderConfig, ContentClassification, EnvSecretProvider,
    OpenAiCompatibleHttpProvider, ProviderMode, SyntheticTextRequest,
};

let config = AiProviderConfig {
    enabled: true,
    mode: ProviderMode::LocalLoopback,
    endpoint_url: String::from("http://127.0.0.1:11434/v1"),
    model_id: String::from("local-model"),
    api_key_env_var: None, // keyless allowed only in LocalLoopback mode
    records_inputs_outputs: false,
};

let provider = OpenAiCompatibleHttpProvider::new(config)?;
let response = provider.complete_with_secret_provider(&request, None, &EnvSecretProvider)?;
```

---

## 6. Privacy & Egress Guard

- **Restricted data classes:** `ClientPhoto`, `ExifGpsMetadata`, `PersonalData`, and `SensitiveWorkData` **never leave the machine** without exact, explicit per-batch authorization (`BatchEgressAuthorization` with `explicit_operator_opt_in: true`, exact matching non-empty `batch_id`, and the specific `ContentClassification` listed in `allowed_content_classes`).
- **Hosted trial / recording endpoints:** Any endpoint flagged `records_inputs_outputs: true` (the safe default on `AiProviderConfig::default()`) is **strictly restricted to `Public` or `Synthetic` content**. Restricted data classes are denied unconditionally even if a `BatchEgressAuthorization` is supplied.
- **Local loopback:** Non-recording local loopback endpoints keep data on the local machine.

---

## 7. NVIDIA Nemotron 3 Ultra Audit — Confirmed vs. Unconfirmed

| Status | Item | Details |
| --- | --- | --- |
| **Confirmed** | Model ID | `nvidia/nemotron-3-ultra-550b-a55b` |
| **Confirmed** | Context window | 1M context |
| **Confirmed** | Endpoint protocol | OpenAI-compatible endpoint |
| **Confirmed** | Tier indicator | Free-endpoint trial badge |
| **Confirmed** | Model licence | `OpenMDW-1.1` |
| **Confirmed** | Privacy notice | Official privacy notice states that inputs/outputs are recorded to provide the trial and improve NVIDIA products including AI models |
| **Unconfirmed** | Numeric free-tier rate limits | Not confirmed; do **not** state any numeric RPM/TPM/RPD/quota limit as fact |
| **Unconfirmed** | Trial-terms clauses | Exact legal terms, retention window, and opt-out scope are not confirmed |
| **Unconfirmed** | Open Code local CLI telemetry | Telemetry behaviour of Open Code local CLI when configured with a custom provider is not confirmed |

Because the official privacy notice confirms that hosted trial inputs/outputs are recorded, any future use of that hosted trial endpoint **must** set `records_inputs_outputs: true` and remain restricted to `Public` or `Synthetic` content only.

---

## 8. Future Manual Open Code Boundary Note

- Open Code is **not** installed, connected, or configured in this increment.
- If Pedro chooses to use Open Code later, he will configure it manually himself via Open Code's connect flow or local config file referencing an environment variable name (never a hardcoded key), while respecting the privacy and egress boundaries in Sections 3–7.
