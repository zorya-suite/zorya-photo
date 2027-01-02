# RASCUNHO — POLÍTICA DE PRIVACIDADE (`zorya-photo`)

> **RASCUNHO — PENDENTE DE REVISÃO JURÍDICA**
>
> **Aviso Legal Obrigatório:** Este documento é um rascunho técnico e organizacional destinado à preparação interna do projeto `zorya-photo`. **Este documento não constitui consultoria jurídica**, não estabelece garantias legais e **exige revisão e aprovação por advogado habilitado**, bem como aprovação formal dos dados institucionais pelo responsável antes de qualquer lançamento ou publicação.

---

## 1. Identificação do Controlador / Responsável

- **Razão Social / Nome Empresarial:** `[PENDENTE: RAZÃO SOCIAL APROVADA]`
- **CNPJ / CPF:** `[PENDENTE: CNPJ APROVADO]`
- **Endereço Físico:** `[PENDENTE: ENDEREÇO APROVADO]`
- **Canal de Contato e Encarregado (DPO / Atendimento):** `[PENDENTE: CONTATO APROVADO]`

---

## 2. Escopo e Natureza do Software (`zorya-photo`)

O `zorya-photo` é uma biblioteca e ferramenta de linha de comando (CLI) escrita em Rust para seleção, triagem (*culling*), inspeção de foco e exportação local de fotografias.

Na arquitetura atual do repositório:

1. **Execução estritamente local por padrão:** O binário e a biblioteca operam localmente sobre arquivos informados pelo usuário, abrindo os arquivos originais em modo somente leitura (`File::open` em `src/raw_meta.rs` e `src/scanner.rs`).
2. **Sem servidor web próprio, sem contas de usuário e sem rastreadores:** Não há cadastro, autenticação, cobrança, cookies de rastreamento, telemetria em segundo plano ou envio automático de dados para servidores externos. O módulo `src/perf_harness.rs` é um *harness* de medição exclusivamente local e offline (tempo, RAM e VRAM) sem egresso de rede.

---

## 3. Dados e Metadados Tratados Localmente

Ao executar comandos locais do `zorya-photo`, o sistema pode ler ou gerar localmente os seguintes dados, exclusivamente sob comando explícito do usuário:

| Categoria | O que é lido ou gerado | Onde fica armazenado | Referência técnica no repositório |
| --- | --- | --- | --- |
| **Arquivos de imagem e RAW** | Caminho, nome de arquivo, tamanho em bytes, prévia JPEG embutida e pontuações de foco | Apenas em memória durante a execução, salvo exportação explícita (`--json`, `--selection-csv`, `--picks-list`, `--export-previews`, `--lab-export-dir`) | `src/scanner.rs`, `src/raw_meta.rs`, `src/focus.rs`, `src/csv_export.rs`, `src/picks_export.rs` |
| **Metadados EXIF e XMP** | `DateTimeOriginal`, `DateTime`, `xmp:Rating`, `xmp:Label`, `dc:title`, `dc:subject` e regiões de rosto (`mwg-rs:Regions`) | Lidos localmente; arquivos `<stem>.xmp` só são gravados se `--write-selection-xmp` ou `--lightroom-ai-write-xmp-dir` forem acionados (sem tocar em catálogos do Lightroom) | `src/raw_meta.rs`, `src/lightroom_ai.rs` |
| **Galeria estática local de entrega (`--delivery-dir`)** | Cópias JPEG com remoção de segmentos `APP1` (EXIF/GPS/XMP), `APP13` (IPTC) e `COM`, além de `selections.json` (`zorya.selections.v1`) e `index.html` | Diretório local escolhido pelo usuário; o `index.html` usa `window.localStorage` **somente mediante opt-in explícito** (`#storage-consent`, desmarcado por padrão). Desmarcado, seleções e notas ficam apenas em memória na aba | `src/delivery.rs` (`strip_jpeg_metadata`, `render_client_gallery_html`), `src/handoff.rs` |
| **Visualizador HTML estático (`--viewer-html`)** | Página HTML autocontida com estatísticas e filtros locais | Arquivo HTML local; zero ativos externos, zero cookies e zero envio de rede | `src/viewer.rs` |
| **Exportação de laboratório offline (`--lab-export-dir`)** | Cópias ou prévias JPEG e manifesto JSON com checksums FNV-1a; contrato offline para integração com darktable | Diretório local escolhido pelo usuário; escrita atômica sem sobrescrever arquivos existentes | `src/lab_export.rs` |
| **Harness local de desempenho (`zorya.perf_harness.v1`)** | Métricas locais de tempo de execução, RAM e VRAM (`unavailable` quando sensor ausente) | Relatório JSON local opcional, sem sobrescrita e sem envio de rede | `src/perf_harness.rs` |

