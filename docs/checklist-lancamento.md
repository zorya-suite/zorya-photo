# Checklist de Pré-Lançamento (35 Itens) e Inventário Técnico — `zorya-photo`

> **Aviso Legal Obrigatório:** Este documento é um levantamento técnico e organizacional interno do repositório `zorya-suite/zorya-photo`. **Este documento não constitui consultoria jurídica**, não atesta conformidade legal definitiva e **exige revisão e aprovação por advogado habilitado**, além das definições comerciais e institucionais pelo responsável (Pedro), antes de qualquer lançamento público ou comercial.

---

## 1. Resumo Quantitativo da Auditoria

| Status | Quantidade | Critério |
| --- | ---: | --- |
| `Já existe` | 14 | Comprovado diretamente por arquivo, módulo, manifesto Cargo ou teste automatizado no repositório |
| `Falta` | 0 | Ausência verificada de item aplicável ainda não implementado |
| `Não se aplica` | 13 | Verificado como não aplicável à arquitetura atual (CLI/biblioteca local sem contas, cobrança, servidor web ou rastreadores) |
| `Aguardando aprovação` | 8 | Depende de aprovação de texto/regra comercial por Pedro e/ou revisão por advogado habilitado |
| **Total** | **35** | **100% dos itens auditados** |

---

## 2. Auditoria dos 35 Itens

### Bloco 1: Dados e Privacidade (LGPD, Marco Civil, ECA Digital)

| # | Item | Status | Evidência no repositório | Próximo passo / Bloqueio |
| --- | --- | --- | --- | --- |
| 01 | Política de Privacidade acessível e em linguagem simples | `Aguardando aprovação` | Rascunho técnico criado em `docs/PRIVACIDADE_RASCUNHO.md` com placeholders explícitos | Aprovação de dados institucionais por Pedro e revisão por advogado habilitado |
| 02 | Termos de Uso com caixa "Li e aceito" desmarcada por padrão | `Aguardando aprovação` | Rascunho criado em `docs/TERMOS_DE_USO_RASCUNHO.md`; CLI local não possui tela de cadastro web (`src/main.rs`) | Revisão jurídica do rascunho; implementar checkbox desmarcado caso haja portal/cadastro futuro |
| 03 | Aceite registrado de forma auditável (data/hora, versão do termo, ID do usuário) | `Não se aplica` | Ausência de contas de usuário, login ou banco de dados de usuários (`Cargo.toml`, `src/lib.rs`, `src/main.rs`) | Reavaliar somente se houver criação de contas/portal online |
| 04 | Aviso de cookies com bloqueio prévio | `Não se aplica` | Zero cookies, zero analytics e zero scripts de rastreamento; `src/viewer.rs` e `src/delivery.rs` geram HTML estático 100% offline (`delivery.rs` só usa `window.localStorage` mediante opt-in explícito via `#storage-consent`, desmarcado por padrão) | Nenhuma ação necessária enquanto não houver rastreadores |
| 05 | Consentimento separado (opt-in) para marketing e descadastro fácil | `Não se aplica` | Não há envio de e-mails, campanhas, formulários ou base de contatos no repositório (`src/`, `Cargo.toml`) | Reavaliar caso haja captação de leads/marketing |
| 06 | Política de retenção e descarte de dados definida e documentada | `Aguardando aprovação` | Funcionamento local documentado em `docs/PRIVACIDADE_RASCUNHO.md`, `src/raw_meta.rs` (somente leitura) e `src/delivery.rs` (`strip_jpeg_metadata`) | Aprovar `[PENDENTE: POLÍTICA DE RETENÇÃO APROVADA]` e revisar com advogado |
| 07 | Visualização e exportação de dados pessoais pelo cliente | `Não se aplica` | Não existem contas de cliente ou armazenamento remoto de dados pessoais (`src/lib.rs`, `src/main.rs`) | Reavaliar somente se houver contas de usuário |
| 08 | Solicitação e execução de exclusão de dados pelo cliente | `Não se aplica` | Não existem contas de cliente ou banco de dados remoto no repositório | Reavaliar somente se houver contas de usuário |
| 09 | Verificação de idade e consentimento dos pais/responsáveis (LGPD / ECA Digital) | `Não se aplica` | Ferramenta CLI/biblioteca local sem cadastro, coleta online ou perfilamento de usuários | Reavaliar se houver serviço online acessível a menores |
| 10 | Contratos de tratamento de dados (DPA) com operadores/fornecedores | `Não se aplica` | Execução padrão estritamente local sem operadores/fornecedores externos (`default = []` em `Cargo.toml`) | Caso operador use `--features ai-provider` com terceiro, validar DPA com o provedor escolhido |
| 11 | Lista pública de empresas/subprocessadores que recebem dados | `Não se aplica` | Nenhum subprocessador recebe dados na execução padrão local (`src/ai_provider.rs` desligado por padrão) | Atualizar somente se houver subprocessadores hospedados |
| 12 | Minimização de dados (não coletar ou persistir dado/metadado sem uso real) | `Já existe` | `src/raw_meta.rs` lê apenas metadados necessários; `src/delivery.rs` (`strip_jpeg_metadata`) remove EXIF/GPS/XMP/IPTC/COM; validado em `tests/contract_privacy_hardening.rs` | Manter cobertura de testes em novos fluxos |

