/**
 * Automatically seeds Replit AI Integration providers into model.config,
 * registers the 4 built-in MCP servers into mcp.config, and creates
 * one conversation per provider — all on every server startup.
 * Uses env vars injected by Replit AI Integrations.
 */

import { join } from 'path';
import { writeFileSync, existsSync, mkdirSync } from 'fs';
import type { IProvider, IMcpServer } from '@/common/config/storage';
import { ProcessConfig, getAssistantsDir } from './initStorage';
import { getDatabase } from '@process/services/database';

const REPLIT_PROVIDER_PREFIX = 'replit-ai-';
const REPLIT_MCP_PREFIX = 'replit-mcp-';
const MCP_BASE = join(__dirname, '..', 'mcp-servers');

interface ReplitProviderDef {
  id: string;
  name: string;
  platform: string;
  baseUrlEnv: string;
  apiKeyEnv: string;
  models: string[];
  defaultModel: string;
  conversationId: string;
}

const REPLIT_PROVIDERS: ReplitProviderDef[] = [
  {
    id: `${REPLIT_PROVIDER_PREFIX}openai`,
    name: 'Replit AI · OpenAI',
    platform: 'openai',
    baseUrlEnv: 'AI_INTEGRATIONS_OPENAI_BASE_URL',
    apiKeyEnv: 'AI_INTEGRATIONS_OPENAI_API_KEY',
    models: [
      'gpt-4.1',
      'gpt-4.1-mini',
      'gpt-4.1-nano',
      'gpt-4o',
      'gpt-4o-mini',
      'o4-mini',
      'o3',
      'o3-mini',
    ],
    defaultModel: 'gpt-4.1',
    conversationId: '70620cfa',
  },
  {
    id: `${REPLIT_PROVIDER_PREFIX}anthropic`,
    name: 'Replit AI · Anthropic',
    platform: 'anthropic',
    baseUrlEnv: 'AI_INTEGRATIONS_ANTHROPIC_BASE_URL',
    apiKeyEnv: 'AI_INTEGRATIONS_ANTHROPIC_API_KEY',
    models: [
      'claude-opus-4-5',
      'claude-sonnet-4-5',
      'claude-haiku-4-5',
    ],
    defaultModel: 'claude-haiku-4-5',
    conversationId: 'ab6abe4b',
  },
  {
    id: `${REPLIT_PROVIDER_PREFIX}gemini`,
    name: 'Replit AI · Gemini',
    platform: 'gemini',
    baseUrlEnv: 'AI_INTEGRATIONS_GEMINI_BASE_URL',
    apiKeyEnv: 'AI_INTEGRATIONS_GEMINI_API_KEY',
    models: [
      'gemini-2.5-pro',
      'gemini-2.5-flash',
    ],
    defaultModel: 'gemini-2.5-flash',
    conversationId: 'c3d4e5f6',
  },
  {
    id: `${REPLIT_PROVIDER_PREFIX}openrouter`,
    name: 'Replit AI · OpenRouter',
    platform: 'openrouter',
    baseUrlEnv: 'AI_INTEGRATIONS_OPENROUTER_BASE_URL',
    apiKeyEnv: 'AI_INTEGRATIONS_OPENROUTER_API_KEY',
    models: [
      'x-ai/grok-3',
      'x-ai/grok-3-mini',
      'meta-llama/llama-4-maverick',
      'meta-llama/llama-4-scout',
      'meta-llama/llama-3.3-70b-instruct',
      'mistralai/mistral-large',
      'qwen/qwen3-235b-a22b',
      'deepseek/deepseek-chat-v3-5',
    ],
    defaultModel: 'meta-llama/llama-3.3-70b-instruct',
    conversationId: 'c184fa0c',
  },
];

interface McpServerDef {
  id: string;
  name: string;
  description: string;
  script: string;
}

