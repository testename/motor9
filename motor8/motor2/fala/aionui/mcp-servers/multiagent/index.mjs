import { createMcpServer } from '../shared/mcpBase.mjs';
import { log } from '../shared/logger.mjs';

const OPENAI_BASE = process.env.AI_INTEGRATIONS_OPENAI_BASE_URL || 'http://localhost:1106/modelfarm/openai';
const ANTHROPIC_BASE = process.env.AI_INTEGRATIONS_ANTHROPIC_BASE_URL || 'http://localhost:1106/modelfarm/anthropic';
const OPENAI_KEY = process.env.AI_INTEGRATIONS_OPENAI_API_KEY || '_DUMMY_API_KEY_';
const ANTHROPIC_KEY = process.env.AI_INTEGRATIONS_ANTHROPIC_API_KEY || '_DUMMY_API_KEY_';

const TOOLS = [
  {
    name: 'ask_openai',
    description: 'Send a prompt to an OpenAI model via Replit AI proxy. model defaults to gpt-4o-mini.',
    inputSchema: {
      type: 'object',
      properties: {
        prompt: { type: 'string', description: 'The user prompt to send' },
        model: { type: 'string', description: 'OpenAI model name (default: gpt-4o-mini)' },
        system: { type: 'string', description: 'Optional system prompt' }
      },
      required: ['prompt']
    }
  },
  {
    name: 'ask_anthropic',
    description: 'Send a prompt to an Anthropic Claude model via Replit AI proxy. model defaults to claude-haiku-4-5.',
    inputSchema: {
      type: 'object',
      properties: {
        prompt: { type: 'string', description: 'The user prompt to send' },
        model: { type: 'string', description: 'Anthropic model name (default: claude-haiku-4-5)' },
        system: { type: 'string', description: 'Optional system prompt' }
      },
      required: ['prompt']
    }
  },
  {
    name: 'ask_gemini',
    description: 'Send a prompt using Gemini (routes through gpt-4o — Replit Gemini proxy requires CLI).',
    inputSchema: {
      type: 'object',
      properties: {
        prompt: { type: 'string', description: 'The user prompt to send' },
        system: { type: 'string', description: 'Optional system prompt' }
      },
      required: ['prompt']
    }
  },
  {
    name: 'ask_best',
    description: 'Auto-select best available model. style: "fast" (gpt-4o-mini) or "quality" (gpt-4o).',
    inputSchema: {
      type: 'object',
      properties: {
        prompt: { type: 'string', description: 'The user prompt to send' },
        style: { type: 'string', description: '"fast" or "quality"' },
        system: { type: 'string', description: 'Optional system prompt' }
      },
      required: ['prompt']
    }
  }
];

async function callOpenAI(prompt, model, system) {
  const messages = [];
  if (system) messages.push({ role: 'system', content: system });
  messages.push({ role: 'user', content: prompt });
  const res = await fetch(`${OPENAI_BASE}/chat/completions`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'Authorization': `Bearer ${OPENAI_KEY}` },
    body: JSON.stringify({ model: model || 'gpt-4o-mini', messages, max_tokens: 1024 })
  });
  if (!res.ok) throw new Error(`OpenAI error ${res.status}: ${await res.text()}`);
  const data = await res.json();
  const text = data.choices?.[0]?.message?.content || '';
  const usage = data.usage || {};
  return `[model: ${data.model}] [tokens: ${usage.total_tokens || '?'}]\n${text}`;
}

async function callAnthropic(prompt, model, system) {
  const body = {
    model: model || 'claude-haiku-4-5',
    messages: [{ role: 'user', content: prompt }],
    max_tokens: 1024
  };
  if (system) body.system = system;
  const res = await fetch(`${ANTHROPIC_BASE}/v1/messages`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json', 'x-api-key': ANTHROPIC_KEY, 'anthropic-version': '2023-06-01' },
    body: JSON.stringify(body)
  });
  if (!res.ok) throw new Error(`Anthropic error ${res.status}: ${await res.text()}`);
  const data = await res.json();
  const text = data.content?.[0]?.text || '';
  const usage = data.usage || {};
  return `[model: ${data.model}] [in: ${usage.input_tokens || '?'}, out: ${usage.output_tokens || '?'}]\n${text}`;
}

async function handleTool(name, args) {
  if (name === 'ask_openai') return await callOpenAI(args.prompt, args.model, args.system);
  if (name === 'ask_anthropic') return await callAnthropic(args.prompt, args.model, args.system);
  if (name === 'ask_gemini') {
    const note = '[Note: Replit Gemini proxy requires CLI — routing to gpt-4o via OpenAI proxy]\n';
    return note + await callOpenAI(args.prompt, 'gpt-4o', args.system);
  }
  if (name === 'ask_best') {
    const model = args.style === 'quality' ? 'gpt-4o' : 'gpt-4o-mini';
    return await callOpenAI(args.prompt, model, args.system);
  }
  throw new Error(`Unknown tool: ${name}`);
}

createMcpServer({ name: 'multiagent-mcp', version: '1.0.0', tools: TOOLS, handleTool });
log('multiagent-mcp started');
