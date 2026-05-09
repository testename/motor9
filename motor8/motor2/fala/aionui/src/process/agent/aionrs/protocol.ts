/**
 * @license
 * Copyright 2025 AionUi (aionui.com)
 * SPDX-License-Identifier: Apache-2.0
 */

// aionrs JSON Stream Protocol types
// Reference: aionrs/docs/json-stream-protocol.md

// ============================================
// Agent -> Client Events (stdout)
// ============================================

export type ToolCategory = 'info' | 'edit' | 'exec' | 'mcp';

export type ToolInfo = {
  name: string;
  category: ToolCategory;
  args: Record<string, unknown>;
  description: string;
};

export type TokenUsage = {
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens?: number;
  cache_write_tokens?: number;
  /** Estimated USD cost for this turn, computed from model-specific pricing. */
  estimated_cost_usd?: number;
};

export type AionrsCapabilities = {
  tool_approval: boolean;
  thinking: boolean;
  effort: boolean;
  effort_levels: string[];
  modes: string[];
  mcp: boolean;
};

/** FASE 2D: OAuth PKCE config attached to an add_mcp_server command. */
export type McpOAuthConfig = {
  authorize_url: string;
  token_url: string;
  client_id: string;
  scopes: string[];
};

/** FASE 4: single tool usage entry in an analytics snapshot. */
export type ToolUsageStat = {
  name: string;
  count: number;
};

export type AionrsEvent =
  | {
      type: 'ready';
      version: string;
      session_id?: string;
      capabilities: AionrsCapabilities;
    }
  | { type: 'stream_start'; msg_id: string }
  | { type: 'text_delta'; text: string; msg_id: string }
  | { type: 'thinking'; text: string; msg_id: string }
  | {
      type: 'tool_request';
      msg_id: string;
      call_id: string;
      tool: ToolInfo;
    }
  | {
      type: 'tool_running';
      msg_id: string;
      call_id: string;
      tool_name: string;
    }
  | {
      type: 'tool_result';
      msg_id: string;
      call_id: string;
      tool_name: string;
      status: 'success' | 'error';
      output: string;
      output_type: 'text' | 'diff' | 'image';
      metadata?: Record<string, unknown>;
    }
  | { type: 'tool_cancelled'; msg_id: string; call_id: string; reason: string }
  | {
      /**
       * BUG-012 fix: stream_end now carries per-turn and cumulative session cost.
       */
      type: 'stream_end';
      msg_id: string;
      usage?: TokenUsage;
      /** USD cost for this turn only. Absent when the model is unknown. */
      cost_usd?: number;
      /** Cumulative USD cost for the entire session so far. */
      cumulative_cost_usd?: number;
    }
  | {
      type: 'error';
      msg_id: string | null;
      error: { code: string; message: string; retryable: boolean };
    }
  | { type: 'info'; msg_id: string; message: string }
  | { type: 'config_changed'; capabilities: AionrsCapabilities }
  | { type: 'mcp_ready'; name: string; tools: string[] }
  | {
      /** Phase 3A: Plan mode — agent produced a plan awaiting user approval. */
      type: 'plan_ready';
      msg_id: string;
      /** Numbered steps extracted from the LLM plan. */
      steps: string[];
      /** Full raw plan text for display. */
      raw: string;
    }
  | {
      /** Phase 3C: sub-agent worker completed. */
      type: 'worker_done';
      task_id: string;
      result: string;
    }
  | {
      /**
       * FASE 2D: emitted when an MCP HTTP server requires OAuth.
       * The UI must open `auth_url` in the browser, then send `mcp_oauth_callback`
       * with the resulting access token and the echoed `state` nonce.
       */
      type: 'oauth_required';
      server_name: string;
      auth_url: string;
      state: string;
    }
  | {
      /**
       * FASE 4: session analytics snapshot emitted after every turn.
       * Enables real-time cost/usage display in the UI.
       */
      type: 'analytics_event';
      session_id: string;
      turns_completed: number;
      total_input_tokens: number;
      total_output_tokens: number;
      total_cost_usd?: number;
      top_tools: ToolUsageStat[];
      model: string;
    }
  | { type: 'pong' };

// ============================================
// Client -> Agent Commands (stdin)
// ============================================

export type AionrsCommand =
  | { type: 'message'; msg_id: string; content: string; files?: string[] }
  | { type: 'stop' }
  | { type: 'tool_approve'; call_id: string; scope: 'once' | 'always' }
  | { type: 'tool_deny'; call_id: string; reason?: string }
  | { type: 'init_history'; text: string }
  | { type: 'set_mode'; mode: 'default' | 'auto_edit' | 'yolo' | 'plan' }
  | {
      type: 'set_config';
      model?: string;
      thinking?: string;
      thinking_budget?: number;
      effort?: string;
    }
  | {
      type: 'add_mcp_server';
      name: string;
      transport: string;
      command?: string;
      args?: string[];
      env?: Record<string, string>;
      url?: string;
      headers?: Record<string, string>;
      /** FASE 2D: when provided and server returns 401, triggers OAuth PKCE flow. */
      oauth_config?: McpOAuthConfig;
    }
  | {
      /**
       * FASE 2D: sent after the user completes the OAuth browser flow.
       * `state` must echo the nonce from the `oauth_required` event (CSRF check).
       */
      type: 'mcp_oauth_callback';
      server_name: string;
      access_token: string;
      refresh_token?: string;
      /** Unix timestamp (seconds) when the token expires. */
      expires_at?: number;
      state: string;
    }
  | { type: 'ping' }
  /** Phase 3A: user approves the plan; execution begins. */
  | { type: 'approve_plan'; msg_id: string }
  /** Phase 3A: user rejects the plan; agent replans with optional feedback. */
  | { type: 'reject_plan'; msg_id: string; feedback?: string };