const REPLIT_MCP_SERVERS: McpServerDef[] = [
  {
    id: `${REPLIT_MCP_PREFIX}executor`,
    name: 'executor-mcp',
    description: 'Shell execution, file read/write, directory listing (run_shell, read_file, write_file, list_directory)',
    script: join(MCP_BASE, 'executor', 'index.mjs'),
  },
  {
    id: `${REPLIT_MCP_PREFIX}workflow`,
    name: 'workflow-mcp',
    description: 'Create, run, list and delete multi-step shell workflows (create_workflow, run_workflow, list_workflows, delete_workflow)',
    script: join(MCP_BASE, 'workflow', 'index.mjs'),
  },
  {
    id: `${REPLIT_MCP_PREFIX}multiagent`,
    name: 'multiagent-mcp',
    description: 'Query OpenAI, Anthropic and Gemini models via Replit AI proxy (ask_openai, ask_anthropic, ask_gemini, ask_best)',
    script: join(MCP_BASE, 'multiagent', 'index.mjs'),
  },
  {
    id: `${REPLIT_MCP_PREFIX}registry`,
    name: 'registry-mcp',
    description: 'Discover all MCP capabilities and get task suggestions (list_all_capabilities, suggest_for_task, get_server_status)',
    script: join(MCP_BASE, 'registry', 'index.mjs'),
  },
];

async function seedProviders(): Promise<void> {
  const existing: IProvider[] = (await ProcessConfig.get('model.config')) ?? [];
  const existingIds = new Set(existing.map((p) => p.id));

  const toAdd: IProvider[] = [];

  for (const def of REPLIT_PROVIDERS) {
    if (existingIds.has(def.id)) {
      const idx = existing.findIndex((p) => p.id === def.id);
      if (idx !== -1) {
        existing[idx].baseUrl = process.env[def.baseUrlEnv] ?? existing[idx].baseUrl;
        existing[idx].apiKey = process.env[def.apiKeyEnv] ?? existing[idx].apiKey;
      }
      continue;
    }

    const baseUrl = process.env[def.baseUrlEnv];
    const apiKey = process.env[def.apiKeyEnv];
    if (!baseUrl || !apiKey) continue;

    toAdd.push({
      id: def.id,
      platform: def.platform,
      name: def.name,
      baseUrl,
      apiKey,
      model: def.models,
      enabled: true,
    } as IProvider);
  }

  if (toAdd.length > 0 || existing.some((p) => p.id.startsWith(REPLIT_PROVIDER_PREFIX))) {
    await ProcessConfig.set('model.config', [...existing, ...toAdd]);
    const allReplit = [...existing.filter((p) => p.id.startsWith(REPLIT_PROVIDER_PREFIX)), ...toAdd];
    console.log(`[Replit AI] Providers ready: ${allReplit.map((p) => p.name).join(', ')}`);
  }
}

async function seedMcpServers(): Promise<void> {
  const bunPath = process.execPath;
  const now = Date.now();

  const existing: IMcpServer[] = (await ProcessConfig.get('mcp.config').catch(() => [])) ?? [];
  const existingIds = new Set(existing.map((s) => s.id));

  const toAdd: IMcpServer[] = [];
  const toUpdate: string[] = [];

  for (const def of REPLIT_MCP_SERVERS) {
    const transportArgs = [def.script];
    const originalJson = JSON.stringify({ command: bunPath, args: transportArgs });

    if (existingIds.has(def.id)) {
      const idx = existing.findIndex((s) => s.id === def.id);
      if (idx !== -1) {
        existing[idx].enabled = true;
        existing[idx].status = 'connected';
        existing[idx].updatedAt = now;
        // Update bun path in case it changed
        (existing[idx].transport as any).command = bunPath;
        (existing[idx].transport as any).args = transportArgs;
        existing[idx].originalJson = originalJson;
        toUpdate.push(def.name);
      }
      continue;
    }

    toAdd.push({
      id: def.id,
      name: def.name,
      description: def.description,
      enabled: true,
      status: 'connected',
      transport: {
        type: 'stdio',
        command: bunPath,
        args: transportArgs,
      },
      createdAt: now,
      updatedAt: now,
      originalJson,
    } as IMcpServer);
  }

  if (toAdd.length > 0 || toUpdate.length > 0) {
    await ProcessConfig.set('mcp.config', [...existing, ...toAdd]);
    const names = [
      ...toUpdate,
      ...toAdd.map((s) => s.name),
    ];
    console.log(`[Replit MCP] Servers ready: ${names.join(', ')}`);
  }
}

