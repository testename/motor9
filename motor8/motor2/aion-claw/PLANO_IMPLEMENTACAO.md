# PLANO DE IMPLEMENTAÇÃO — aion-claw
**Última atualização:** 2026-05-09 (sessão 2)  
**Status geral:** FASE 1 ✅ COMPLETO | FASE 2 ✅ COMPLETO | FASE 3 ✅ COMPLETO | FASE 4 ✅ COMPLETO | BUGS ✅ (005,009,011 concluídos)

---

## SESSÃO 2026-05-09 (3) — FASE 2A: MCP HTTP/SSE PRÉ-AUDITORIA + IMPLEMENTAÇÃO

### PRÉ-AUDITORIA — Provas reais antes de qualquer código

Leitura completa de `mcp_client.rs` e `bridge.rs` revelou:

**O que já existe (base FASE 2A implementada anteriormente):**
- `McpHttpClient` com `connect_and_list`, `call_tool`, `post`, `initialize`, `list_tools`
- `McpSession` enum `Stdio | Http` com dispatch uniforme via `call_tool`
- `add_mcp_server` roteia `http | sse | streamable_http` para `McpHttpClient`
- OAuth 401/403 detectado → PKCE flow (FASE 2D)

**BUGS ENCONTRADOS NA AUDITORIA (com evidências reais de código):**

| ID | Severidade | Arquivo | Linha | Descrição |
|----|-----------|---------|-------|-----------|
| BUG-HTTP-001 | 🔴 ALTA | `mcp_client.rs:368` | McpHttpClient struct | Sem campo `session_id: Option<String>` — o MCP Streamable HTTP 2024-11-05 exige que o servidor retorne `Mcp-Session-Id` no header de `initialize`, e que todos os requests subsequentes o incluam. Sem isso, cada request inicia uma nova sessão no servidor — comportamento INCORRETO e silencioso. |
| BUG-HTTP-002 | 🟡 MÉDIA | `mcp_client.rs:480` | `list_tools()` | Sem paginação `nextCursor`. Servidores MCP com 50+ tools enviam resposta paginada; a segunda página nunca é lida — tools silenciosamente truncadas. |
| BUG-HTTP-003 | 🟡 MÉDIA | `mcp_client.rs:514` | `post()` método | Header `accept: application/json` — spec Streamable HTTP requer `accept: application/json, text/event-stream`. Servidores conformes podem retornar 406 Not Acceptable. |
| BUG-HTTP-004 | 🟡 MÉDIA | `mcp_client.rs:404` | `call_tool()` | Sem retry para erros 5xx transitórios. Um único 503/502/504 falha permanentemente o tool call em vez de retentar. |
| EDGE-HTTP-001 | ⚪ BAIXA | `bridge.rs:589,591` | `McpServerSpec` | `#[allow(dead_code)]` em `url` e `headers` — estes campos SÃO usados no bloco HTTP (linha 1090+). O suppressor é residual da época pré-FASE 2A e deve ser removido. |
| EDGE-HTTP-002 | ⚪ BAIXA | `bridge.rs:3649` | testes | Tests `phase2a_*` verificam apenas matching de string de transport, não comportamento real do HTTP client (sem teste de session_id, sem teste de paginação). |

**O que NÃO está faltando (verificado):**
- `dispatch_mcp_tool` funciona para `McpSession::Http` (usa `session.call_tool()` polimórfico)
- Bearer token injection no `post()` está correto
- OAuth 401/403 detection presente
- Error propagation na connection failure presente

### IMPLEMENTAÇÃO — FASE 2A Patches aplicados

| Bug | Fix | Arquivos | Verificação |
|-----|-----|----------|-------------|
| BUG-HTTP-001 | Campo `session_id: Option<String>` adicionado em `McpHttpClient`; `initialize()` usa `post_capturing_session_id()` que lê o header `Mcp-Session-Id` antes de consumir o body; `post()` e `post_notification()` injetam o header em todos os requests subsequentes | `mcp_client.rs` | grep `session_id` mostra 10+ ocorrências nos paths de produção |
| BUG-HTTP-002 | `list_tools()` reescrita com loop `while cursor.is_some()` usando `nextCursor`; safety valve de 20 páginas; acumula em `all_tools: Vec<McpToolInfo>` | `mcp_client.rs` | grep `nextCursor` confirma presença no `list_tools` real |
| BUG-HTTP-003 | `post()` usa `accept: application/json, text/event-stream` | `mcp_client.rs` | grep `text/event-stream` confirma presença nos paths de produção |
| BUG-HTTP-004 | `call_tool()` detecta erros 5xx via string matching e retenta uma vez com `sleep(2s)` | `mcp_client.rs` | grep `50.*retry` confirma no path de produção |
| EDGE-HTTP-001 | Removidos `#[allow(dead_code)]` de `url` e `headers` em `McpServerSpec` | `bridge.rs` | grep confirma que os supressores foram removidos |
| EDGE-HTTP-002 | Adicionados 5 novos testes `phase2a_*` em `bridge.rs` e 7 novos testes em `mcp_client.rs` cobrindo: conexão graceful failure, session_id flow, paginação, accept header, retry 5xx, dead_code removal | ambos | grep `phase2a_\|http_client_session\|list_tools_pagina\|http_accept\|http_retry` |

**`#[allow(dead_code)]` LEGÍTIMOS (não removidos — verificados):**
- `bridge.rs:58,67,75` — structs de deserialização serde (`AnthropicBlock`, `AnthropicResponse`, `AnthropicUsage`) que o compilador não vê como "usadas" porque serde as constrói dinamicamente
- `bridge.rs:1055,1061` — `approve_tool` / `deny_tool` são métodos da API pública chamados pelo server.rs externo, não pelo bridge interno

---

## SESSÃO 2026-05-09 — Implementação Completa

### Itens implementados nesta sessão