---

## 4. Recursos Opcionais de IA / ML e Não Treinamento

- **Recursos de ML local (`--features ml-eyes`, `--features layer2-ort`):** Desabilitados por padrão (`default = []` em `Cargo.toml`). Não incluem pesos de modelo no repositório e não baixam pesos automaticamente (`src/eyes.rs`, `src/layer2_face_pose.rs`). O módulo `src/eyes_pose_contract.rs` define apenas contratos tipados e stubs determinísticos sem leitura de fotos de clientes nem carga de pesos.
- **Provedor de IA opcional (`--features ai-provider`, `--features retouch-ai-suggestions`):** Desabilitados por padrão (`enabled: false`). O pipeline de retoque (`src/retouch.rs`) opera em modo *dry-run* conservador sem upload automático. A política de egresso (`src/ai_provider.rs`, `check_egress_policy`) bloqueia o envio de conteúdos classificados como restritos (`ClientPhoto`, `ExifGpsMetadata`, `PersonalData`, `SensitiveWorkData`) sem autorização explícita por lote e bloqueia endpoints que registram entradas/saídas (`records_inputs_outputs: true`).
- **Não treinamento com dados de clientes:** O `zorya-photo` não envia fotos, metadados ou seleções de usuários/clientes para treinamento de modelos de inteligência artificial.

---

## 5. Base Legal, Retenção, Descarte e Direitos do Titular (LGPD)

- **Base legal aplicável (quando houver tratamento por controlador):** `[PENDENTE: BASE LEGAL APROVADA — ex.: execução de contrato, consentimento ou legítimo interesse, sujeita a revisão jurídica]`.
- **Retenção e descarte:** Como o processamento é local, os arquivos gerados (relatórios JSON/CSV, listas de *picks*, *sidecars* XMP, prévias JPEG, exportações de laboratório, relatórios de desempenho e galeria local) permanecem apenas nos diretórios escolhidos pelo usuário, podendo ser apagados diretamente pelo próprio usuário a qualquer momento. A definição de prazos formais de retenção comercial ou de atendimento depende de aprovação institucional (`[PENDENTE: POLÍTICA DE RETENÇÃO APROVADA]`).
- **Direitos do titular (art. 18 da Lei nº 13.709/2018 — LGPD):** Confirmação da existência de tratamento, acesso, correção, anonimização/bloqueio/eliminação, portabilidade, informação sobre compartilhamento e revogação de consentimento não se aplicam a armazenamento remoto inexistente na CLI local padrão; caso haja coleta ou operação por controlador em serviço futuro, os fluxos e prazos de atendimento serão definidos antes do lançamento (`[PENDENTE: FLUXO DE ATENDIMENTO AO TITULAR APROVADO]`).
- **Contato para solicitações e dúvidas sobre dados (Encarregado / DPO):** `[PENDENTE: CONTATO APROVADO]`.
- **Subprocessadores / Operadores externos:** Não aplicável na execução local padrão sem provedor remoto. Caso o usuário habilite manualmente um provedor HTTP externo via `--features ai-provider`, o tratamento no destino dependerá do provedor escolhido pelo próprio usuário e de eventual contrato/DPA aplicável.

---

## 6. Alterações, Auditoria de Dependências e Vigência

- **Nota de revisão técnica:** O `Cargo.lock` não é versionado no repositório Git; a auditoria de licenças das dependências transitivas registrada em `docs/checklist-lancamento.md` deve ser reexecutada no build de *release* travado (`cargo metadata --format-version 1 --all-features --locked`).
- **Versão do rascunho:** `0.1.1-rascunho` (revisado sobre `main` em `dbd0c05`)
- **Data prevista de vigência:** `[PENDENTE: DATA E REVISÃO JURÍDICA]`