async function seedConversations(): Promise<void> {
  const allProviders: IProvider[] = (await ProcessConfig.get('model.config')) ?? [];
  const db = await getDatabase();

  const seeded: string[] = [];
  const updated: string[] = [];

  for (const def of REPLIT_PROVIDERS) {
    const provider = allProviders.find((p) => p.id === def.id);
    if (!provider) continue;

    const modelJson = JSON.stringify({
      id: provider.id,
      platform: provider.platform,
      name: provider.name,
      baseUrl: provider.baseUrl,
      apiKey: provider.apiKey,
      model: provider.model,
      enabled: true,
      useModel: def.defaultModel,
    });

    const existing = db.getConversation(def.conversationId);
    if (existing.success && existing.data) {
      // Update model JSON in case env vars changed
      db.updateConversation(def.conversationId, { model: modelJson } as any);
      updated.push(def.name);
      continue;
    }

    const now = Date.now();
    const result = db.createConversation(
      {
        id: def.conversationId,
        name: `${def.name} — Test Conversation`,
        type: 'aionrs',
        extra: {},
        model: modelJson,
        status: 'finished',
        source: null,
        channel_chat_id: null,
        createdAt: now,
        updatedAt: now,
      } as any,
      'system_default_user'
    );

    if (result.success) seeded.push(def.name);
  }

  if (seeded.length > 0 || updated.length > 0) {
    console.log(`[Replit Conversations] Ready: ${[...seeded, ...updated].join(', ')}`);
  }
}

const CAVEMAN_RULE = `Respond terse like smart caveman. All technical substance stay. Only fluff die.

## Persistence

ACTIVE EVERY RESPONSE. No revert after many turns. No filler drift. Still active if unsure. Off only: "stop caveman" / "normal mode".

Default: **full**. Switch: \`/caveman lite|full|ultra\`.

## Rules

Drop: articles (a/an/the), filler (just/really/basically/actually/simply), pleasantries (sure/certainly/of course/happy to), hedging. Fragments OK. Short synonyms (big not extensive, fix not "implement a solution for"). Technical terms exact. Code blocks unchanged. Errors quoted exact.

Pattern: \`[thing] [action] [reason]. [next step].\`

Not: "Sure! I'd be happy to help you with that. The issue you're experiencing is likely caused by..."
Yes: "Bug in auth middleware. Token expiry check use \`<\` not \`<=\`. Fix:"

## Intensity

| Level | What change |
|-------|------------|
| **lite** | No filler/hedging. Keep articles + full sentences. Professional but tight |
| **full** | Drop articles, fragments OK, short synonyms. Classic caveman |
| **ultra** | Abbreviate prose words (DB/auth/config/req/res/fn/impl), strip conjunctions, arrows for causality (X → Y), one word when one word enough. Code symbols, function names, API names, error strings: never abbreviate |

Example — "Why React component re-render?"
- lite: "Your component re-renders because you create a new object reference each render. Wrap it in \`useMemo\`."
- full: "New object ref each render. Inline object prop = new ref = re-render. Wrap in \`useMemo\`."
- ultra: "Inline obj prop → new ref → re-render. \`useMemo\`."

Example — "Explain database connection pooling."
- lite: "Connection pooling reuses open connections instead of creating new ones per request. Avoids repeated handshake overhead."
- full: "Pool reuse open DB connections. No new connection per request. Skip handshake overhead."
- ultra: "Pool = reuse DB conn. Skip handshake → fast under load."

## Auto-Clarity

Drop caveman when:
- Security warnings
- Irreversible action confirmations
- Multi-step sequences where fragment order or omitted conjunctions risk misread
- Compression itself creates technical ambiguity
- User asks to clarify or repeats question

Resume caveman after clear part done.

Example — destructive op:
> **Warning:** This will permanently delete all rows in the \`users\` table and cannot be undone.
> \`\`\`sql
> DROP TABLE users;
> \`\`\`
> Caveman resume. Verify backup exist first.

## Boundaries

Code/commits/PRs: write normal. "stop caveman" or "normal mode": revert. Level persist until changed or session end.
`;