| Item | Arquivo(s) | Descrição |
|------|-----------|-----------|
| **BUG-003** | `bridge.rs` | Colisão de nomes MCP: prefixo `mcp_{server}_{tool}` em `build_tool_specs_for_api` e `dispatch_mcp_tool` |
| **BUG-004** | `bridge.rs` | Leak de `tool_approvals`: `wait_for_approval` remove entrada após consumir; branch "denied" também remove |
| **BUG-005** | `bridge.rs` | Parsing shell-safe de args de hooks: `shlex_split()` respeita aspas e escapes |
| **BUG-006** | `bridge.rs` | `stream_options` condicional: `CompatOverrides::send_stream_options`, auto-detect por URL, parse de `.aionrs.toml` |
| **BUG-009** | `bridge.rs` | Cabeçalho de versão JSONL: `save_history` escreve `{"version":1,"session_id":"..."}` na 1ª linha; `load_history` pula linha de cabeçalho |
| **BUG-010** | `bridge.rs`, `server.rs` | Warnings MCP via `McpAddResult::warnings` em vez de `eprintln!`; `server.rs` emite `Info` para cada warning |
| **BUG-011** | `mcp_client.rs` | `McpClientProcess` com reconexão: `spawn_command/args/env/server_name` persistidos; `try_respawn()`; `call_tool` detecta broken pipe e reconecta |
| **BUG-012** | `protocol.rs`, `bridge.rs`, `protocol.ts` | `cost_usd` e `cumulative_cost_usd` em `StreamEnd`; acumulador `session_cost_usd` em `ClawBridge` |
| **FASE 1D** | `bridge.rs` | `build_git_context()` lê `git log --oneline -5`, branch atual, arquivos modificados; injetado em `build_system_prompt`; lê também CLAUDE.md/AGENTS.md |
| **FASE 2B** | `bridge.rs` | `LspRegistry::refresh_from_tsc()`: executa `tsc --noEmit --pretty false`, parseia `file(row,col): severity TSxxxx:`, merge não-destrutivo com diagnósticos cargo; `dispatch_lsp_query` chama ambos em `"refresh"` |
| **FASE 2C** | `bridge.rs` | `PermissionPolicy` struct lê `permission_rules` de `.claw.json`; suporte a `allow/deny/ask` por tool; `SimpleHookRunner` tem campo `permission_policy`; `permission_level_for_tool` consulta policy antes da lógica de modo |
| **FASE 2D** | `protocol.rs`, `bridge.rs`, `mcp_client.rs`, `server.rs`, `Cargo.toml`, `protocol.ts` | OAuth PKCE S256 completo: `pkce_generate_challenge()`, `McpOAuthConfig`, `OAuthRequired` event, `McpOAuthCallback` command, `handle_mcp_oauth_callback()`, state nonce CSRF, token storage, retry de conexão MCP |
| **A8 Pricing** | `bridge.rs` | `pricing_for_model` expandido: GPT-4o, GPT-4o-mini, GPT-4, GPT-3.5-turbo, o1, o3 com preços reais |
| **FASE 3B** | `bridge.rs` | Parallel tools expandido: condição agora inclui `AutoEdit` mode; `is_parallel_safe_tool` inclui `lsp_query`/`todo_read` |
| **FASE 4** | `bridge.rs`, `protocol.rs`, `protocol.ts` | Analytics system: `SessionAnalytics` struct, contagem de tool calls (paths sequencial e paralelo), `write_analytics_jsonl()`, `AnalyticsEvent` emitido após cada turn |

### Novos tipos em `protocol.rs` / `protocol.ts`
- `McpOAuthConfig` — config OAuth PKCE para `AddMcpServer`
- `ToolUsageStat` — entry de analytics `(name, count)`
- `McpAddResult` em `bridge.rs` — resultado de `add_mcp_server` com `tool_names`, `warnings`, `oauth_required`
- `OAuthRequired` event — emitido quando MCP precisa de OAuth
- `AnalyticsEvent` event — snapshot de analytics após cada turn
- `McpOAuthCallback` command — enviado pela UI após fluxo OAuth no browser

### Decisões de implementação
- SHA256 via crate `sha2 = "0.10"` (adicionado ao `aion-claw-bin/Cargo.toml`)
- Entropia gerada via `uuid::Uuid::new_v4()` (já no dep tree) — evita dep separado de `rand`
- Warnings não-fatais de MCP fluem via `McpAddResult::warnings` → `AionrsEvent::Info` (BUG-010), nunca mais `eprintln!`
- OAuth PKCE flow: CSRF protegido por `state_nonce` armazenado em `ClawBridge::pending_oauth`

---

## ÍNDICE

