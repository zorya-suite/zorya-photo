# RASCUNHO — TERMOS DE USO (`zorya-photo`)

> **RASCUNHO — PENDENTE DE REVISÃO JURÍDICA**
>
> **Aviso Legal Obrigatório:** Este documento é um rascunho técnico e organizacional destinado à preparação interna do projeto `zorya-photo`. **Este documento não constitui consultoria jurídica**, não estabelece garantias legais e **exige revisão e aprovação por advogado habilitado**, bem como aprovação formal das regras comerciais pelo responsável antes de qualquer lançamento ou publicação.

---

## 1. Identificação do Fornecedor

- **Razão Social / Nome Empresarial:** `[PENDENTE: RAZÃO SOCIAL APROVADA]`
- **CNPJ / CPF:** `[PENDENTE: CNPJ APROVADO]`
- **Endereço Físico:** `[PENDENTE: ENDEREÇO APROVADO]`
- **Canal de Atendimento:** `[PENDENTE: CONTATO APROVADO]`

---

## 2. Objeto e Descrição do Software

O `zorya-photo` é um software local de linha de comando (CLI) e biblioteca em Rust para triagem (*culling*), análise de foco, leitura de metadados EXIF/XMP e exportação local de fotografias.

- **Licença de código-fonte do repositório:** Dupla licença `MIT OR Apache-2.0` (conforme `Cargo.toml`, `LICENSE-MIT` e `LICENSE-APACHE`). O usuário ou distribuidor pode optar por cumprir os termos da licença MIT **ou** da licença Apache 2.0.
- **Execução local e preservação de originais:** O software opera localmente sobre os arquivos indicados pelo usuário, preservando arquivos originais em modo somente leitura por padrão e realizando gravações apenas em destinos explicitamente solicitados por flags de linha de comando (sem sobrescrever arquivos existentes nos exportadores seguros e sem modificar catálogos do Lightroom).

---

## 3. Regras Comerciais, Reembolso, Cancelamento e Disponibilidade (Se Aplicáveis)

Atualmente, o repositório `zorya-suite/zorya-photo` não contém sistema de contas, assinatura, cobrança ou serviço hospedado em nuvem. Caso venha a ser oferecido comercialmente ou integrado a um serviço pago no futuro, aplicam-se os seguintes pontos pendentes de definição:

- **Preços e taxas:** `[PENDENTE: POLÍTICA DE PREÇOS APROVADA]`
- **Política de reembolso e direito de arrependimento (7 dias):** `[PENDENTE: POLÍTICA DE REEMBOLSO APROVADA]`
- **Cancelamento de assinatura / serviço recorrente:** `[PENDENTE: REGRA DE CANCELAMENTO APROVADA]`
- **Disponibilidade / SLA (quando houver serviço online):** `[PENDENTE: SLA APROVADO]`

---

## 4. Transparência sobre Recursos Assistidos por IA e Limitações

- Funcionalidades opcionais, de contrato ou experimentais — propostas fotométricas em *sidecars* XMP `crs:*` (`--lightroom-ai`), contratos/stubs de rosto, olhos e pose (`src/eyes_pose_contract.rs`), análise opcional de olhos/pose (`--features ml-eyes`, `--features layer2-ort`), pipeline *dry-run* de retoque (`src/retouch.rs`, `--features retouch-ai-suggestions`) e cliente HTTP de IA (`--features ai-provider`) — permanecem desligadas ou em modo conservador/*dry-run* por padrão e geram **recomendações automatizadas ou assistidas** que exigem conferência humana antes de uso final.
- Nenhum dado de usuário ou fotografia de cliente é enviado para treinamento de modelos pelo `zorya-photo`.

---

## 5. Propriedade Intelectual, Licenças de Terceiros e Uso Aceitável

- **Código de terceiros:** As dependências Rust utilizadas pelo `zorya-photo` estão inventariadas em `docs/checklist-lancamento.md` (Seção 3). Na última auditoria registrada no repositório (`Cargo.toml` inalterado desde `fa0732f`), não há crates sem licença declarada e o único pacote transitivo com menção a copyleft fraco (`r-efi 7.2.0`) oferece opção permissiva `MIT OR Apache-2.0`.
- **Pesos de modelos de terceiros:** Nenhum peso `.onnx` ou `.tflite` é distribuído no repositório. O usuário é responsável por garantir que possui autorização e licença compatível sobre fotografias, arquivos e eventuais pesos de modelos utilizados localmente (modelos restritos ou não comerciais como InsightFace e PFLD são explicitamente rejeitados pelo código).
- **Marcas de terceiros:** Marcas, nomes ou logotipos de clientes ou parceiros não podem ser exibidos sem autorização expressa.
- **Limitação de garantias do código-fonte:** Conforme `LICENSE-MIT` e `LICENSE-APACHE`, o código-fonte é fornecido "no estado em que se encontra" (*"AS IS"*), sem garantias expressas ou implícitas, na extensão permitida pela legislação aplicável (`[PENDENTE: REVISÃO JURÍDICA À LUZ DO CDC/CC]`).

---

## 6. Foro e Revisão Jurídica

- **Legislação e foro aplicável:** `[PENDENTE: REVISÃO JURÍDICA]`
- **Versão do rascunho:** `0.1.1-rascunho` (revisado sobre `main` em `dbd0c05`)