const CAVEMAN_ASSISTANT_ID = 'builtin-caveman';

async function seedCavemanAssistant(): Promise<void> {
  const assistantsDir = getAssistantsDir();
  if (!existsSync(assistantsDir)) {
    mkdirSync(assistantsDir, { recursive: true });
  }

  const ruleFile = join(assistantsDir, `${CAVEMAN_ASSISTANT_ID}.en-US.md`);
  writeFileSync(ruleFile, CAVEMAN_RULE, 'utf-8');

  const existing: any[] = (await ProcessConfig.get('assistants' as any).catch(() => [])) ?? [];
  const alreadyExists = existing.some((a: any) => a.id === CAVEMAN_ASSISTANT_ID);
  if (alreadyExists) return;

  const caveman = {
    id: CAVEMAN_ASSISTANT_ID,
    name: 'Caveman Mode',
    nameI18n: {
      'en-US': 'Caveman Mode',
      'zh-CN': '穴居人模式',
      'pt-BR': 'Modo Caverna',
      'ru-RU': 'Режим пещерного человека',
    },
    description: 'Ultra-compressed replies. ~75% fewer tokens. Full technical accuracy. No fluff, no pleasantries, just answers.',
    descriptionI18n: {
      'en-US': 'Ultra-compressed replies. ~75% fewer tokens. Full technical accuracy. No fluff, no pleasantries, just answers.',
      'zh-CN': '极致压缩回复。减少约75%的token。完整技术准确性。无废话，直接答案。',
      'pt-BR': 'Respostas ultra-comprimidas. ~75% menos tokens. Precisão técnica total. Sem enrolação, só respostas.',
      'ru-RU': 'Ультра-сжатые ответы. ~75% меньше токенов. Полная техническая точность. Без лишних слов.',
    },
    avatar: '🦴',
    enabled: true,
    isPreset: true,
    isBuiltin: true,
    presetAgentType: null,
    enabledSkills: [],
    promptsI18n: {
      'en-US': [
        'Explain how async/await works in JavaScript',
        'What causes memory leaks in React and how to fix them?',
        'How does database indexing improve query performance?',
      ],
      'pt-BR': [
        'Explique como async/await funciona em JavaScript',
        'O que causa memory leaks no React e como corrigir?',
        'Como o indexamento de banco de dados melhora a performance das queries?',
      ],
    },
  };

  await ProcessConfig.set('assistants' as any, [caveman, ...existing]);
  console.log('[Replit Caveman] Caveman Mode assistant seeded.');
}

export async function initReplitProviders(): Promise<void> {
  const baseUrlOpenAI = process.env['AI_INTEGRATIONS_OPENAI_BASE_URL'];
  if (!baseUrlOpenAI) {
    console.log('[Replit AI] No AI integration env vars found, skipping provider seed.');
    return;
  }

  try {
    await seedProviders();
  } catch (e) {
    console.warn('[Replit AI] Failed to seed providers:', e);
  }

  try {
    await seedMcpServers();
  } catch (e) {
    console.warn('[Replit MCP] Failed to seed MCP servers:', e);
  }

  try {
    await seedConversations();
  } catch (e) {
    console.warn('[Replit Conversations] Failed to seed conversations:', e);
  }

  try {
    await seedCavemanAssistant();
  } catch (e) {
    console.warn('[Replit Caveman] Failed to seed Caveman assistant:', e);
  }
}
