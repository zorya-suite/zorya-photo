# Matriz de Features (`zorya-photo`)

Todas as features opcionais em `Cargo.toml` permanecem **desligadas por padrão** (`default = []`). Esta matriz documenta o comportamento esperado em ambos os estados e a evidência de teste existente no repositório.

| Feature Cargo | Padrão | Estado desligado (default-off) | Estado ligado (opt-in) | Gate em runtime | Evidência de teste |
| --- | --- | --- | --- | --- | --- |
| `ml-eyes` | OFF | Sem dependência `tract-onnx`; `analyze_with_fallback` opera com anotações manuais/fallback determinístico. | Compila `TractEyeAnalyzer` para inferência ONNX local quando habilitado explicitamente (`--features ml-eyes`). | Não há inferência automática sem modelo local e verificação SHA-256. | `tests/synthetic_offline_gates.rs`, `tests/eyes_pose_contract.rs` |
| `layer2-ort` | OFF | Sem dependência `ort`; `is_layer2_ort_compiled() == false` e `Layer2AnalysisConfig::default().enabled == false`. | Expõe `run_layer2_ort_pipeline` e `OrtLayer2SessionGuard` (`--features layer2-ort`), ainda exigindo opt-in em runtime. | `Layer2AnalysisConfig::enabled == false` por padrão; fail-closed. | `tests/synthetic_offline_gates.rs`, `tests/layer2_face_pose.rs`, `tests/synthetic_e2e_validation.rs` |
| `retouch-ai-suggestions` | OFF | Sugestões de IA de retoque desabilitadas; pipeline `retouch.rs` executa apenas ajustes determinísticos e reversíveis. | Habilita compilação do gate de sugestões de IA (`--features retouch-ai-suggestions`). | Gate de sugestões permanece desligado por padrão. | `tests/retouch.rs`, `tests/synthetic_e2e_validation.rs` |
| `ai-provider` | OFF | Sem dependência `ureq`; `is_ai_provider_feature_enabled() == false` e `AiProviderConfig::default().enabled == false`. | Compila `OpenAiCompatibleHttpProvider` (`--features ai-provider`), mas bloqueia egress sem configuração explícita e autorização. | `AiProviderConfig::enabled == false` por padrão; fail-closed. | `tests/synthetic_offline_gates.rs`, `tests/ai_provider.rs`, `tests/synthetic_e2e_validation.rs` |
| `colab-offload` | OFF | `is_colab_offload_feature_enabled() == false`; apenas `DisabledColabWorker`/`DryRunColabWorker` locais. | Habilita o contrato de worker Colab (`--features colab-offload`), ainda dependente de consentimento e manifest válido. | Consentimento explícito obrigatório; fail-closed. | `tests/synthetic_offline_gates.rs`, `tests/colab_offload.rs` |

## Escopo sintético offline (catálogo, CSV e publicação)

- **CSV sintético sem foto**: `render_selection_csv` e `write_selection_csv` serializam `SelectionReport` determinístico em RFC 4180 com neutralização de fórmulas (`neutralize_csv_formula`), mesmo quando a entrada não possui arquivo de foto/preview em disco (`focus_score: None`).
- **Regressão de dHash**: `compute_dhash_64` e `hamming_distance_u64` são testados com buffer idêntico (distância `0`), variação mínima (`<= DEFAULT_MAX_DHASH_DISTANCE`, `10`), buffer distinto/invertido (`> DEFAULT_MAX_DHASH_DISTANCE`), buffer constante (`0`), dimensões positivas menores que `9x8` (`8x8` retorna `Some(0)`, conforme contrato de `downsample_luma_area`) e dimensões zero/tamanho incompatível (`None`).
- **Garantias**: zero fotos reais, zero dados pessoais, zero arquivos binários de imagem e zero chamadas de rede.

## Como verificar

```bash
cargo test --test synthetic_offline_gates
cargo test
cargo clippy --all-targets
cargo build
```