### Bloco 2: Consumidor, Transparência e Comércio Eletrônico (CDC, Decreto 7.962/2013, Marco Civil)

| # | Item | Status | Evidência no repositório | Próximo passo / Bloqueio |
| --- | --- | --- | --- | --- |
| 13 | Política de reembolso com direito de arrependimento de 7 dias | `Não se aplica` | Não há venda, checkout ou cobrança no código; placeholder em `docs/TERMOS_DE_USO_RASCUNHO.md` | Definir `[PENDENTE: POLÍTICA DE REEMBOLSO APROVADA]` se houver comercialização |
| 14 | Cancelamento fácil e sem fricção | `Não se aplica` | Não há assinatura ou serviço recorrente no repositório (`Cargo.toml`, `src/`) | Definir `[PENDENTE: REGRA DE CANCELAMENTO APROVADA]` se houver assinatura |
| 15 | Transparência de preços sem taxa escondida | `Não se aplica` | Não há preços, checkout ou fluxo de pagamento no repositório | Definir `[PENDENTE: POLÍTICA DE PREÇOS APROVADA]` se houver venda |
| 16 | Ausência de cronômetro falso (falsa urgência) | `Já existe` | Verificado em `src/viewer.rs` e `src/delivery.rs`: nenhum cronômetro regressivo ou elemento de falsa urgência | Manter em futuras telas |
| 17 | Ausência de avaliações ou depoimentos falsos | `Já existe` | Verificado em `src/viewer.rs`, `src/delivery.rs` e `README.md`: zero avaliações ou depoimentos fictícios | Manter em futuras telas |
| 18 | Ausência de dark patterns na interface | `Já existe` | `src/viewer.rs` e `src/delivery.rs` oferecem seleção reversível, botão `Reset` claro e exportação direta `Download selections.json` | Manter em futuras telas |
| 19 | Identificação do fornecedor: CNPJ/CPF e razão social | `Aguardando aprovação` | Placeholders `[PENDENTE: CNPJ APROVADO]` e `[PENDENTE: RAZÃO SOCIAL APROVADA]` em `docs/PRIVACIDADE_RASCUNHO.md` e `docs/TERMOS_DE_USO_RASCUNHO.md` | Pedro fornecer CNPJ/CPF e razão social aprovados |
| 20 | Endereço físico e eletrônico | `Aguardando aprovação` | Placeholders `[PENDENTE: ENDEREÇO APROVADO]` e `[PENDENTE: CONTATO APROVADO]` nos rascunhos | Pedro fornecer endereço oficial aprovado |
| 21 | Canal de contato e atendimento visível | `Aguardando aprovação` | Placeholder `[PENDENTE: CONTATO APROVADO]` nos rascunhos | Pedro definir canal oficial de atendimento |
| 22 | Promessa de disponibilidade (SLA / tempo no ar) cumprível | `Aguardando aprovação` | Placeholder `[PENDENTE: SLA APROVADO]` em `docs/TERMOS_DE_USO_RASCUNHO.md`; software atual é CLI local sem serviço hospedado | Definir apenas se houver serviço online |
| 23 | Guarda de registros de acesso e segurança básica (Marco Civil) | `Já existe` | `src/ai_provider.rs` (`rustls`, `redact_secret`, leitura via nome de env var); `tests/contract_privacy_hardening.rs` (auditoria estática de segredos); escrita atômica sem sobrescrita (`src/raw_meta.rs`, `src/delivery.rs`, `src/lab_export.rs`) | Manter auditoria estática no CI |

