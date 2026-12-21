# Guia Rápido de Execução Local — Site, Painel Local e Galeria do Cliente

Este guia explica, em passos diretos, como rodar localmente o back-end em Rust (`tenorio-zorya-backend`), o painel operacional (`painel.html`) e a galeria do cliente (`galeria.html`), incluindo os módulos **Hedla** (agendamento), **Svitlo** (fluxo de trabalho), **Mistse** (locais/estúdio) e **Svitanok** (entregas/galeria).

Termos usados aqui:
- **CLI** (*Command-Line Interface*): programa executado digitando comandos no terminal.
- **API** (*Application Programming Interface*): endereço local (`http://127.0.0.1:8080`) onde o painel e a galeria buscam e salvam dados.
- **Token**: código temporário de acesso (usado na criação do primeiro usuário administrador ou no link da galeria do cliente).
- **Gate (trava)**: chave de segurança (`AI_ASSIST_ENABLED` desligada por padrão) que impede qualquer chamada de IA sem autorização explícita.

> **Privacidade e segurança:**
> - **Suas fotos nunca saem da sua máquina** no modo local (`127.0.0.1`).
> - **Trava de IA desligada por padrão:** mantenha `AI_ASSIST_ENABLED` desativado (padrão). Nunca coloque chaves ou senhas no código, chat ou logs.

---

## 1. O que é

É o conjunto local formado pelo back-end em Rust + PostgreSQL (`backend/`) e pelas páginas estáticas `painel.html` (painel interno com visual neutro fotográfico) e `galeria.html` (galeria de seleção para o cliente com acesso por token).

## 2. Antes de começar

- **Rust e Cargo** (`cargo --version`)
- **PostgreSQL** rodando localmente (ex.: `127.0.0.1:5432`)
- **Python 3** (`python3 --version`) para servir os arquivos HTML estáticos localmente

## 3. Comandos exatos

### Terminal 1 — Subir o back-end (API local)
Entre na pasta `backend/` do repositório `pedro-almeida/tenorio.fot.br`:
```bash
cd backend
export DATABASE_URL="postgres://<USUARIO>:<SENHA>@127.0.0.1:5432/<BANCO>"
export AUTH_BOOTSTRAP_TOKEN="<TOKEN_ALEATORIO_UNICO>"
cargo run
```
*(Na primeira execução, crie o usuário `owner` enviando um `POST` para `http://127.0.0.1:8080/api/v1/auth/bootstrap` com `setup_token`, `username` e `password`. Depois que o primeiro `owner` existe, o bootstrap é desativado automaticamente.)*

### Terminal 2 — Servir o painel e a galeria
Na raiz do repositório `pedro-almeida/tenorio.fot.br`:
```bash
python3 -m http.server 8000
```

### Acesso e token do cliente
- **Painel local:** abra `http://127.0.0.1:8000/painel.html`
- **Galeria do cliente:** gere um token de galeria no painel/API (`POST /api/v1/galleries/<GALLERY_ID>/tokens`) e abra `http://127.0.0.1:8000/galeria.html?gallery=<GALLERY_ID>&token=<TOKEN_UNICO>` (o token fica apenas em memória e é enviado no cabeçalho `X-Gallery-Token`).

### Rodar testes do back-end
```bash
cd backend
cargo test --all-targets
```

## 4. O que conferir

- **Portas e URLs locais:**
  - Back-end (API): `http://127.0.0.1:8080`
  - Painel e Galeria: `http://127.0.0.1:8000/painel.html` e `http://127.0.0.1:8000/galeria.html`
- **Sinais de sucesso:** o back-end inicia sem erro de conexão com o PostgreSQL; `painel.html` carrega com o visual neutro fotográfico e permite login com o usuário `owner`.
- **Erros mais comuns:**
  1. Erro de conexão com `DATABASE_URL` -> Confira se o PostgreSQL está rodando na porta `5432` e se usuário/senha/banco estão corretos.
  2. `403 Forbidden` no bootstrap -> Já existe um usuário `owner` criado; faça login normalmente.
  3. Painel não conversa com a API -> Confirme se o back-end está rodando em `127.0.0.1:8080` e o servidor HTML em `127.0.0.1:8000` (`localhost` / `127.0.0.1` são permitidos pelo CORS).

## 5. Como parar

- Pressione `Ctrl + C` nos dois terminais (no Terminal 1 para parar o `cargo run` e no Terminal 2 para parar o `python3 -m http.server 8000`).

## 6. O que ainda depende de você

- Aprovação visual do `painel.html` e da `galeria.html` no seu navegador local.
- Decisões futuras de deploy e DNS (não executadas aqui).

---

### Documentação relacionada
- Detalhes do painel local: [`docs/painel-local.md`](painel-local.md)
- Detalhes da API e autenticação: [`backend/README.md`](../backend/README.md)
- Outras ferramentas da suíte:
  - **Zorya Photo**: repositório `zorya-suite/zorya-photo` (`docs/GUIA_EXECUCAO_LOCAL.md`)
  - **Zorya Lightroom AI**: repositório `zorya-suite/zorya-lightroom-ai` (`docs/GUIA_EXECUCAO_LOCAL.md`)
