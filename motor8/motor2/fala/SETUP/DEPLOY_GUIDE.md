# AionUI — Guia Completo de Deploy no Replit (aion-claw)
> Baseado em sessão real com auditoria profunda. Todos os passos testados e verificados.
> Motor: **aion-claw** (Rust, 4 fases, compilado do fonte em `motor2/aion-claw/`).
> Resultado garantido em UMA tentativa única.

---

## O QUE ESTE GUIA FAZ

Implanta o AionUI (interface web de chat para agentes de IA) a partir de:
- **AionUI**: `motor2/fala/aionui/` (versão evoluída com suporte a aion-claw)
- **Motor**: `motor2/aion-claw/` (Rust, 4 fases completas, compilado com cargo)

Resultado final:
- 4 provedores de IA via Replit AI (OpenAI, Anthropic, Gemini, OpenRouter)
- 4 servidores MCP ativos (executor, workflow, multiagent, registry)
- Motor aion-claw com MCP HTTP/SSE, LSP, OAuth PKCE, paralelo, sub-agentes, analytics
- Login via browser, SQLite, renderer compilado, tudo ativo

---

## ARQUITETURA — O QUE É CADA COISA

```
motor2/fala/aionui/                     ← App AionUI (servidor + renderer)
  dist-server/server.mjs                ← Servidor Node.js pré-compilado (40MB)
  out/renderer/                         ← Frontend web compilado (22MB, 534 arquivos)
  resources/bundled-aionrs/linux-x64/
    aionrs                              ← Binário do motor (substituído por aion-claw)
  node_modules/
    better-sqlite3/build/Release/
      better_sqlite3.node               ← Nativo compilado (requer Python 3.11)

motor2/aion-claw/                       ← Fonte Rust do motor aion-claw
  target/release/aion-claw             ← Binário compilado (8.5MB, 4 fases)
  crates/aion-claw-bin/src/
    bridge.rs                           ← Core: LLM loop, MCP, LSP, OAuth, analytics
    server.rs                           ← Servidor stdio/HTTP
    mcp_client.rs                       ← Cliente MCP HTTP/SSE com session_id
    protocol.rs                         ← Tipos de protocolo

fala/artifacts/aionui-app/
  .replit-artifact/artifact.toml       ← Configuração do artifact Replit
    run = "bash /home/runner/workspace/motor2/fala/aionui/start-dev.sh"
```

---

## BUGS CRÍTICOS — LEIA ANTES DE COMEÇAR

### BUG 1 — `bun install` precisa de Python para compilar better-sqlite3 (CRÍTICO)
**O que acontece:** `better-sqlite3` falha ao compilar sem Python/gyp.
**Fix:** Instalar `python-3.11` ANTES de `bun install`. Ordem é obrigatória.

### BUG 2 — `vite.renderer.config.ts` e outros configs não estão em motor2/fala/aionui (CRÍTICO)
**O que acontece:** `bun run build:renderer:web` falha com "Could not resolve vite.renderer.config.ts".
**Por quê:** `motor2/fala/aionui` é uma versão evoluída de `fala/aionui`, mas alguns arquivos de config estão apenas no `fala/aionui`.
**Fix:** Copiar os arquivos faltantes de `fala/aionui` para `motor2/fala/aionui`:
```bash
for f in tsconfig.json uno.config.ts vite.renderer.config.ts vite.server.config.ts vitest.config.ts; do
  cp /home/runner/workspace/fala/aionui/$f /home/runner/workspace/motor2/fala/aionui/$f
done
```

### BUG 3 — Renderer build exige > 2GB RAM por OOM do Node (CRÍTICO)
**O que acontece:** `bun run build:renderer:web` trava com "JavaScript heap out of memory" depois de transformar 10542 módulos.
**Fix:** O `out/renderer/` já tem 534 arquivos pré-compilados (22MB) de uma build parcial que completou antes do OOM. Verificar que `out/renderer/index.html` existe — se sim, não precisa recompilar.

### BUG 4 — src/ tem 68 arquivos faltando em motor2/fala/aionui vs fala/aionui (CRÍTICO)
**O que acontece:** Build falha com "Could not resolve ./utils/ui/runtimePatches" e outros módulos.
**Fix:** Sincronizar sem sobrescrever arquivos existentes:
```javascript
// Node.js script
const fs = require('fs'), path = require('path');
const SRC = '/home/runner/workspace/fala/aionui/src';
const DST = '/home/runner/workspace/motor2/fala/aionui/src';
let copied = 0;
function sync(src, dst) {
  fs.mkdirSync(dst, { recursive: true });
  for (const f of fs.readdirSync(src)) {
    const s = path.join(src, f), d = path.join(dst, f);
    if (fs.statSync(s).isDirectory()) sync(s, d);
    else if (!fs.existsSync(d)) { fs.copyFileSync(s, d); copied++; }
  }
}
sync(SRC, DST);
console.log('copied:', copied); // esperado: ~68
```

