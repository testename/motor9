# AionUi on Replit

AionUi is a local AI agent UI cloned from https://github.com/iOfficeAI/AionUi, running on Replit with all 4 Replit AI providers integrated and 4 MCP servers with real tool-calling support.

## Running

```bash
bash start-dev.sh
```

The app runs at **http://localhost:3000** (port 3000).

## Architecture

- **Framework**: Bun + Express WebSocket server
- **Frontend**: Pre-built renderer in `out/renderer/`
- **Backend**: Compiled to `dist-server/server.mjs` via `bun run scripts/build-server.mjs`
- **Database**: SQLite at `/home/runner/.aionui-server/aionui/aionui.db`
- **Auth**: JWT tokens, passed via `Authorization: Bearer <token>` header on WebSocket

## Replit AI Integration

All 4 providers are seeded via `src/process/utils/initReplitProviders.ts` on startup using env vars injected by Replit AI Integrations.

| Provider    | Platform   | Default Model                   |
|-------------|------------|---------------------------------|
| OpenAI      | openai     | gpt-4.1                         |
| Anthropic   | anthropic  | claude-haiku-4-5                |
| Gemini      | gemini     | gemini-2.0-flash                |
| OpenRouter  | openrouter | google/gemini-2.0-flash-001     |

## aionrs Binary (`bin/aionrs`)

A Bun/JavaScript implementation of the `aionrs` binary protocol (replaces original Rust binary unavailable on Replit).

- **Location**: `bin/aionrs` (added to PATH by `start-dev.sh`)
- **Protocol**: JSON-RPC stdin/stdout — receives `add_mcp_server`, `message`, `stop`, `ping`; emits `ready`, `stream_start`, `text_delta`, `stream_end`, `mcp_ready`, `info`
- **Providers**: OpenAI (SSE), Anthropic (native SSE), Gemini (native Google AI REST)
- **Tool calling**: Up to 8 turns per message for all 3 providers

### Key design: MCP timing guard

```
pendingMcpCount++ immediately on add_mcp_server receipt (before async queue)
Serial queue: mcpQueue = mcpQueue.then(() => addMcpServer(cmd))
message case: if (pendingMcpCount > 0) -> wait for all MCPs, then handle
```

## MCP Servers

4 MCP servers in `mcp-servers/` directory, registered via `initReplitProviders.ts`:

| Server         | Tools                                                    |
|----------------|----------------------------------------------------------|
| executor-mcp   | run_shell, read_file, write_file, list_directory         |
| workflow-mcp   | create_workflow, list_workflows, run_workflow, delete_workflow |
| multiagent-mcp | ask_openai, ask_anthropic, ask_gemini, ask_best          |
| registry-mcp   | list_all_capabilities, suggest_for_task, get_server_status |

**Total: 15 MCP tools across 4 servers**

MCPs connect via JSON-RPC 2.0 over stdio subprocess, managed by `McpClient` class in `bin/aionrs`.

## Key Files

- `start-dev.sh` — Sets `PATH=/home/runner/workspace/bin:$PATH`, starts server on port 3000
- `bin/aionrs` — Bun/JavaScript aionrs binary with full MCP client support
- `src/process/utils/initReplitProviders.ts` — Seeds providers + MCP servers on startup; MCP_BASE = `join(__dirname, '..', 'mcp-servers')`
- `src/process/task/AionrsManager.ts` — Injects mcp.config servers as stdioMcpServers into every aionrs task
- `src/process/agent/aionrs/envBuilder.ts` — Maps 'gemini' platform to correct provider flag
- `mcp-servers/shared/mcpBase.mjs` — Shared MCP stdio transport base
- `SOLUTION.txt` — Complete technical documentation of the implementation

## WebSocket Bridge Protocol

- **Auth**: `Authorization: Bearer <JWT>` header (URL query `?token=` is NOT supported)
- **Send**: `{name: 'subscribe-chat.send.message', data: {id: '<uuid>', data: {input, msg_id, conversation_id}}}`
- **Receive**: `chat.response.stream` events with `type: content|info|finish`
