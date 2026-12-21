# Guia Rápido de Execução Local — Zorya Lightroom AI

Este guia explica, em passos diretos, como rodar o **Zorya Lightroom AI** localmente.
Termos usados aqui:
- **CLI** (*Command-Line Interface*): programa executado digitando comandos no terminal.
- **API** (*Application Programming Interface*): interface de comunicação entre programas.
- **Token / Chave**: senha usada apenas se você optar por ativar IA externa.
- **Gate (trava)**: chave de segurança (`ZORYA_AI_ENABLED=false` por padrão) que impede qualquer chamada de IA sem sua autorização explícita.

> **Privacidade, segurança e backup:**
> - **Suas fotos nunca saem da sua máquina** no modo padrão (`ZORYA_AI_ENABLED=false` e `ZORYA_READ_ONLY=true`).
> - **Aviso de backup (obrigatório antes de qualquer passo no Lightroom Classic):** antes de testar o **Caminho B** em um catálogo real, faça uma cópia de segurança completa do seu catálogo (`.lrcat`). Esse passo é **manual, para você fazer quando estiver pronto** — nada foi automatizado ou instalado no Adobe a partir deste ambiente.

---

## 1. O que é

O **Zorya Lightroom AI** oferece dois caminhos locais para sugerir ajustes de revelação sem destruir suas fotos originais:
- **Caminho A (Lightroom Desktop / nuvem, sem plugin):** avalia 1 foto exportada (JPEG/TIFF) e gera relatório + arquivo `.xmp` sugerido em pasta separada.
- **Caminho B (Lightroom Classic, opcional):** ponte local via plugin Lua (`LightroomMCP.lrplugin`) + servidor MCP (*Model Context Protocol*) em `127.0.0.1`.

## 2. Antes de começar

- **Node.js `>= 20`** e **npm** (verificado em `server/package.json`).
- **Para o Caminho B:** Adobe Lightroom Classic instalado localmente (opcional; não é necessário para o Caminho A).

## 3. Comandos exatos

Entre na pasta `server` do repositório `zorya-suite/zorya-lightroom-ai`:
```bash
cd server
npm install
npm run build
```

### Confirmar que a trava de IA e o modo somente leitura estão ativos
- Por padrão, `ZORYA_AI_ENABLED` é `false` e `ZORYA_READ_ONLY` / `LIGHTROOM_MCP_READ_ONLY` são `true`.
- Para ativar IA externa no futuro (opcional), você precisará definir `ZORYA_AI_ENABLED=true` e informar a chave apenas em variável de ambiente local — nunca no código, chat ou logs.

### Caminho A — Lightroom Desktop (sem plugin, leitura apenas)
```bash
npm run roundtrip -- --help
npm run roundtrip -- --photo "<CAMINHO_DA_FOTO_EXPORTADA.jpg>" --shoot-type portrait
```
*(Para gravar relatório e `.xmp` em uma pasta de saída, defina `ZORYA_READ_ONLY=false` no ambiente local e passe `--out-dir "<PASTA_SAIDA>"`.)*

### Caminho B — Lightroom Classic (opcional, manual no seu Acer Nitro 5)
```bash
node dist/index.js
```
*(A conexão com o plugin Lua no Lightroom Classic usa `127.0.0.1:58763` / `58764`. A instalação do plugin no Lightroom Classic é manual: `File > Plug-in Manager... > Add` apontando para `LightroomMCP.lrplugin`.)*

### Rodar testes do servidor
```bash
npm test
```

## 4. O que conferir

- **Saída esperada:** `npm run build` compila sem erros; `npm run roundtrip -- --help` mostra as opções do Caminho A; `npm test` passa os testes unitários.
- **Porta/URL local:** Caminho A não abre porta. Caminho B usa `127.0.0.1:58763/58764` apenas localmente.
- **Erros mais comuns:**
  1. `node: command not found` ou versão `< 20` -> Atualize o Node.js para a versão 20 ou superior.
  2. Erro ao gravar no `--out-dir` (Caminho A) -> Confirme se `ZORYA_READ_ONLY=false` está definido quando quiser gravar arquivos de saída.
  3. Plugin não responde no Caminho B -> Verifique no Lightroom Classic se o plugin está ativo em *Plug-in Manager* (`não verificado em execução` neste ambiente remoto).

## 5. Como parar

- No Caminho A, o comando termina sozinho.
- No Caminho B, pressione `Ctrl + C` no terminal onde `node dist/index.js` está rodando.

## 6. O que ainda depende de você

- **Passo manual no Acer Nitro 5:** rodar `npm install && npm run build` localmente e testar o **Caminho A** com uma foto exportada.
- **Se quiser o Caminho B:** fazer backup do catálogo `.lrcat`, instalar o Lightroom Classic por conta própria e adicionar `LightroomMCP.lrplugin` manualmente.

---

### Documentação relacionada
- Guia detalhado do Nitro 5: [`docs/INSTALL_NITRO5.md`](INSTALL_NITRO5.md)
- Checklist manual Windows: [`docs/WINDOWS_MANUAL_TEST_CHECKLIST.md`](WINDOWS_MANUAL_TEST_CHECKLIST.md)
- Outras ferramentas da suíte:
  - **Zorya Photo**: repositório `zorya-suite/zorya-photo` (`docs/GUIA_EXECUCAO_LOCAL.md`)
  - **Site + Painel Local + Galeria do Cliente**: repositório `pedro-almeida/tenorio.fot.br` (`docs/GUIA_EXECUCAO_LOCAL.md`)