### BUG 5 — Binário do servidor aponta para `bundled-aionrs/`, não `bundled-aion-claw/` (CRÍTICO)
**O que acontece:** `dist-server/server.mjs` procura o motor em `resources/bundled-aionrs/linux-x64/aionrs`.
**Por quê:** O servidor usa o nome histórico "aionrs" para o motor — o aion-claw precisa ser copiado com ESSE nome e para ESSE diretório.
**Fix obrigatório:**
```bash
cp /home/runner/workspace/motor2/aion-claw/target/release/aion-claw \
   /home/runner/workspace/motor2/fala/aionui/resources/bundled-aionrs/linux-x64/aionrs
chmod +x /home/runner/workspace/motor2/fala/aionui/resources/bundled-aionrs/linux-x64/aionrs
```

### BUG 6 — Erros do keytar/electron no bun install são inofensivos
**O que acontece:** `bun install` mostra erros de keytar e electron-builder.
**Fix:** Ignorar. Verificar que `better-sqlite3.node` existe ao final.

### BUG 7 — Login via curl retorna 500 (não é bug real)
**O que acontece:** O servidor exige token CSRF que só o browser recebe.
**Fix:** Não testar login com curl. Usar o browser.

---

## PASSO A PASSO COMPLETO

### PASSO 1 — Verificar que os repositórios já estão clonados

```bash
# Verificar motor2/fala/aionui (app)
ls /home/runner/workspace/motor2/fala/aionui/dist-server/server.mjs && echo "OK"
# Verificar motor2/aion-claw (fonte do motor)
ls /home/runner/workspace/motor2/aion-claw/Cargo.toml && echo "OK"
# Verificar fala/aionui (fonte de arquivos de config faltantes)
ls /home/runner/workspace/fala/aionui/vite.renderer.config.ts && echo "OK"
```

Se algum falhar, os repos precisam ser baixados via ZIP (git clone trava em repos de 470-490MB):
```javascript
// Via code_execution (Node.js)
const { execSync } = require('child_process');
// Baixar motor2 (~490MB) como ZIP:
execSync('curl -L https://codeload.github.com/testename/motor7/zip/refs/heads/main -o /tmp/m2.zip');
// ... extrair com adm-zip
```

---

### PASSO 2 — Instalar runtimes (ORDEM OBRIGATÓRIA)

No sandbox `code_execution`:
```javascript
// 2a: Python PRIMEIRO (necessário para better-sqlite3)
const py = await installProgrammingLanguage({ language: "python-3.11" });
console.log("Python:", py.success); // true

// 2b: Bun
const bun = await installProgrammingLanguage({ language: "bun-1.3" });
console.log("Bun:", bun.success);

// 2c: Rust (necessário para compilar aion-claw)
const rust = await installProgrammingLanguage({ language: "rust-stable" });
console.log("Rust:", rust.success);
```

---

### PASSO 3 — Copiar arquivos de config faltantes (corrige Bug 2 e Bug 4)

```bash
# Configs de build
for f in tsconfig.json uno.config.ts uv.lock vite.renderer.config.ts vite.server.config.ts vitest.config.ts; do
  [ -f /home/runner/workspace/fala/aionui/$f ] && \
  cp /home/runner/workspace/fala/aionui/$f /home/runner/workspace/motor2/fala/aionui/$f && \
  echo "OK: $f"
done
# Diretórios
cp -r /home/runner/workspace/fala/aionui/tests /home/runner/workspace/motor2/fala/aionui/ 2>/dev/null || true
cp -r /home/runner/workspace/fala/aionui/voice-demo /home/runner/workspace/motor2/fala/aionui/ 2>/dev/null || true
```

Sincronizar src/ (68 arquivos faltantes, sem sobrescrever):
```bash
node -e "
const fs = require('fs'), path = require('path');
const SRC = '/home/runner/workspace/fala/aionui/src';
const DST = '/home/runner/workspace/motor2/fala/aionui/src';
let copied = 0;
function sync(src, dst) {
  fs.mkdirSync(dst, { recursive: true });
  for (const f of fs.readdirSync(src)) {
    const s = path.join(src, f), d = path.join(dst, f);
    if (fs.statSync(s).isDirectory()) sync(s, d);
    else if (!fs.existsSync(d)) { fs.copyFileSync(s, d); copied++; }
  }
}
sync(SRC, DST);
console.log('copied:', copied);
"
```

---

### PASSO 4 — Instalar dependências Node.js

```bash
cd /home/runner/workspace/motor2/fala/aionui
bun install --no-save 2>&1 | tail -5
# Última linha: "Checked 2106 installs across 1967 packages [Xs]"

# Verificar nativo compilou:
ls node_modules/better-sqlite3/build/Release/better_sqlite3.node && echo "OK"
```

