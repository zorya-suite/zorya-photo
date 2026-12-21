# Zorya Pluggable AI Provider — Security-First Specification

**Status:** Active (Increment 1 — contract, default-off gate, and egress guard; no live HTTP calls)  
**Crate:** `zorya-photo`  
**Feature Gate:** `ai-provider` *(disabled by default; `default = []`)*  
**License:** `MIT OR Apache-2.0`

---

## 1. Goal & Scope

Provide a minimal, pure-Rust, vendor-agnostic AI provider contract so Pedro can later enable either:

- **Bring-your-own-key (BYOK) remote OpenAI-compatible provider** over `https://`, or
- **Local loopback inference** (`http://127.0.0.1`, `http://localhost`, or `http://[::1]`).

This increment adds **zero** HTTP client or heavy dependencies and performs **zero** live external network calls. All request/response types in the skeleton are synthetic text payloads only.

---

## 2. Default-Off Gate & Explicit Opt-In

1. **Compile-time gate:** Cargo feature `ai-provider` is **off by default** (`default = []`). Without `--features ai-provider`, dispatch fails closed with `AiProviderError::FeatureGateDisabled`.
2. **Runtime opt-in:** `AiProviderConfig::default()` sets `enabled: false`. Even when compiled with `--features ai-provider`, dispatch fails closed with `AiProviderError::RuntimeDisabled` unless the caller explicitly sets `enabled: true`.

---

## 3. Authentication & Security-First Rules

- **Environment variables only:** API keys are supplied exclusively by the user via environment variables. `AiProviderConfig` stores **only the environment-variable name** (`api_key_env_var: Option<String>` matching `[A-Z_][A-Z0-9_]*`), never the secret value.
- **No secrets in repo, logs, or errors:**
  - Keys are never stored in the repository, config files, or tests.
  - Raw key prefixes (e.g. `sk-`, `nvapi-`, `AIza`, `ghp_`, `Bearer `) and credentialed URLs (`user:pass@host`, `?api_key=`, `?token=`, `?secret=`) are rejected with static error messages that never echo the rejected input.
  - `ResolvedAuth` keeps the resolved secret private and implements a redacted `Debug` (`[REDACTED]`).
  - `dispatch_text_request` redacts any resolved secret string from `AiProviderError::ProviderFailure` before returning, ensuring neither `Display` nor `Debug` leaks secrets.
- **Fail closed:** Any missing, empty, or whitespace-only environment variable, invalid endpoint URL, empty `model_id`, or disabled gate denies the request immediately before invoking any provider.

---

## 4. Privacy & Egress Guard

- **Restricted data classes:** `ClientPhoto`, `ExifGpsMetadata`, `PersonalData`, and `SensitiveWorkData` **never leave the machine** without exact, explicit per-batch authorization (`BatchEgressAuthorization` with `explicit_operator_opt_in: true`, exact matching non-empty `batch_id`, and the specific `ContentClassification` listed in `allowed_content_classes`).
- **Hosted trial / recording endpoints:** Any endpoint flagged `records_inputs_outputs: true` (the safe default on `AiProviderConfig::default()`) is **strictly restricted to `Public` or `Synthetic` content**. Restricted data classes are denied unconditionally even if a `BatchEgressAuthorization` is supplied.
- **Local loopback:** Non-recording local loopback endpoints keep data on the local machine.

---

## 5. NVIDIA Nemotron 3 Ultra Audit — Confirmed vs. Unconfirmed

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

## 6. Future Manual Open Code Boundary Note

- Open Code is **not** installed, connected, or configured in this increment.
- If Pedro chooses to use Open Code later, he will configure it manually himself via Open Code's connect flow or local config file referencing an environment variable name (never a hardcoded key), while respecting the privacy and egress boundaries in Sections 3–5.
