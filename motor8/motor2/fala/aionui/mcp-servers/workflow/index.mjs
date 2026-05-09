import { readFileSync, writeFileSync, readdirSync, unlinkSync, mkdirSync, existsSync } from 'fs';
import { spawnSync } from 'child_process';
import { homedir } from 'os';
import { join } from 'path';
import { createMcpServer } from '../shared/mcpBase.mjs';
import { log } from '../shared/logger.mjs';

const WORKFLOWS_DIR = join(homedir(), '.aionui-server', 'mcp-workflows');

function ensureDir() {
  if (!existsSync(WORKFLOWS_DIR)) mkdirSync(WORKFLOWS_DIR, { recursive: true });
}

const TOOLS = [
  {
    name: 'create_workflow',
    description: 'Create and save a named workflow with sequential steps.',
    inputSchema: {
      type: 'object',
      properties: {
        name: { type: 'string', description: 'Workflow name (used as filename)' },
        description: { type: 'string', description: 'What the workflow does' },
        steps: {
          type: 'array',
          description: 'Ordered list of steps',
          items: {
            type: 'object',
            properties: {
              id: { type: 'string' },
              command: { type: 'string' },
              continue_on_error: { type: 'boolean' }
            },
            required: ['id', 'command']
          }
        }
      },
      required: ['name', 'steps']
    }
  },
  {
    name: 'list_workflows',
    description: 'List all saved workflows.',
    inputSchema: { type: 'object', properties: {} }
  },
  {
    name: 'run_workflow',
    description: 'Run a saved workflow by name.',
    inputSchema: {
      type: 'object',
      properties: { name: { type: 'string', description: 'Workflow name to run' } },
      required: ['name']
    }
  },
  {
    name: 'delete_workflow',
    description: 'Delete a saved workflow by name.',
    inputSchema: {
      type: 'object',
      properties: { name: { type: 'string', description: 'Workflow name to delete' } },
      required: ['name']
    }
  }
];

function safeName(n) { return n.replace(/[^a-z0-9_-]/gi, '_'); }

async function handleTool(name, args) {
  ensureDir();
  if (name === 'create_workflow') {
    const ids = args.steps.map(s => s.id);
    const dupes = ids.filter((id, i) => ids.indexOf(id) !== i);
    if (dupes.length) throw new Error(`Duplicate step IDs: ${dupes.join(', ')}`);
    for (const step of args.steps) {
      if (!step.command) throw new Error(`Step '${step.id}' has no command`);
    }
    const wf = { name: args.name, description: args.description || '', steps: args.steps, createdAt: Date.now() };
    const file = join(WORKFLOWS_DIR, safeName(args.name) + '.json');
    writeFileSync(file, JSON.stringify(wf, null, 2), 'utf8');
    return `Workflow '${args.name}' saved with ${args.steps.length} step(s) at ${file}`;
  }
  if (name === 'list_workflows') {
    const files = readdirSync(WORKFLOWS_DIR).filter(f => f.endsWith('.json'));
    if (!files.length) return 'No workflows saved yet.';
    return files.map(f => {
      try {
        const wf = JSON.parse(readFileSync(join(WORKFLOWS_DIR, f), 'utf8'));
        return `• ${wf.name} (${wf.steps.length} steps) — ${wf.description || 'no description'}`;
      } catch { return `• ${f} (unreadable)`; }
    }).join('\n');
  }
  if (name === 'run_workflow') {
    const file = join(WORKFLOWS_DIR, safeName(args.name) + '.json');
    if (!existsSync(file)) throw new Error(`Workflow '${args.name}' not found`);
    const wf = JSON.parse(readFileSync(file, 'utf8'));
    const results = [];
    for (const step of wf.steps) {
      const r = spawnSync('bash', ['-c', step.command], { encoding: 'utf8', timeout: 30000, maxBuffer: 512 * 1024 });
      const ok = r.status === 0;
      results.push(`[${step.id}] exit=${r.status}\n${(r.stdout || '').trim()}${r.stderr ? '\nstderr: ' + r.stderr.trim() : ''}`);
      if (!ok && !step.continue_on_error) { results.push(`Stopped at step '${step.id}'`); break; }
    }
    return results.join('\n---\n');
  }
  if (name === 'delete_workflow') {
    const file = join(WORKFLOWS_DIR, safeName(args.name) + '.json');
    if (!existsSync(file)) throw new Error(`Workflow '${args.name}' not found`);
    unlinkSync(file);
    return `Workflow '${args.name}' deleted.`;
  }
  throw new Error(`Unknown tool: ${name}`);
}

createMcpServer({ name: 'workflow-mcp', version: '1.0.0', tools: TOOLS, handleTool });
log('workflow-mcp started');