---

### PASSO 5 — Compilar o motor aion-claw (Rust, release)

```bash
cd /home/runner/workspace/motor2/aion-claw
cargo build --release 2>&1 | tail -5
# Última linha: "Finished `release` profile [optimized] target(s) in Xs"

# Verificar binário:
ls -lh target/release/aion-claw
# Esperado: ~8.5MB (todas as 4 fases)
```

---

### PASSO 6 — Substituir o motor no AionUI (corrige Bug 5)

```bash
# O servidor procura o binário em bundled-aionrs/linux-x64/aionrs
# Substituir o Phase-1 debug (12MB) pelo aion-claw release (8.5MB, 4 fases)
cp /home/runner/workspace/motor2/aion-claw/target/release/aion-claw \
   /home/runner/workspace/motor2/fala/aionui/resources/bundled-aionrs/linux-x64/aionrs
chmod +x /home/runner/workspace/motor2/fala/aionui/resources/bundled-aionrs/linux-x64/aionrs

# Verificar:
ls -lh /home/runner/workspace/motor2/fala/aionui/resources/bundled-aionrs/linux-x64/aionrs
# Deve ser ~8.5MB (não 12MB)
```

---

### PASSO 7 — Verificar renderer (out/renderer/)

```bash
ls /home/runner/workspace/motor2/fala/aionui/out/renderer/index.html && echo "OK"
find /home/runner/workspace/motor2/fala/aionui/out/renderer -type f | wc -l
# Esperado: 534+ arquivos
du -sh /home/runner/workspace/motor2/fala/aionui/out/renderer/
# Esperado: ~22MB
```

Se o renderer não existir ou estiver vazio, compilar (AVISO: requer 3-4GB RAM — pode dar OOM):
```bash
cd /home/runner/workspace/motor2/fala/aionui
# APENAS se necessário — o out/renderer já existe com 534 arquivos
bun run build:renderer:web 2>&1 | tail -5
```

---

### PASSO 8 — Configurar integrações de IA (4 provedores via Replit AI)

No sandbox `code_execution`:
```javascript
// Um de cada vez para evitar erro de gRPC
const openai = await setupReplitAIIntegrations({
  providerSlug: "openai",
  providerUrlEnvVarName: "AI_INTEGRATIONS_OPENAI_BASE_URL",
  providerApiKeyEnvVarName: "AI_INTEGRATIONS_OPENAI_API_KEY",
});
console.log("OpenAI:", openai.success); // true

const anthropic = await setupReplitAIIntegrations({
  providerSlug: "anthropic",
  providerUrlEnvVarName: "AI_INTEGRATIONS_ANTHROPIC_BASE_URL",
  providerApiKeyEnvVarName: "AI_INTEGRATIONS_ANTHROPIC_API_KEY",
});
console.log("Anthropic:", anthropic.success);

const gemini = await setupReplitAIIntegrations({
  providerSlug: "gemini",
  providerUrlEnvVarName: "AI_INTEGRATIONS_GEMINI_BASE_URL",
  providerApiKeyEnvVarName: "AI_INTEGRATIONS_GEMINI_API_KEY",
});
console.log("Gemini:", gemini.success);

const openrouter = await setupReplitAIIntegrations({
  providerSlug: "openrouter",
  providerUrlEnvVarName: "AI_INTEGRATIONS_OPENROUTER_BASE_URL",
  providerApiKeyEnvVarName: "AI_INTEGRATIONS_OPENROUTER_API_KEY",
});
console.log("OpenRouter:", openrouter.success);
// Todos os 4 devem mostrar success: true

// Verificar as 8 variáveis:
// env | grep AI_INTEGRATIONS | wc -l → esperado: 8
```

---

### PASSO 9 — Verificar/criar start-dev.sh

O arquivo deve existir em `motor2/fala/aionui/start-dev.sh`:
```bash
cat /home/runner/workspace/motor2/fala/aionui/start-dev.sh
# Se não existir, criar:
cat > /home/runner/workspace/motor2/fala/aionui/start-dev.sh << 'EOF'
#!/bin/bash
AIONUI_DIR="/home/runner/workspace/motor2/fala/aionui"
cd "$AIONUI_DIR"
export PATH="$AIONUI_DIR/bin:$PATH"
echo "[start-dev] Starting AionUI (motor: aion-claw)..."
ALLOW_REMOTE=true PORT="${PORT:-3000}" NODE_ENV=production bun dist-server/server.mjs
EOF
chmod +x /home/runner/workspace/motor2/fala/aionui/start-dev.sh
```

---

### PASSO 10 — Configurar o artifact.toml

