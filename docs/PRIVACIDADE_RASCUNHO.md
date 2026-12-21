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
2. **Sem servidor web próprio, sem contas de usuário e sem rastreadores:** Não há cadastro, autenticação, cobrança, cookies de rastreamento, telemetria em segundo plano ou envio automático de dados para servidores externos.

---

## 3. Dados e Metadados Tratados Localmente

Ao executar comandos locais do `zorya-photo`, o sistema pode ler ou gerar localmente os seguintes dados, exclusivamente sob comando explícito do usuário:

| Categoria | O que é lido ou gerado | Onde fica armazenado | Referência técnica no repositório |
| --- | --- | --- | --- |
| **Arquivos de imagem e RAW** | Caminho, nome de arquivo, tamanho em bytes, prévia JPEG embutida e pontuações de foco | Apenas em memória durante a execução, salvo exportação explícita (`--json`, `--selection-csv`, `--picks-list`, `--export-previews`, `--lab-export-dir`) | `src/scanner.rs`, `src/raw_meta.rs`, `src/focus.rs` |
| **Metadados EXIF e XMP** | `DateTimeOriginal`, `DateTime`, `xmp:Rating`, `xmp:Label`, `dc:title`, `dc:subject` e regiões de rosto (`mwg-rs:Regions`) | Lidos localmente; arquivos `<stem>.xmp` só são gravados se `--write-selection-xmp` ou `--lightroom-ai-write-xmp-dir` forem acionados | `src/raw_meta.rs`, `src/lightroom_ai.rs` |
| **Galeria estática local de entrega (`--delivery-dir`)** | Cópias JPEG com remoção de segmentos `APP1` (EXIF/GPS/XMP), `APP13` (IPTC) e `COM`, além de `selections.json` e `index.html` | Diretório local escolhido pelo usuário; o `index.html` usa `window.localStorage` apenas no navegador local do usuário para guardar seleções e notas antes de baixar `selections.json` | `src/delivery.rs` (`strip_jpeg_metadata`, `render_client_gallery_html`) |
| **Visualizador HTML estático (`--viewer-html`)** | Página HTML autocontida com estatísticas e filtros locais | Arquivo HTML local; zero ativos externos, zero cookies e zero envio de rede | `src/viewer.rs` |

---

## 4. Recursos Opcionais de IA / ML e Não Treinamento

- **Recursos de ML local (`--features ml-eyes`, `--features layer2-ort`):** Desabilitados por padrão (`default = []` em `Cargo.toml`). Não incluem pesos de modelo no repositório e não baixam pesos automaticamente (`src/eyes.rs`, `src/layer2_face_pose.rs`).
- **Provedor de IA opcional (`--features ai-provider`, `--features retouch-ai-suggestions`):** Desabilitados por padrão (`enabled: false`). A política de egresso (`src/ai_provider.rs`, `check_egress_policy`) bloqueia o envio de conteúdos classificados como restritos (`ClientPhoto`, `ExifGpsMetadata`, `PersonalData`, `SensitiveWorkData`) sem autorização explícita por lote e bloqueia endpoints que registram entradas/saídas (`records_inputs_outputs: true`).
- **Não treinamento com dados de clientes:** O `zorya-photo` não envia fotos, metadados ou seleções de usuários/clientes para treinamento de modelos de inteligência artificial.

---

## 5. Retenção, Descarte e Direitos do Titular

- **Retenção e descarte:** Como o processamento é local, os arquivos gerados (relatórios JSON/CSV, *sidecars* XMP, prévias JPEG, exportações de laboratório e galeria local) permanecem apenas nos diretórios escolhidos pelo usuário, podendo ser apagados diretamente pelo próprio usuário a qualquer momento. A definição de prazos formais de retenção comercial ou de atendimento depende de aprovação institucional (`[PENDENTE: POLÍTICA DE RETENÇÃO APROVADA]`).
- **Contato para solicitações e dúvidas sobre dados:** `[PENDENTE: CONTATO APROVADO]`.
- **Subprocessadores / Operadores externos:** Não aplicável na execução local padrão sem provedor remoto. Caso o usuário habilite manualmente um provedor HTTP externo via `--features ai-provider`, o tratamento no destino dependerá do provedor escolhido pelo próprio usuário.

---

## 6. Alterações e Vigência

- **Versão do rascunho:** `0.1.0-rascunho`
- **Data prevista de vigência:** `[PENDENTE: DATA E REVISÃO JURÍDICA]`