### Bloco 3: Acessibilidade e Inclusão (Lei Brasileira de Inclusão — LBI)

| # | Item | Status | Evidência no repositório | Próximo passo / Bloqueio |
| --- | --- | --- | --- | --- |
| 24 | Contraste adequado de cores em textos, links e botões | `Já existe` | `src/viewer.rs` e `src/delivery.rs` usam tema escuro `#e6e8ec`/`#b4bac6` em `#0f1115`/`#171b22` e `@media print` `#111827` em `#ffffff` | Manter verificação de contraste em novas UIs |
| 25 | Texto alternativo (`alt`) em imagens e `aria-label` em ícones interativos | `Já existe` | `src/viewer.rs` (`alt="Preview for ..."`, `aria-label` em busca/filtro) e `src/delivery.rs` (`alt="..."`, `aria-pressed`, `aria-label`, `aria-live="polite"`) | Manter em novos componentes |
| 26 | Navegação completa por teclado e indicador de foco visível | `Já existe` | Controles HTML nativos (`<input>`, `<select>`, `<button>`), `skip-link` para `#main-content`, `prefers-reduced-motion` e regra CSS `:focus-visible { outline: 2px solid #93c5fd; outline-offset: 2px; }` em `src/viewer.rs` e `src/delivery.rs` | Testar manualmente com teclado em navegador antes do lançamento |
| 27 | Semântica HTML, rótulos (`<label>`) em formulários e legibilidade/responsividade com zoom | `Já existe` | `<meta name="viewport" content="width=device-width, initial-scale=1">`, `<header>`, `<main>`, `<section>`, `<article>`, `<footer>`, `<label>`/`aria-label` e CSS Grid responsivo em `src/viewer.rs` e `src/delivery.rs` | Manter semântica em futuras telas |

### Bloco 4: Licenças, Propriedade Intelectual, IA e Governança

