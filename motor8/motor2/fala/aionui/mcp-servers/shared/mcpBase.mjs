/**
 * Base MCP stdio transport handler.
 * Ensures async tool calls complete before the process exits.
 */
import { createInterface } from 'readline';

export function createMcpServer({ name, version = '1.0.0', tools, handleTool }) {
  let pendingCount = 0;
  let stdinClosed = false;

  function send(obj) {
    process.stdout.write(JSON.stringify(obj) + '\n');
  }

  function maybeExit() {
    if (stdinClosed && pendingCount === 0) process.exit(0);
  }

  const rl = createInterface({ input: process.stdin, terminal: false });

  rl.on('line', async (line) => {
    if (!line.trim()) return;
    let req;
    try { req = JSON.parse(line); } catch {
      send({ jsonrpc: '2.0', id: null, error: { code: -32700, message: 'Parse error' } });
      return;
    }
    const { id, method, params } = req;

    // Notifications have no `id` — never send a response to them
    const isNotification = id === undefined || id === null;

    if (method === 'initialize') {
      send({ jsonrpc: '2.0', id, result: { protocolVersion: params?.protocolVersion || '2024-11-05', capabilities: { tools: {} }, serverInfo: { name, version } } });
    } else if (method === 'initialized' || method === 'notifications/initialized') {
      // Lifecycle notification — no response allowed
    } else if (method === 'ping') {
      if (!isNotification) send({ jsonrpc: '2.0', id, result: {} });
    } else if (method === 'tools/list') {
      if (!isNotification) send({ jsonrpc: '2.0', id, result: { tools } });
    } else if (method === 'tools/call') {
      if (isNotification) return; // malformed, ignore
      pendingCount++;
      try {
        const text = await handleTool(params.name, params.arguments || {});
        send({ jsonrpc: '2.0', id, result: { content: [{ type: 'text', text: String(text) }] } });
      } catch (e) {
        send({ jsonrpc: '2.0', id, error: { code: -32603, message: e.message } });
      } finally {
        pendingCount--;
        maybeExit();
      }
    } else if (isNotification) {
      // Unknown notification — silently ignore (never respond to notifications)
    } else {
      send({ jsonrpc: '2.0', id, error: { code: -32601, message: `Method not found: ${method}` } });
    }
  });

  rl.on('close', () => {
    stdinClosed = true;
    maybeExit();
  });
}
