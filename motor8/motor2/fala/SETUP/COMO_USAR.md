# Como Usar os Arquivos de Setup

## Os 2 Arquivos

```
SETUP/
  DEPLOY_GUIDE.md   ← Guia técnico completo (bugs, passos, comandos, provas)
  COMO_USAR.md      ← Este arquivo (como referenciar o guia em sessões novas)
```

---

## CENÁRIO 1 — Nova sessão no MESMO projeto Replit

O projeto já está instalado, você só abre uma nova conversa com o agente.
O servidor pode ter parado. O que fazer:

**Diga ao agente:**
> "Leia o arquivo `motor2/fala/SETUP/DEPLOY_GUIDE.md`, seção 'ESTADO ATUAL', e reinicie o servidor AionUI."

O agente vai:
1. Ler o guia
2. Verificar que tudo está instalado (node_modules, renderer, binário aion-claw)
3. Reiniciar o workflow `fala/artifacts/aionui-app: web`

Isso leva ~30 segundos.

---

## CENÁRIO 2 — Começar do ZERO em projeto Replit novo

Você criou um projeto Replit em branco.

**Diga ao agente:**
> "Leia o arquivo `motor2/fala/SETUP/DEPLOY_GUIDE.md` e siga todos os passos para fazer o deploy do AionUI com o motor aion-claw."

O agente vai seguir os 11 passos: instalar runtimes, compilar aion-claw do fonte, configurar AI integrations, iniciar servidor.

Tempo estimado: 10-15 minutos.

---

## ARQUITETURA RESUMIDA

```
motor2/fala/aionui/              ← App AionUI (servidor web)
motor2/aion-claw/               ← Motor Rust (4 fases)
  target/release/aion-claw      ← Binário compilado (8.5MB)
  → copiado como →
motor2/fala/aionui/resources/bundled-aionrs/linux-x64/aionrs
```

O servidor (`dist-server/server.mjs`) busca o motor em `bundled-aionrs/linux-x64/aionrs`.
O aion-claw compilado é copiado com esse nome para esse diretório.

---

## VERIFICAÇÃO RÁPIDA (em qualquer sessão)

Cole isso para checar se tudo está OK:

```bash
echo "=== BINÁRIO MOTOR ===" && \
  ls -lh /home/runner/workspace/motor2/fala/aionui/resources/bundled-aionrs/linux-x64/aionrs && \
echo "=== RENDERER ===" && \
  ls /home/runner/workspace/motor2/fala/aionui/out/renderer/index.html && \
echo "=== NATIVO SQLite ===" && \
  ls /home/runner/workspace/motor2/fala/aionui/node_modules/better-sqlite3/build/Release/better_sqlite3.node && \
echo "=== AI VARS ===" && \
  env | grep AI_INTEGRATIONS | wc -l && \
echo "=== SERVIDOR ===" && \
  curl -s -o /dev/null -w "%{http_code}" http://localhost:3000/
```

Esperado:
- Binário: ~8.5MB (aion-claw release, 4 fases)
- Renderer: `index.html` existe (534+ arquivos, 22MB)
- SQLite: `better_sqlite3.node` existe
- AI vars: 8
- Servidor: 200

---

## MOTOR AION-CLAW — O QUE ESTÁ IMPLEMENTADO

O aion-claw tem 4 fases completas (confirmado em `motor2/aion-claw/PLANO_IMPLEMENTACAO.md`):

| Fase | O que faz |
|------|-----------|
| Fase 1 | Fundação: wiring Claude API, tool loop, histórico JSONL, aprovação de tools, hooks |
| Fase 2 | Brain: MCP HTTP/SSE com session_id, LSP (tsc+cargo check), OAuth PKCE, permissões |
| Fase 3 | Diferenciadores: plan mode, parallel tool calls, sub-agentes |
| Fase 4 | Analytics: contagem de tool calls, custo por sessão, eventos JSONL |

---

## LOGS DO WORKFLOW — O QUE INDICA SUCESSO

Quando o AionUI está rodando 100%, os logs mostram:
```
[Replit AI] Providers ready: Replit AI · OpenAI, Replit AI · Anthropic, Replit AI · Gemini, Replit AI · OpenRouter
[Replit MCP] Servers ready: executor-mcp, workflow-mcp, multiagent-mcp, registry-mcp
[AgentRegistry] found 2 agents: Aion CLI, Gemini CLI
[WebUI] Serving renderer from: /home/runner/workspace/motor2/fala/aionui/out/renderer
[server] WebUI running on http://0.0.0.0:3000
```

E `curl -s -o /dev/null -w "%{http_code}" http://localhost:3000/` retorna `200`.
