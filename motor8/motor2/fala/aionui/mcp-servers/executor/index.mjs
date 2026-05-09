import { spawnSync } from 'child_process';
import { readFileSync, writeFileSync, readdirSync, statSync, mkdirSync } from 'fs';
import { dirname } from 'path';
import { createMcpServer } from '../shared/mcpBase.mjs';
import { log } from '../shared/logger.mjs';

const TOOLS = [
  {
    name: 'run_shell',
    description: 'Run a shell command and return stdout + stderr. timeout_ms defaults to 10000.',
    inputSchema: {
      type: 'object',
      properties: {
        command: { type: 'string', description: 'Shell command to execute' },
        timeout_ms: { type: 'number', description: 'Timeout in milliseconds (default 10000)' }
      },
      required: ['command']
    }
  },
  {
    name: 'read_file',
    description: 'Read a file from disk and return its content as text.',
    inputSchema: {
      type: 'object',
      properties: { path: { type: 'string', description: 'Absolute or relative file path' } },
      required: ['path']
    }
  },
  {
    name: 'write_file',
    description: 'Write text content to a file on disk (creates parent dirs if needed).',
    inputSchema: {
      type: 'object',
      properties: {
        path: { type: 'string', description: 'Absolute or relative file path' },
        content: { type: 'string', description: 'Text content to write' }
      },
      required: ['path', 'content']
    }
  },
  {
    name: 'list_directory',
    description: 'List files and directories at a given path.',
    inputSchema: {
      type: 'object',
      properties: { path: { type: 'string', description: 'Directory path to list' } },
      required: ['path']
    }
  }
];

async function handleTool(name, args) {
  if (name === 'run_shell') {
    const timeout = args.timeout_ms || 10000;
    const result = spawnSync('bash', ['-c', args.command], {
      encoding: 'utf8',
      timeout,
      maxBuffer: 1024 * 1024
    });
    const out = (result.stdout || '').trim();
    const errOut = (result.stderr || '').trim();
    const code = result.status ?? -1;
    return `exit_code: ${code}\nstdout:\n${out}${errOut ? '\nstderr:\n' + errOut : ''}`;
  }
  if (name === 'read_file') {
    return readFileSync(args.path, 'utf8');
  }
  if (name === 'write_file') {
    mkdirSync(dirname(args.path), { recursive: true });
    writeFileSync(args.path, args.content, 'utf8');
    return `Written ${args.content.length} bytes to ${args.path}`;
  }
  if (name === 'list_directory') {
    const entries = readdirSync(args.path);
    const lines = entries.map(e => {
      try {
        const s = statSync(args.path + '/' + e);
        return (s.isDirectory() ? 'd ' : 'f ') + e;
      } catch { return '? ' + e; }
    });
    return lines.join('\n') || '(empty)';
  }
  throw new Error(`Unknown tool: ${name}`);
}

createMcpServer({ name: 'executor-mcp', version: '1.0.0', tools: TOOLS, handleTool });
log('executor-mcp started');
