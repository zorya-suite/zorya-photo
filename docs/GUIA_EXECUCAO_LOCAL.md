# Guia Rápido de Execução Local — Zorya Photo

Este guia explica, em passos diretos, como rodar o **Zorya Photo** localmente no seu computador.
Termos usados aqui:
- **CLI** (*Command-Line Interface*): programa executado digitando comandos no terminal.
- **API** (*Application Programming Interface*): interface de comunicação entre programas (neste caso, opcional e desligada por padrão).
- **Token / Chave**: senha curta usada apenas se você optar por ativar um provedor de IA externo.
- **Gate (trava)**: chave de segurança que mantém recursos de IA desligados por padrão até você ativar explicitamente.

> **Privacidade e segurança:**
> - **Suas fotos nunca saem da sua máquina** no modo padrão (local).
> - **Não apague o Aftershoot** nem considere que esta ferramenta o substitui: a validação em pastas reais ainda depende do seu teste.
> - **Travas de IA desligadas por padrão:** `layer2-ort`, `retouch-ai-suggestions` e `ai-provider` não são compilados nem ativados sem pedido explícito.

---

## 1. O que é

O **Zorya Photo** é uma ferramenta de linha de comando (CLI) em Rust para seleção determinística de fotos, agrupamento de rajadas (*burst*), retoque não destrutivo e geração de galeria local estática — tudo offline por padrão.

## 2. Antes de começar

- **Rust e Cargo** (toolchain `stable` verificada no CI): `cargo --version`
- **Git** para clonar ou atualizar o repositório `zorya-suite/zorya-photo`.

## 3. Comandos exatos

### Compilar e conferir a ajuda (offline)
```bash
cargo run -- --help
```

### Rodar seleção + agrupamento de rajadas (Layer 1, sem IA, sem copiar arquivos)
```bash
cargo run -- --layer1-burst-cull <CAMINHO_DA_PASTA_DE_FOTOS>
```
*(Substitua `<CAMINHO_DA_PASTA_DE_FOTOS>` por uma pasta de teste. Para salvar cópias das melhores fotos, adicione `--layer1-copy-dir <PASTA_SAIDA> --layer1-execute-copy`.)*

### Rodar Retouch (edição não destrutiva em 1 foto)
```bash
cargo run -- --retouch --retouch-output-dir <PASTA_SAIDA> <CAMINHO_DA_FOTO>
```
*(Para desfazer usando a receita gerada: `cargo run -- --retouch-undo <CAMINHO_DO_JSON_DA_RECEITA>`.)*

### Confirmar que as travas de IA estão desligadas
- Por padrão, `cargo run` compila sem as *features* `layer2-ort`, `retouch-ai-suggestions` e `ai-provider` (definido em `Cargo.toml`: `default = []`).
- **Se um dia você optar por ativar o provedor de IA (`ai-provider`)**:
  - Só funciona compilando com `--features ai-provider` **e** configurando a chave apenas em variável de ambiente local (ex.: `ZORYA_AI_API_KEY`), nunca no código, chat ou logs.
  - O modelo e o endpoint exatos para uso real com provedor externo ficam como `não verificado em execução` até você testar com sua chave local.

### Rodar validação sintética offline (sem fotos reais)
```bash
cargo test --all-targets
```

## 4. O que conferir

- **Saída esperada:** `cargo run -- --help` lista todas as opções; `cargo test --all-targets` termina com `test result: ok`.
- **Porta/URL local:** Não usa servidor nem porta (é um programa de terminal). Se usar `--delivery-dir <PASTA>`, ele gera um `index.html` estático nessa pasta.
- **Erros mais comuns:**
  1. `cargo: command not found` -> Instale o Rust/Cargo (`rustup`) e reabra o terminal.
  2. `No such file or directory` -> Confira se `<CAMINHO_DA_PASTA_DE_FOTOS>` existe e está entre aspas se tiver espaços.
  3. Erro de permissão ao gravar -> Escolha uma `<PASTA_SAIDA>` onde seu usuário tenha permissão de escrita.

## 5. Como parar

- O programa termina sozinho ao concluir. Se precisar interromper antes, pressione `Ctrl + C` no terminal.

## 6. O que ainda depende de você

- Rodar o teste em uma **pasta real de fotos** sua (mantendo o Aftershoot intacto para comparar).
- Decidir se e quando quer testar a trava `ai-provider` com uma chave local.

---

### Documentação relacionada neste repositório e nos outros
- Validação sintética: [`docs/SYNTHETIC_E2E_VALIDATION.md`](SYNTHETIC_E2E_VALIDATION.md)
- Contrato do provedor de IA: [`docs/SPEC_AI_PROVIDER.md`](SPEC_AI_PROVIDER.md)
- Retouch: [`docs/SPEC_RETOUCH.md`](SPEC_RETOUCH.md)
- Outras ferramentas da suíte:
  - **Zorya Lightroom AI**: repositório `zorya-suite/zorya-lightroom-ai` (`docs/GUIA_EXECUCAO_LOCAL.md`)
  - **Site + Painel Local + Galeria do Cliente**: repositório `pedro-almeida/tenorio.fot.br` (`docs/GUIA_EXECUCAO_LOCAL.md`)