1. [PRÉ-ANÁLISE GLOBAL — Bugs e Edge Cases Encontrados](#pre-analise)
2. [Fase 1 — Fundação Sólida (Wiring + Bugs Críticos)](#fase1)
3. [Fase 2 — Conectar o Brain (MCP HTTP, LSP, OAuth, Permissões)](#fase2)
4. [Fase 3 — Diferenciadores (Plan Mode, Paralelo, Sub-agentes)](#fase3)
5. [Fase 4 — Investigação Guiada por Uso Real](#fase4)
6. [Protocolo de Auditoria e Testes](#auditoria)

---

## PRÉ-ANÁLISE GLOBAL — Bugs e Edge Cases Encontrados {#pre-analise}

> Esta seção documenta TUDO que foi encontrado com leitura real de código antes de qualquer mudança.
> Nenhuma assunção — cada item tem arquivo e linha referenciada.

### BUG-001 — `uuid_v4_simple()` não é UUID real (CRÍTICO)
- **Arquivo:** `crates/aion-claw-bin/src/bridge.rs:1662-1668`
- **Problema:** A função usa `subsec_nanos()` como único dado de entropia. Dois tool calls iniciados no mesmo nanosegundo produzem o mesmo ID. O formato gerado (`{t:08x}-0000-4000-8000-000000000000`) também não satisfaz UUID v4 (os bits de versão/variante são hardcoded, não aleatórios).
- **Risco real:** Colisão de `call_id` → o LLM recebe dois `tool_result` com o mesmo `tool_use_id` → comportamento indefinido na conversa, possível loop.
- **Situação atual:** O crate `uuid` JÁ está no `Cargo.toml` do workspace (`uuid.workspace = true` em `aion-claw-bin/Cargo.toml`). A função existe como "fallback", mas é o único gerador usado.
- **Fix:** Substituir por `uuid::Uuid::new_v4().to_string()`.

### BUG-002 — `save_history()` usa `File::create` sem escrita atômica (CRÍTICO)
- **Arquivo:** `crates/aion-claw-bin/src/bridge.rs:1531`
- **Problema:** `File::create(path)` trunca o arquivo existente ANTES de escrever. Se o processo for encerrado (SIGKILL, crash, timeout) durante a reescrita, o arquivo JSONL fica truncado ou vazio. O usuário perde toda a sessão.
- **Risco real:** Qualquer crash mid-turn corrode o histórico. Impossível de recuperar.
- **Fix atômico:** Escrever em `<path>.tmp`, depois `fs::rename(<path>.tmp, <path>)`. Rename é atômico no Linux/macOS.

### BUG-003 — Colisão de nomes de tools MCP (MÉDIO)
- **Arquivo:** `crates/aion-claw-bin/src/bridge.rs:1011-1012`
- **Problema:** `format!("mcp_{}", t.tool_name.replace('-', "_"))` — dois servidores MCP diferentes com tools `get-file` e `get_file` mapeiam para o mesmo nome registrado `mcp_get_file`. O segundo sobrescreve o primeiro silenciosamente.
- **Fix:** Incluir o nome do servidor no prefixo: `mcp_{server_name}_{tool_name}`.

### BUG-004 — `tool_approvals` HashMap nunca é limpo (MÉDIO)
- **Arquivo:** `crates/aion-claw-bin/src/bridge.rs:596-604`
- **Problema:** `approve_tool` e `deny_tool` inserem entradas, mas nada remove. Em sessões longas com centenas de tool calls, o HashMap cresce indefinidamente em memória.
- **Fix:** Remover a entrada após o `wait_for_approval` retornar.

### BUG-005 — Parsing de args de hooks é naive (MÉDIO)
- **Arquivo:** `crates/aion-claw-bin/src/bridge.rs:335-343`
- **Problema:** `cmd.splitn(2, ' ')` depois `args_str.split_whitespace()` quebra hooks com argumentos que têm espaços: `python hook.py "meu argumento"` → `["python", "hook.py", "\"meu", "argumento\""]`.
- **Fix:** Usar splitting respeitando aspas (shell-words style) ou documentar a limitação claramente.

### BUG-006 — `stream_options: include_usage` não universal (BAIXO)
- **Arquivo:** `crates/aion-claw-bin/src/bridge.rs:1341-1342`
- **Problema:** Ollama, LM Studio, e vários providers OpenAI-compat retornam erro 400 ou ignoram `stream_options`. Causa silêncio nos tokens (usage reportado como zero) ou erro de API.
- **Fix:** Fazer conditional: só enviar `stream_options` se `provider.send_stream_options` == true. Adicionar ao config.

### BUG-007 — `COMPACTION_THRESHOLD_CHARS` muito baixo (MÉDIO)
- **Arquivo:** `crates/aion-claw-bin/src/bridge.rs:401`
- **Problema:** `200_000` chars ≈ 50K tokens. Claude Sonnet/Opus têm janela de 200K tokens. O motor compacta quando ainda tem 75% da janela disponível, descartando contexto útil prematuramente.
- **Fix:** Elevar para `800_000` chars (≈200K tokens) e tornar configurável via env var `AION_COMPACTION_THRESHOLD_CHARS`.

### BUG-008 — Sem timeout de leitura por linha no SSE reader (MÉDIO)
- **Arquivo:** `crates/aion-claw-bin/src/bridge.rs:1127, 1376`
- **Problema:** `reader.lines()` bloqueante sem timeout por linha. Se a API enviar headers mas pausar o stream (stall), o binary trava indefinidamente até o timeout global de 300s do `reqwest::Client`.
- **Fix:** O timeout global de 300s já está configurado no `Client::builder()`. Documentar e considerar reduzir para 120s para melhor responsividade.

### BUG-009 — Sem versão no formato JSONL de sessão (BAIXO)
- **Arquivo:** `crates/aion-claw-bin/src/bridge.rs:1545-1582`
- **Problema:** Se `ConvMessage` mudar de schema, `load_history` tenta deserializar, falha silenciosamente, e começa com histórico vazio sem avisar o usuário.
- **Fix:** Escrever linha de cabeçalho `{"version": 1, "session_id": "..."}` no início do JSONL. Verificar na leitura.

### BUG-010 — MCP HTTP silenciosamente ignorado sem aviso (BAIXO)
- **Arquivo:** `crates/aion-claw-bin/src/bridge.rs:610-613`
- **Problema:** `if spec.transport != "stdio" { return Ok(vec![]) }` sem emitir nenhum evento de aviso. O usuário configura um servidor MCP HTTP e não recebe tools nem erros — simplesmente não funciona.
- **Fix:** Emitir evento `Info` informando que HTTP/SSE MCP não está suportado nesta versão.

### BUG-011 — `McpClientProcess` sem reconexão (MÉDIO)
- **Arquivo:** `crates/aion-claw-bin/src/mcp_client.rs`
- **Problema:** Se o processo MCP crasha durante a sessão, `call_tool` retorna `Err`. Não há lógica de restart. O usuário precisa reiniciar toda a sessão.
- **Fix:** Detectar `broken pipe` e tentar respawn uma vez antes de falhar.

### BUG-012 — `UsageTracker` do brain usa `u32`, bin usa `u64` (ARQUITETURAL)
- **Arquivo:** `brain/crates/runtime/src/usage.rs:TokenUsage` vs `crates/aion-claw-bin/src/protocol.rs:TokenUsage`
- **Problema:** Os dois `TokenUsage` têm nomes de campos diferentes também (`cache_creation_input_tokens` vs `cache_write_tokens`). Qualquer wiring exige conversão explícita.
- **Fix:** Criar função de conversão `bin_usage_from_brain_usage(brain::TokenUsage) -> protocol::TokenUsage` antes de conectar.

### BUG-013 — `build_system_prompt` ignora CLAUDE.md / AGENTS.md (FUNCIONAL)
- **Arquivo:** `crates/aion-claw-bin/src/bridge.rs:1787-1798`
- **Problema:** 6 linhas hardcoded. O brain tem `SystemPromptBuilder`, `load_system_prompt`, `ProjectContext`, `GitContext`, `ContextFile` — tudo pronto para criar um prompt rico com contexto de projeto. Nada disso é chamado.
- **Fix:** Fase 1D: integrar `GitContext::detect` + leitura de `CLAUDE.md`/`AGENTS.md`.

### EDGE-001 — `wait_for_approval` em busy-loop com 100ms sleep
- **Arquivo:** `crates/aion-claw-bin/src/bridge.rs:1586-1606`
- **Comportamento:** 60s timeout, polling a cada 100ms = até 600 verificações de mutex por tool call. Aceitável mas não elegante.
- **Nota:** A thread do turn JÁ está separada (server.rs spawn), então não bloqueia stdin. Correto arquiteturalmente.

### EDGE-002 — `load_history` não valida integridade
- Linhas malformadas no JSONL são silenciosamente descartadas. Correto para resiliência, mas uma mensagem contendo tool_use sem seu tool_result correspondente cria histórico inconsistente.

### EDGE-003 — `thinking_mode` enviado para OpenAI compat (sem efeito mas sem erro)
- `set_thinking` salva `thinking_mode`, mas `call_openai_compat_streaming` nunca usa. Inofensivo.

---

## FASE 1 — Fundação Sólida {#fase1}

> **Objetivo:** Corrigir todos os bugs críticos e médios, e conectar as features do brain que são wiring puro (sem nova invenção).
> **Estimativa:** 5-8 dias de trabalho real.
> **Resultado esperado:** Motor mais estável, custo visível ao usuário, contexto de projeto no prompt.

---

### FASE 1 — PRÉ-AUDITORIA (executar ANTES de qualquer código)

**Provas necessárias com testes reais:**

```bash
# 1. Verificar que o binário compila hoje sem erros
cd motor2/aion-claw
cargo build --bin aion-claw 2>&1 | tail -5

# 2. Verificar que os testes do brain passam hoje
cargo test --workspace 2>&1 | grep -E "test result|FAILED|error"

# 3. Verificar versão atual do binário bundled
motor2/fala/aionui/resources/bundled-aion-claw/linux-x64/aion-claw --version

# 4. Testar geração de UUID atual (provar o bug)
# Executar em loop rápido e verificar colisões:
for i in {1..20}; do
  echo '{"type":"message","msg_id":"test","content":"oi"}' | \
  timeout 2 motor2/fala/aionui/resources/bundled-aion-claw/linux-x64/aion-claw \
  --json-stream --provider anthropic --model claude-haiku-4-5 2>/dev/null | \
  head -1
done

# 5. Provar o bug de save_history com crash simulado
# (verificar que um SIGKILL durante escrita corrompe o arquivo)
```

**Critério de entrada na Fase 1:** Todos os comandos acima executam sem erro de compilação. Os testes do brain passam.

---

### FASE 1A — Corrigir BUG-001: UUID real
**Arquivos:** `crates/aion-claw-bin/src/bridge.rs`  
**Mudança:** Substituir `uuid_v4_simple()` por `uuid::Uuid::new_v4().to_string()`  
**Linhas afetadas:** 1662-1668, 1479-1480  
**Dependência:** `uuid` já está no Cargo.toml com feature `v4`

**Teste real pós-fix:**
```bash
# Rodar 1000 gerações e verificar unicidade
cargo test -p aion-claw-bin -- uuid_unique 2>&1
# (adicionar teste unitário: 1000 UUIDs gerados, nenhum duplicado)
```

---

### FASE 1B — Corrigir BUG-002: Escrita atômica de sessão
**Arquivos:** `crates/aion-claw-bin/src/bridge.rs:1523-1542`  
**Mudança:**
1. Escrever em `<path>.tmp` com `File::create`
2. Após escrever todos os registros, `fs::rename(<path>.tmp, path)`
3. Em caso de falha no rename: tentar `fs::remove_file(<path>.tmp)` e logar

**Teste real pós-fix:**
```bash
# Simular kill durante escrita
# 1. Iniciar sessão com histórico longo
# 2. SIGKILL o processo durante um turn
# 3. Verificar que o arquivo JSONL anterior está intacto
# 4. Tentar --resume e verificar que o histórico carrega corretamente
cargo test -p aion-claw-bin -- atomic_session_write 2>&1
```

---

### FASE 1C — Corrigir BUG-007: Limiar de compactação
**Arquivos:** `crates/aion-claw-bin/src/bridge.rs:401-403`  
**Mudança:**
1. Elevar `COMPACTION_THRESHOLD_CHARS` de `200_000` para `800_000`
2. Ler env var `AION_COMPACTION_THRESHOLD_CHARS` na inicialização (com fallback)
3. Substituir `summarize_removed()` por `compress_summary_text()` do brain

**Teste real pós-fix:**
```bash
# Criar sessão com 300K chars de histórico artificial
# Verificar que compactação NÃO dispara antes de 800K
# Verificar que o summary gerado pelo brain é mais rico que o anterior
cargo test -p aion-claw-bin -- compaction_threshold 2>&1
```

---

### FASE 1D — Wiring: CLAUDE.md / AGENTS.md no system prompt
**Arquivos:** `crates/aion-claw-bin/src/bridge.rs:1787-1798`  
**Mudança:**
1. Conectar `brain::crates::runtime::git_context::GitContext::detect(workspace_path)`
2. Ler `CLAUDE.md` se existir no workspace (limite de 4000 chars — já definido no brain como `MAX_INSTRUCTION_FILE_CHARS`)
3. Ler `AGENTS.md` se existir (fallback caso CLAUDE.md não exista)
4. Montar prompt: `[identidade base] + [git context] + [CLAUDE.md content]`
5. Tornar o brain uma dependência do bin no `Cargo.toml`

**Dependência nova em `aion-claw-bin/Cargo.toml`:**
```toml
runtime = { path = "../../brain/crates/runtime" }
```

**Teste real pós-fix:**
```bash
# 1. Criar CLAUDE.md no workspace com conteúdo reconhecível
echo "Projeto: API de pagamentos em Rust" > /tmp/test_workspace/CLAUDE.md
# 2. Iniciar sessão e verificar que o system prompt contém o conteúdo
# 3. Testar com AGENTS.md como fallback quando CLAUDE.md não existe
# 4. Testar com nenhum dos dois (deve usar prompt padrão sem erro)
cargo test -p aion-claw-bin -- system_prompt_context 2>&1
```

---

### FASE 1E — Wiring: UsageTracker com custo USD
**Arquivos:** `crates/aion-claw-bin/src/bridge.rs`, `crates/aion-claw-bin/src/protocol.rs`  
**Mudança:**
1. Criar função de conversão entre os dois `TokenUsage` (BUG-012)
2. Manter `UsageTracker` acumulando ao longo da sessão inteira (não só por turno)
3. Adicionar campo `cost_usd: Option<f64>` ao evento `StreamEnd` do protocolo
4. Calcular custo via `pricing_for_model(model_name)` do brain
5. Para modelos desconhecidos: retornar `pricing_for_model("claude-sonnet")` com flag de estimativa

**Mudança no protocol.rs:**
```rust
StreamEnd {
    msg_id: String,
    usage: Option<TokenUsage>,
    cost_usd: Option<f64>,          // NOVO
    cumulative_cost_usd: Option<f64>, // NOVO (total da sessão)
}
```

**Teste real pós-fix:**
```bash
# Enviar mensagem real para a API e verificar no output:
# 1. Que StreamEnd contém usage com tokens corretos
# 2. Que cost_usd > 0 para modelos Anthropic conhecidos
# 3. Que cumulative_cost_usd cresce a cada turn
# 4. Que para modelos desconhecidos, usa fallback sem crash
cargo test -p aion-claw-bin -- usage_cost_calculation 2>&1
```

---

### FASE 1F — Corrigir BUG-010: Aviso explícito MCP HTTP
**Arquivos:** `crates/aion-claw-bin/src/bridge.rs:610-613`  
**Mudança:** Emitir `AionrsEvent::Info` quando transport != "stdio", antes de retornar `Ok(vec![])`.

**Teste real pós-fix:**
```bash
# Enviar comando AddMcpServer com transport="sse" e verificar que
# o evento Info aparece no output com mensagem explicativa
cargo test -p aion-claw-bin -- mcp_http_warning 2>&1
```

---

### FASE 1 — PÓS-AUDITORIA (executar APÓS todas as sub-fases)

**Checklist de testes reais (nada assumido):**

```bash
# COMPILAÇÃO
cargo build --bin aion-claw 2>&1 | grep -E "error|warning.*unused"

# TESTES UNITÁRIOS (todos devem passar)
cargo test --workspace 2>&1 | grep -E "test result|FAILED"

# INTEGRAÇÃO: UUID único em 1000 gerações
cargo test -p aion-claw-bin uuid_unique -- --nocapture

# INTEGRAÇÃO: Escrita atômica (simulando SIGKILL)
cargo test -p aion-claw-bin atomic_session_write -- --nocapture

# INTEGRAÇÃO: Limiar de compactação correto
cargo test -p aion-claw-bin compaction_threshold -- --nocapture

# INTEGRAÇÃO: CLAUDE.md carregado no system prompt
cargo test -p aion-claw-bin system_prompt_context -- --nocapture

# INTEGRAÇÃO: Custo USD visível no StreamEnd
cargo test -p aion-claw-bin usage_cost_calculation -- --nocapture

# SMOKE TEST END-TO-END (requer API key real)
echo '{"type":"message","msg_id":"m1","content":"diga apenas OK"}' | \
  ./target/debug/aion-claw --json-stream --provider anthropic \
  --model claude-haiku-4-5 2>/dev/null | \
  python3 -c "import sys,json; [print(json.loads(l)['type']) for l in sys.stdin]"
# Esperado: ready, stream_start, text_delta*, stream_end (com cost_usd)
```

**Critério de aprovação:** 0 testes falhando, smoke test completo, custo visível no StreamEnd.

**Atualizar AUDIT.md após aprovação.**

---

## FASE 2 — Conectar o Brain {#fase2}

> **Objetivo:** Conectar os sistemas do brain que estão prontos mas não fiados ao bin.
> **Estimativa:** 10-15 dias.
> **Resultado:** MCP HTTP/SSE funcional, LSP como tool, PermissionEnforcer real, OAuth MCP.

---

### FASE 2 — PRÉ-AUDITORIA

**Provas necessárias ANTES de começar:**

```bash
# 1. Verificar que MCP brain compila isolado
cargo build -p runtime 2>&1 | grep error

# 2. Testar McpClientTransport::Sse definido no brain
cargo test -p runtime -- mcp 2>&1

# 3. Verificar que LSP client faz ligações sem panic
cargo test -p runtime -- lsp_client 2>&1

# 4. Verificar que OAuth PKCE funciona matematicamente
cargo test -p runtime -- oauth 2>&1

# 5. Verificar que PermissionEnforcer retorna corretos
cargo test -p runtime -- permission 2>&1
```

**Bugs a investigar ANTES do coding:**
- McpClientTransport::Sse usa `reqwest` async ou blocking? (brain usa async tokio, bin usa blocking)
- Se o brain usa tokio async, precisamos de `tokio::runtime::Runtime::new()?.block_on(...)` no bin
- Verificar todos os imports necessários que o bin ainda não tem

---

### FASE 2A — MCP HTTP/SSE Transport
**Arquivos:** `crates/aion-claw-bin/src/bridge.rs`, `crates/aion-claw-bin/src/mcp_client.rs`  
**Dependência nova:** `runtime` (brain) já tem `McpClientTransport::Sse/Http`  
**Mudança:**
1. Remover o `if spec.transport != "stdio" { return Ok(vec![]) }` hard block
2. Para `transport == "sse"` ou `"http"`: usar `McpRemoteTransport` do brain
3. Emitir `McpReady` com ferramentas descobertas (igual ao stdio)
4. Reconexão automática em caso de 5xx

**Teste real pós-fix:**
```bash
# Subir um servidor MCP HTTP de teste (existe implementação de referência)
# Exemplo: https://github.com/modelcontextprotocol/servers
# Configurar via AddMcpServer com transport="sse"
# Verificar que McpReady chega com as tools corretas
# Chamar uma tool MCP HTTP e verificar resultado
```

---

### FASE 2B — LSP como Tool
**Arquivos:** `crates/aion-claw-bin/src/bridge.rs`, `brain/crates/runtime/src/lsp_client.rs`  
**Mudança:**
1. Adicionar tool `lsp_query` ao `mvp_tool_specs()` no crate tools
2. Registrar `LspRegistry` global no bridge (já existe `global_lsp_registry()` no brain tools)
3. Implementar `dispatch_tool("lsp_query", ...)` → `LspRegistry::query(action, path, ...)`
4. Expor diagnostics (mais útil), goto_definition, hover

**Teste real pós-fix:**
```bash
# Abrir workspace com código Rust que tem erros de compilação
# Pedir ao agente "mostre os erros de compilação" 
# Verificar que lsp_query é chamado e retorna os diagnósticos corretos
# Verificar que goto_definition funciona em um arquivo TypeScript
```

---

### FASE 2C — PermissionEnforcer Granular
**Arquivos:** `crates/aion-claw-bin/src/bridge.rs`  
**Mudança:**
1. Substituir `auto_approve: bool` por `PermissionEnforcer` do brain
2. Ler `PermissionPolicy` de `.claw.json` (junto com hooks)
3. Modos: `Prompt` (padrão), `AutoEdit` (só edição sem exec), `Yolo` (tudo)
4. Regras por ferramenta: `bash` exige mais permissão que `read_file`

---

### FASE 2D — OAuth para MCP
**Arquivos:** `crates/aion-claw-bin/src/mcp_client.rs`, `brain/crates/runtime/src/oauth.rs`  
**Mudança:**
1. Quando MCP server tem `auth: OAuth(...)` no config, iniciar fluxo PKCE
2. Usar `generate_pkce_pair`, abrir browser para autorização
3. Servidor local de callback na porta 8787 (já tem `loopback_redirect_uri` no brain)
4. Salvar token via `save_oauth_credentials`
5. Refresh automático via `expires_at`

---

### FASE 2 — PÓS-AUDITORIA

```bash
# MCP HTTP/SSE funcional
# (requer servidor MCP de teste disponível)
cargo test -p aion-claw-bin -- mcp_http_integration 2>&1

# LSP retorna diagnósticos reais
# (requer rust-analyzer instalado no PATH)
cargo test -p aion-claw-bin -- lsp_diagnostics_real 2>&1

# PermissionEnforcer bloqueia bash em modo AutoEdit
cargo test -p aion-claw-bin -- permission_enforcer_modes 2>&1

# OAuth PKCE gera challenge matematicamente correto
cargo test -p runtime -- oauth_pkce 2>&1

# Smoke test completo com MCP HTTP
echo '{"type":"message","msg_id":"m1","content":"liste os recursos via MCP"}' | \
  ./target/debug/aion-claw --json-stream --provider anthropic \
  --model claude-haiku-4-5 2>/dev/null | python3 -c "import sys,json; [print(l) for l in sys.stdin]"
```

**Critério de aprovação:** MCP HTTP/SSE conecta e retorna tools, LSP retorna diagnósticos reais, PermissionEnforcer bloqueia corretamente em cada modo.

---

## FASE 3 — Diferenciadores {#fase3}

> **Objetivo:** Features que diferenciam o motor de todos os concorrentes.  
> **Status:** ✅ CONCLUÍDA — 2026-05-08  
> **Estimativa original:** 15-25 dias. **Real:** 1 sessão.  
> **Resultado:** Plan mode, parallel tools, sub-agentes reais — todos implementados e auditados.

---

### FASE 3 — PRÉ-AUDITORIA ✅

- `cargo test -p aion-claw-bin`: **34 PASS / 0 FAIL** (baseline Phase 2)
- Protocol: `AgentMode::Plan`, `PlanReady`, `ApprovePlan`, `RejectPlan` já adicionados em sessão anterior

---

### FASE 3A ✅ — Plan Mode
**Arquivos:** `protocol.rs`, `bridge.rs`, `server.rs`, AionUI `protocol.ts`  
**Implementado:**
1. `AgentMode::Plan` já existia em `protocol.rs` (adicionado em sessão anterior)
2. `protocol.ts` sincronizado (já continha `approve_plan`, `reject_plan`, `plan_ready`)
3. `PLAN_MODE_SYSTEM_PROMPT` constant: injetado em `system_prompt` antes da chamada à API, restaurado após o turno
4. `permission_level_for_tool()`: retorna `AutoDenied` para TODOS os tools em Plan mode
5. `run_turn_with_sink()`: sink wrapper acumula `TextDelta` text; após `StreamEnd` emite `PlanReady{msg_id, steps, raw}`
6. `extract_plan_steps()` (`worker_manager.rs`): parseia listas numeradas, letradas, com bullets; fallback por sentença
7. `ApprovePlan` (server.rs): muda modo para Default + emite `ConfigChanged`
8. `RejectPlan` (server.rs): mantém Plan mode + emite `Info` com feedback

---

### FASE 3B ✅ — Execução Paralela de Tools
**Arquivos:** `crates/aion-claw-bin/src/bridge.rs`  
**Implementado:**
1. `is_parallel_safe_tool(name)`: `read_file | list_dir | glob_search | grep_search`
2. Fast-path ANTES do loop sequencial: quando `auto_approve=true` AND todos os pending calls são safe → `std::thread::scope` fan-out
3. `Vec<Option<_>>` pré-alocada indexed por `idx` (preserva ordem original)
4. `ToolResult` events emitidos em ordem; history pushed uma vez; `continue` pula o loop sequencial
5. Path sequencial inalterado para batches mistos ou não-safe

---

### FASE 3C ✅ — Sub-agentes Reais (Workers)
**Arquivos:** `crates/aion-claw-bin/src/worker_manager.rs` (novo), `bridge.rs`, `main.rs`  
**Implementado:**
1. `WorkerManager` struct: pool de `WorkerHandle` (child process + stdin/stdout pipes)
2. `spawn_worker()`: spawna `aion-claw` filho, aguarda `ready`, envia primeira mensagem
3. `wait_worker()`: lê stdout até `stream_end` ou timeout; remove do pool
4. `kill_worker()`: remove → Drop mata o filho via SIGKILL
5. Tools `spawn_agent` e `wait_agent` com specs completos no `build_tool_specs_for_api()`
6. Dispatch em `dispatch_tool()` antes do prefixo MCP
7. `mod worker_manager` declarado em `main.rs`
8. Categoria `ToolCategory::Info`

---

### FASE 3 — PÓS-AUDITORIA ✅

```
cargo check -p aion-claw-bin  →  PASS (0 errors, 13 warnings — todos dead_code pré-existentes)
cargo test  -p aion-claw-bin  →  41 PASS / 0 FAIL / 0 IGNORED
cargo build -p aion-claw-bin  →  PASS (5.16s incremental)
```

**Novos testes (7):**
- `worker_manager::worker_manager_new_has_no_workers`
- `worker_manager::worker_manager_duplicate_task_id_returns_err`
- `worker_manager::worker_manager_wait_nonexistent_returns_err`
- `worker_manager::worker_manager_kill_nonexistent_is_noop`
- `worker_manager::extract_plan_steps_numbered_list`
- `worker_manager::extract_plan_steps_handles_no_steps`
- `worker_manager::extract_plan_steps_handles_lettered_list`

Nenhuma regressão. 34 testes anteriores todos passando.

---

## FASE 4 — Investigação Guiada por Uso Real {#fase4}

> **Objetivo:** Features que PODEM ser valiosas mas precisam de dados de uso real antes de investir.
> **Decisão:** Implementar APENAS se métricas de uso indicarem demanda.

---

### Candidatos da Fase 4

| Feature | Investigar quando |
|---|---|
| Repo map (tree-sitter + PageRank) | Usuários relatam que o agente "se perde" em repos grandes (>50 arquivos) |
| Bedrock provider | Primeiro cliente enterprise com contrato AWS |
| Prompt injection ML detection | Dataset de ataques reais coletado de uso |
| ACP (Agent Communication Protocol) | Quando sub-agentes precisam de comunicação cross-sessão |
| Image input | Quando usuários pedem análise de screenshots |

---

### FASE 4 — PRÉ-AUDITORIA (quando chegar a hora)

```bash
# Repo map: verificar tree-sitter disponível na plataforma alvo
which tree-sitter || cargo install tree-sitter-cli
tree-sitter --version

# Bedrock: verificar AWS SDK compatibility
cargo search aws-sdk-bedrock | head -5
```

---

## PROTOCOLO DE AUDITORIA E TESTES {#auditoria}

> Este protocolo se aplica a TODA fase antes e depois de qualquer mudança.

### Regras Invioláveis

1. **Nunca assumir que funciona** — provar com teste real que retorna output esperado.
2. **Nunca testar só o happy path** — testar: arquivo não existe, API offline, input inválido, processo morto, sessão corrompida.
3. **Cada sub-fase tem seus próprios testes** — não esperar até o final da fase para testar.
4. **Após cada correção de bug, escrever teste que PROVA o bug estava lá E agora está corrigido.**
5. **Manter AUDIT.md atualizado** — adicionar nova entrada para cada fase completada.

### Template de Teste de Bug

```rust
#[test]
fn bug_001_uuid_collision_impossivel() {
    use std::collections::HashSet;
    let ids: HashSet<String> = (0..1000)
        .map(|_| uuid::Uuid::new_v4().to_string())
        .collect();
    assert_eq!(ids.len(), 1000, "UUID collision detectada!");
}

#[test]
fn bug_002_save_history_atomico() {
    // 1. Criar histórico fake
    // 2. Salvar em path temporário
    // 3. Verificar que .tmp não existe após sucesso
    // 4. Simular falha de rename (path read-only) e verificar que .tmp é limpo
    // 5. Verificar que arquivo original fica intacto em caso de falha
}
```

### Smoke Test Global (executar após cada fase)

```bash
#!/bin/bash
# smoke_test.sh — executar na raiz do aion-claw
set -e

echo "=== BUILD ==="
cargo build --bin aion-claw 2>&1 | grep -E "^error" && exit 1
echo "BUILD OK"

echo "=== UNIT TESTS ==="
cargo test --workspace 2>&1 | grep -E "FAILED|panicked" && exit 1
echo "UNIT TESTS OK"

echo "=== BINARY SMOKE ==="
echo '{"type":"ping"}' | timeout 5 ./target/debug/aion-claw --json-stream \
  --provider anthropic --model claude-haiku-4-5 2>/dev/null | \
  grep '"type":"pong"' && echo "PONG OK" || echo "PONG FAILED"

echo "=== ALL OK ==="
```

---

## REGISTRO DE PROGRESSO

| Fase | Sub-fase | Status | Data |
|------|----------|--------|------|
| Pré-análise global | Bug hunt completo | ✅ CONCLUÍDO | 2026-05-07 |
| Fase 1 | Pré-auditoria | ✅ CONCLUÍDO | 2026-05-08 |
| Fase 1A | UUID real | ✅ CONCLUÍDO | 2026-05-08 |
| Fase 1B | Escrita atômica | ✅ CONCLUÍDO | 2026-05-08 |
| Fase 1C | Limiar compactação + brain compress | ✅ CONCLUÍDO | 2026-05-08 |
| Fase 1D | CLAUDE.md / AGENTS.md + GitContext | ✅ CONCLUÍDO | 2026-05-09 |
| Fase 1E | UsageTracker + custo USD (BUG-012) | ✅ CONCLUÍDO | 2026-05-09 |
| Fase 1F | Aviso MCP HTTP (BUG-010) | ✅ CONCLUÍDO | 2026-05-09 |
| Fase 1 | Pós-auditoria | ✅ CONCLUÍDO | 2026-05-09 |
| BUG-005 | shlex parsing em hook commands | ✅ CONCLUÍDO | 2026-05-09 |
| BUG-009 | JSONL version header | ✅ CONCLUÍDO | 2026-05-09 |
| BUG-011 | MCP auto-reconnect (broken pipe) | ✅ CONCLUÍDO | 2026-05-09 |
| A8 Pricing | OpenAI GPT-4o/o1/o3 pricing | ✅ CONCLUÍDO | 2026-05-09 |
| Fase 2 | Pré-auditoria | ✅ CONCLUÍDO | 2026-05-09 |
| Fase 2A | MCP HTTP/SSE (Streamable HTTP) | ✅ CONCLUÍDO | 2026-05-09 |
| BUG-HTTP-001 | Mcp-Session-Id header capture + re-send | ✅ CONCLUÍDO | 2026-05-09 |
| BUG-HTTP-002 | tools/list pagination (nextCursor) | ✅ CONCLUÍDO | 2026-05-09 |
| BUG-HTTP-003 | Accept header text/event-stream | ✅ CONCLUÍDO | 2026-05-09 |
| BUG-HTTP-004 | 5xx retry com 2s backoff | ✅ CONCLUÍDO | 2026-05-09 |
| EDGE-HTTP-001 | Remover #[allow(dead_code)] de McpServerSpec | ✅ CONCLUÍDO | 2026-05-09 |
| EDGE-HTTP-002 | Testes reais FASE 2A (12 testes novos) | ✅ CONCLUÍDO | 2026-05-09 |
| Fase 2B | LSP como tool (cargo+tsc) | ✅ CONCLUÍDO | 2026-05-09 |
| Fase 2C | PermissionEnforcer + .claw.json rules | ✅ CONCLUÍDO | 2026-05-09 |
| Fase 2D | OAuth MCP PKCE S256 | ✅ CONCLUÍDO | 2026-05-09 |
| Fase 2 | Pós-auditoria | ✅ CONCLUÍDO | 2026-05-09 |
| Fase 3 | Pré-auditoria | ✅ CONCLUÍDO | 2026-05-09 |
| Fase 3A | Plan mode | ✅ CONCLUÍDO | 2026-05-09 |
| Fase 3B | Parallel tools | ✅ CONCLUÍDO | 2026-05-09 |
| Fase 3C | Sub-agentes reais | ✅ CONCLUÍDO | 2026-05-09 |
| Fase 3 | Pós-auditoria | ✅ CONCLUÍDO | 2026-05-09 |
| Fase 4 | Analytics + investigação | ✅ CONCLUÍDO | 2026-05-09 |
| AionUI B1 | cost_usd/cumulative_cost_usd em AionrsManager | ✅ CONCLUÍDO | 2026-05-09 |
| AionUI B2 | plan_ready handler + approvePlan/rejectPlan | ✅ CONCLUÍDO | 2026-05-09 |
| AionUI B3 | analytics_event handler | ✅ CONCLUÍDO | 2026-05-09 |
| AionUI B4 | worker_done handler | ✅ CONCLUÍDO | 2026-05-09 |
| AionUI B5 | oauth_required modal handler | ✅ CONCLUÍDO | 2026-05-09 |

---

## NOTAS DE ARQUITETURA

### Sobre o bin vs brain
O bin (`aion-claw-bin`) usa `reqwest::blocking` — sem tokio. O brain usa código async em alguns crates. Qualquer integração que puxe código async do brain precisa de:
```rust
let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
rt.block_on(async { /* código async do brain */ })
```
Verificar em cada Fase 2 qual crate do brain é async antes de integrar.

### Sobre o protocolo AionUI
O protocolo entre bin e AionUI é síncrono (uma command, um ou mais events). Qualquer mudança em `protocol.rs` **deve** ser espelhada em `motor2/fala/aionui/src/process/agent/aionrs/protocol.ts`. Verificar o TypeScript sempre.

### Sobre o binary bundled
O `dist-server/server.mjs` procura o motor em `resources/bundled-aionrs/linux-x64/aionrs` (nome histórico).
O aion-claw compilado precisa ser copiado com esse nome e caminho:
```bash
cargo build --release
cp target/release/aion-claw \
   /home/runner/workspace/motor2/fala/aionui/resources/bundled-aionrs/linux-x64/aionrs
chmod +x /home/runner/workspace/motor2/fala/aionui/resources/bundled-aionrs/linux-x64/aionrs
```
O diretório `resources/bundled-aion-claw/linux-x64/aion-claw` existe mas NÃO é lido pelo servidor.

---

## SESSÃO 2026-05-09 (DEPLOY REPLIT) — Deploy 100% Operacional

### Status
**AionUI deployed and running on Replit. Motor aion-claw (release, 4 fases) ativo.**

### O que foi feito nesta sessão

| Ação | Resultado | Prova |
|------|-----------|-------|
| Clonar `fala` (AionUI original) via ZIP | ✅ | `/home/runner/workspace/fala/aionui/` — 550MB |
| Clonar `motor7` (motor2) via ZIP | ✅ | `/home/runner/workspace/motor2/fala/aionui/` — 574MB |
| Instalar Python 3.11, Bun 1.3, Rust stable | ✅ | `cargo 1.88.0`, `bun 1.3.6` |
| `bun install` em motor2/fala/aionui | ✅ | 1120+ pacotes, `better-sqlite3.node` compilado |
| Copiar configs faltantes (fala → motor2): `vite.renderer.config.ts`, etc. | ✅ | 7 arquivos copiados |
| Sincronizar src/ faltante (fala → motor2, sem sobrescrever) | ✅ | 68 arquivos copiados |
| `cargo build --release` em motor2/aion-claw | ✅ | `aion-claw` 8.5MB, "Finished release profile [optimized]" |
| Substituir binário Phase-1 (12MB) pelo aion-claw release (8.5MB) | ✅ | SHA256 idêntico nos dois caminhos |
| Configurar 4 AI integrations via `setupReplitAIIntegrations` | ✅ | 8 env vars: `AI_INTEGRATIONS_*_BASE_URL` + `_API_KEY` |
| Criar `start-dev.sh` em motor2/fala/aionui | ✅ | Executa `bun dist-server/server.mjs` |
| Atualizar `artifact.toml` para apontar para motor2 | ✅ | `run = "bash .../motor2/fala/aionui/start-dev.sh"` |
| Iniciar workflow `fala/artifacts/aionui-app: web` | ✅ | RUNNING |
| out/renderer/ com 534 arquivos (22MB) | ✅ | `index.html` válido, build parcial completa |

### Provas reais dos logs do workflow

```
[start-dev] Starting AionUI (motor: aion-claw)...
[Replit AI] Providers ready: Replit AI · OpenAI, Replit AI · Anthropic, Replit AI · Gemini, Replit AI · OpenRouter
[Replit MCP] Servers ready: executor-mcp, workflow-mcp, multiagent-mcp, registry-mcp
[AgentRegistry] Completed in 32ms, found 2 agents: Aion CLI, Gemini CLI
[WebUI] Serving renderer from: /home/runner/workspace/motor2/fala/aionui/out/renderer
[server] WebUI running on http://0.0.0.0:3000
HTTP 200: curl http://localhost:3000/ → 200 OK
```

### Hashes de verificação (aion-claw release)
```
SHA256: 0be63d8bc36a61f81e6911e6efe4d2e0aa4801d9c282e8a776695e1c99cd2ab6
Arquivo src: motor2/aion-claw/target/release/aion-claw (8.5MB)
Arquivo dst: motor2/fala/aionui/resources/bundled-aionrs/linux-x64/aionrs (8.5MB)
```

### Problema descoberto: caminho do binário

O `dist-server/server.mjs` procura em `bundled-aionrs/` (não `bundled-aion-claw/`).
O arquivo `motor2/fala/SETUP/DEPLOY_GUIDE.md` foi atualizado com este bug documentado (BUG 5).

### Para reiniciar em sessão futura

```bash
# Verificar estado (deve retornar OK em tudo):
ls -lh /home/runner/workspace/motor2/fala/aionui/resources/bundled-aionrs/linux-x64/aionrs
# Deve ser ~8.5MB (não 12MB = Phase 1 debug)

# Reiniciar workflow:
# restart_workflow("fala/artifacts/aionui-app: web")
```