| # | Item | Status | Evidência no repositório | Próximo passo / Bloqueio |
| --- | --- | --- | --- | --- |
| 28 | Licenças de imagens, vídeos e ilustrações verificadas | `Não se aplica` | Nenhum arquivo de imagem, vídeo ou ilustração é distribuído no repositório (verificado em toda a árvore de arquivos) | Registrar licença caso ativos visuais sejam adicionados |
| 29 | Licenças de fontes tipográficas verificadas | `Não se aplica` | Nenhuma fonte tipográfica empacotada; `src/viewer.rs` e `src/delivery.rs` usam apenas `system-ui, -apple-system, sans-serif` | Registrar licença caso fontes web sejam adicionadas |
| 30 | Licenças de código aberto e dependências auditadas | `Já existe` | Projeto licenciado sob `MIT OR Apache-2.0` (`Cargo.toml`, `LICENSE-MIT`, `LICENSE-APACHE`); inventário de 182 pacotes auditado via `cargo metadata --all-features` na Seção 3 (dependências em `Cargo.toml` inalteradas desde `fa0732f`; PR #47 adicionou apenas a feature `colab-offload = []` sem novas dependências) | Reexecutar `cargo metadata --all-features --locked` no release e submeter a revisão jurídica |
| 31 | Proibição de logos ou marcas de clientes/parceiros sem autorização expressa | `Já existe` | Zero logos ou marcas de clientes/parceiros no repositório; regra explícita em `docs/TERMOS_DE_USO_RASCUNHO.md` | Manter governança de marca |
| 32 | Auditoria de SDKs, analytics e rastreadores de terceiros | `Já existe` | Zero SDKs de analytics ou rastreadores; `src/perf_harness.rs` é exclusivamente local/offline sem rede; cliente HTTP opcional `ureq` (`rustls`) atrás da feature `ai-provider` desligada por padrão (`Cargo.toml`, `src/ai_provider.rs`) | Manter inventário atualizado a cada nova dependência |
| 33 | Não treinar IA com dados de clientes sem autorização expressa | `Já existe` | `src/ai_provider.rs` (`check_egress_policy` bloqueia dados restritos e endpoints que gravam entradas/saídas); `src/retouch.rs` bloqueia upload por padrão; avisos em `src/lightroom_ai.rs` e `src/layer2_face_pose.rs` | Manter invariantes em `tests/contract_privacy_hardening.rs` |
| 34 | Aviso transparente do que foi gerado ou assistido por IA | `Já existe` | `render_lightroom_ai_report_text` (`src/lightroom_ai.rs`) e `render_layer2_report_text` (`src/layer2_face_pose.rs`) exibem `Notice:` explícito; documentado em `docs/TERMOS_DE_USO_RASCUNHO.md` e `docs/SPEC_LAYER2_FACE_POSE.md` | Revisar clareza da redação com advogado |
| 35 | Revisão jurídica por advogado habilitado antes do lançamento | `Aguardando aprovação` | Rascunhos e inventário preparados para revisão | Submeter `docs/checklist-lancamento.md`, `docs/PRIVACIDADE_RASCUNHO.md` e `docs/TERMOS_DE_USO_RASCUNHO.md` a advogado habilitado |

---

## 3. Inventário de Terceiros, SDKs, Modelos de IA e Licenças

Levantamento factual obtido diretamente de `Cargo.toml`, `cargo metadata --format-version 1 --all-features` e dos arquivos do repositório.

### 3.1 Licença do Projeto
- **Crate:** `zorya-photo` (`0.1.0`)
- **Licença:** `MIT OR Apache-2.0` (`Cargo.toml`, `LICENSE-MIT`, `LICENSE-APACHE`)

### 3.2 Dependências Diretas (`Cargo.toml`)

| Crate | Versão resolvida | Feature gate | Licença | Rede externa / Telemetria | Finalidade |
| --- | --- | --- | --- | --- | --- |
| `clap` | `4.6.10` | Padrão | `MIT OR Apache-2.0` | Não | Parser de CLI |
| `serde` | `1.0.230` | Padrão | `MIT OR Apache-2.0` | Não | Serialização/deserialização |
| `serde_json` | `1.0.157` | Padrão | `MIT OR Apache-2.0` | Não | Relatórios JSON e `selections.json` |
| `thiserror` | `1.0.69` | Padrão | `MIT OR Apache-2.0` | Não | Tipos de erro estruturados |
| `zune-jpeg` | `0.5.17` | Padrão | `MIT OR Apache-2.0 OR Zlib` | Não | Decodificação JPEG pura em Rust |
| `tract-onnx` | `0.23.12` | `ml-eyes` *(desligada por padrão)* | `MIT OR Apache-2.0` | Não | Inferência ONNX opcional pura em Rust |
| `ort` | `2.0.0-rc.15` | `layer2-ort` *(desligada por padrão)* | `MIT OR Apache-2.0` | Não (`load-dynamic`, sem download em build) | Bindings opcionais para `libonnxruntime` local |
| `ureq` | `3.6.0` | `ai-provider` *(desligada por padrão)* | `MIT OR Apache-2.0` | **Sim (somente se habilitada e acionada explicitamente)** | Cliente HTTP síncrono com `rustls` |

### 3.3 Auditoria de Dependências Transitivas (`--all-features`)
- **Total de pacotes resolvidos (`--all-features`):** 182 pacotes (incluindo `zorya-photo`) na auditoria do PR #16 (dependências em `Cargo.toml` inalteradas desde `fa0732f`; PR #47 adicionou apenas a feature `colab-offload = []` sem novas dependências; `Cargo.lock` não é versionado no Git, portanto reexecutar em ambiente com rede no *release*).
- **Pacotes sem licença declarada:** `0` (`MISSING_LICENSE: []`).
- **Pacotes com menção copyleft / copyleft fraco:** apenas `r-efi 7.2.0` (dependência transitiva), licenciado como `MIT OR Apache-2.0 OR LGPL-2.1-or-later` — possui opção permissiva `MIT OR Apache-2.0` compatível com o projeto.
- **Crates de rede / TLS (compiladas apenas com `--features ai-provider`):** `ureq`, `ureq-proto`, `http`, `rustls`, `rustls-pki-types`, `rustls-webpki`, `webpki-roots`, `aws-lc-rs`, `ring`. No build padrão (`default = []`), nenhuma crate de rede ou TLS é compilada.

### 3.4 Modelos de IA / ML e Proveniência (`src/eyes.rs`, `src/layer2_face_pose.rs`, `docs/SPEC_LAYER2_FACE_POSE.md`)
Nenhum peso `.onnx` ou `.tflite` é distribuído no Git nem baixado automaticamente.

| Modelo | Origem | Licença | Status no repositório |
| --- | --- | --- | --- |
| **YuNet (`face_detection_yunet_2023mar.onnx`)** | `opencv/opencv_zoo` | `MIT` | Permitido apenas com arquivo local cujo SHA-256 coincida com o hash fixado (`YUNET_2023MAR_SHA256`) |
| **MediaPipe Face Mesh (468 pontos)** | `google-ai-edge/mediapipe` | `Apache-2.0` | `.tflite` documentado; `.onnx` permanece **bloqueado** por padrão (`UnverifiedHash`) até fixação/override explícito |
| **InsightFace** | `deepinsight/insightface` | Restrição não comercial | **Explicitamente rejeitado** (`REJECTED_MODELS`) |
| **PFLD** | Exportações de terceiros | Licença restrita/incerta | **Explicitamente rejeitado** (`REJECTED_MODELS`) |

### 3.5 Ativos Estáticos, Fontes, Mídia e Rastreadores
- **Imagens, vídeos, ilustrações e fontes:** nenhum arquivo empacotado no repositório.
- **Analytics / Rastreadores / Cookies:** nenhum presente.

---

## 4. Checklist Operacional de CI e Release (Issue #32)

### 4.1 Portões Automatizados no CI (`.github/workflows/ci.yml`)
- [x] Permissão mínima explícita (`permissions: contents: read`) no workflow.
- [x] Higiene de release: garante `default = []` em `Cargo.toml` e bloqueia arquivos rastreados `.env` (exceto `.env.example`), `*.pem`, `*.key`, `*.onnx` e `*.tflite`.
- [x] Formatação (`cargo fmt --all -- --check`), análise estática (`cargo clippy --all-targets -- -D warnings`), testes (`cargo test --all-targets`) e doc-tests (`cargo test --doc`).
- [x] Matriz de features em CI cobrindo `retouch-ai-suggestions`, `ai-provider`, `colab-offload` (`clippy` + `test`), `ml-eyes` (`test`) e `layer2-ort` (`clippy` + `test`).

### 4.2 Verificações Manuais Obrigatórias Antes do Release
- [ ] Todos os checks do CI verdes no PR de release, usando apenas dados/fixtures sintéticos (sem foto de cliente, sem catálogo real e sem chaves/segredos).
- [ ] Reexecutar `cargo metadata --format-version 1 --all-features --locked` em ambiente de release travado (pois `Cargo.lock` não é versionado no Git) e confirmar zero pacotes sem licença.
- [ ] Confirmar navegação por teclado e foco visível nos HTMLs estáticos gerados (`src/viewer.rs`, `src/delivery.rs`) em navegador local.
- [ ] Manter compatibilidade com **Lightroom normal** (não empurrar Lightroom Classic).
- [ ] Resolver itens `Aguardando aprovação` (dados institucionais e revisão jurídica por advogado habilitado).
- [ ] Aprovação explícita de Pedro antes de qualquer merge, tag de release, deploy ou publicação externa.