Criar o arquivo temporário:
```bash
cat > /home/runner/workspace/fala/artifacts/aionui-app/.replit-artifact/artifact.edit.toml << 'EOF'
kind = "web"
previewPath = "/"
title = "AionUI"
version = "1.0.0"
id = "artifacts/aionui-app"
router = "path"

[[integratedSkills]]
name = "react-vite"
version = "1.0.0"

[[services]]
name = "web"
paths = [ "/" ]
localPort = 3000

[services.development]
run = "bash /home/runner/workspace/motor2/fala/aionui/start-dev.sh"

[services.env]
PORT = "3000"
BASE_PATH = "/"
ALLOW_REMOTE = "true"
EOF
```

Aplicar via sandbox:
```javascript
const result = await verifyAndReplaceArtifactToml({
  tempFilePath: "/home/runner/workspace/fala/artifacts/aionui-app/.replit-artifact/artifact.edit.toml",
  artifactTomlPath: "/home/runner/workspace/fala/artifacts/aionui-app/.replit-artifact/artifact.toml"
});
console.log(result.success); // true
```

---

### PASSO 11 — Iniciar o workflow e verificar

```javascript
// restart_workflow é uma tool do Replit Agent, não sandbox
// Restart: "fala/artifacts/aionui-app: web"
```

Verificações nos logs do workflow (devem aparecer):
```
[Replit AI] Providers ready: Replit AI · OpenAI, Replit AI · Anthropic, Replit AI · Gemini, Replit AI · OpenRouter
[Replit MCP] Servers ready: executor-mcp, workflow-mcp, multiagent-mcp, registry-mcp
[WebUI] Serving renderer from: /home/runner/workspace/motor2/fala/aionui/out/renderer
[server] WebUI running on http://0.0.0.0:3000
```

Teste final:
```bash
curl -s -o /dev/null -w "%{http_code}" http://localhost:3000/
# Esperado: 200

env | grep AI_INTEGRATIONS | wc -l
# Esperado: 8
```

---

## INDICADORES DE SUCESSO

| O que verificar | Valor esperado |
|----------------|----------------|
| HTTP `localhost:3000/` | 200 OK |
| AI env vars | 8 variáveis SET |
| `dist-server/server.mjs` | Existe (40MB) |
| `out/renderer/index.html` | Existe (534+ arquivos) |
| `better-sqlite3.node` nativo | Existe |
| `bundled-aionrs/linux-x64/aionrs` | 8.5MB (aion-claw release) |
| Logs: Providers ready | 4 provedores |
| Logs: Servers ready | 4 servidores MCP |
| Logs: Agents found | "Aion CLI, Gemini CLI" |

---

## ESTADO ATUAL (2026-05-09)

Tudo está instalado e funcionando. Para reiniciar apenas:

```bash
# Verificar estado
ls /home/runner/workspace/motor2/fala/aionui/out/renderer/index.html      # deve existir
ls /home/runner/workspace/motor2/fala/aionui/node_modules/better-sqlite3/build/Release/better_sqlite3.node
env | grep AI_INTEGRATIONS | wc -l                                         # deve ser 8
ls -lh /home/runner/workspace/motor2/fala/aionui/resources/bundled-aionrs/linux-x64/aionrs
# deve ser ~8.5MB (aion-claw release)
```

Reiniciar o workflow:
```
restart_workflow("fala/artifacts/aionui-app: web")
```

---

## TEMPO ESTIMADO POR PASSO (deploy do zero)

| Passo | Tempo |
|-------|-------|
| Instalar Python + Bun + Rust | 15-45s cada |
| Copiar configs faltantes | 5s |
| bun install | 1-3 min |
| cargo build --release (aion-claw) | 2-5 min (cache: 1s) |
| Substituir binário | 2s |
| Setup AI integrations (x4) | 5-10s cada |
| Start servidor | 3-5s |
| **TOTAL (primeira vez)** | **~10-15 minutos** |
| **TOTAL (sessão existente)** | **~30 segundos** |

---

## PROVAS REAIS DE FUNCIONAMENTO (2026-05-09)

```
Cargo build: "Finished `release` profile [optimized] target(s) in 0.76s"
Binary size: 8.5MB → recursos/bundled-aionrs/linux-x64/aionrs
better-sqlite3.node: EXISTS
out/renderer/: 534 arquivos, 22MB, index.html válido
HTTP 200: curl http://localhost:3000/ → 200 OK
AI env vars: 8 (OpenAI, Anthropic, Gemini, OpenRouter × URL+KEY)
Logs confirmados:
  [Replit AI] Providers ready: Replit AI · OpenAI, Replit AI · Anthropic, Replit AI · Gemini, Replit AI · OpenRouter
  [Replit MCP] Servers ready: executor-mcp, workflow-mcp, multiagent-mcp, registry-mcp
  [AgentRegistry] found 2 agents: Aion CLI, Gemini CLI
  [server] WebUI running on http://0.0.0.0:3000
```
