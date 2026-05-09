//! aionrs JSON Stream Protocol types.
//!
//! This module mirrors the TypeScript protocol.ts in AionUI verbatim,
//! so any change in AionUI's protocol.ts must be reflected here.
//!
//! Reference: AionUi/src/process/agent/aionrs/protocol.ts

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

// ─────────────────────────────────────────────────────
// Agent → Client Events (stdout, one JSON per line)
// ─────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolCategory {
    Info,
    Edit,
    Exec,
    Mcp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolInfo {
    pub name: String,
    pub category: ToolCategory,
    pub args: serde_json::Value,
    pub description: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TokenUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_read_tokens: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cache_write_tokens: Option<u64>,
    /// Estimated USD cost for this turn, computed from model-specific pricing.
    /// Absent when the model is unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub estimated_cost_usd: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AionrsCapabilities {
    pub tool_approval: bool,
    pub thinking: bool,
    pub effort: bool,
    pub effort_levels: Vec<String>,
    pub modes: Vec<String>,
    pub mcp: bool,
}

impl Default for AionrsCapabilities {
    fn default() -> Self {
        Self {
            tool_approval: true,
            thinking: true,
            effort: false,
            effort_levels: vec![],
            modes: vec![
                "default".to_string(),
                "auto_edit".to_string(),
                "yolo".to_string(),
                "plan".to_string(),
            ],
            mcp: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorInfo {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}

/// OAuth config attached to an MCP server registration.
/// When present and the MCP server returns 401, the agent emits
/// `OAuthRequired` with the full authorization URL.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McpOAuthConfig {
    /// Authorization endpoint URL (e.g. `https://provider.example/oauth/authorize`)
    pub authorize_url: String,
    /// Token exchange endpoint URL (e.g. `https://provider.example/oauth/token`)
    pub token_url: String,
    /// OAuth 2.0 client_id registered with the provider.
    pub client_id: String,
    /// Space-separated scopes requested (e.g. `"mcp:read mcp:write"`).
    #[serde(default)]
    pub scopes: Vec<String>,
}

/// A single top-tool usage entry in the analytics snapshot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolUsageStat {
    pub name: String,
    pub count: u32,
}

/// Events emitted by aion-claw on stdout (one per line, serialized as JSON).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AionrsEvent {
    Ready {
        version: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
        capabilities: AionrsCapabilities,
    },
    StreamStart {
        msg_id: String,
    },
    TextDelta {
        text: String,
        msg_id: String,
    },
    Thinking {
        text: String,
        msg_id: String,
    },
    ToolRequest {
        msg_id: String,
        call_id: String,
        tool: ToolInfo,
    },
    ToolRunning {
        msg_id: String,
        call_id: String,
        tool_name: String,
    },
    ToolResult {
        msg_id: String,
        call_id: String,
        tool_name: String,
        status: ToolResultStatus,
        output: String,
        output_type: OutputType,
        #[serde(skip_serializing_if = "Option::is_none")]
        metadata: Option<serde_json::Value>,
    },
    ToolCancelled {
        msg_id: String,
        call_id: String,
        reason: String,
    },
    /// BUG-012 fix: StreamEnd now carries both per-turn cost and cumulative session cost.
    StreamEnd {
        msg_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        usage: Option<TokenUsage>,
        /// USD cost for this turn only.  Absent when the model is unknown.
        #[serde(skip_serializing_if = "Option::is_none")]
        cost_usd: Option<f64>,
        /// Cumulative USD cost for the entire session so far.
        #[serde(skip_serializing_if = "Option::is_none")]
        cumulative_cost_usd: Option<f64>,
    },
    Error {
        msg_id: Option<String>,
        error: ErrorInfo,
    },
    Info {
        msg_id: String,
        message: String,
    },
    ConfigChanged {
        capabilities: AionrsCapabilities,
    },
    McpReady {
        name: String,
        tools: Vec<String>,
    },
    /// Phase 3A: emitted in Plan mode after the LLM produces its plan.
    /// The UI should display `steps` and prompt the user to approve or reject.
    PlanReady {
        msg_id: String,
        /// Numbered plan steps extracted from the LLM response.
        steps: Vec<String>,
        /// Full plan text as produced by the LLM (for rich display).
        raw: String,
    },
    /// Phase 3C: emitted when a sub-agent worker finishes.
    WorkerDone {
        task_id: String,
        result: String,
    },
    /// FASE 2D: emitted when an MCP HTTP server requires OAuth authentication.
    /// The UI should open `auth_url` in the browser, then send `McpOAuthCallback`
    /// with the resulting access token.
    OAuthRequired {
        /// Registered server name (same as used in `AddMcpServer`).
        server_name: String,
        /// Full authorization URL including PKCE challenge, state, and scopes.
        auth_url: String,
        /// State nonce — must be echoed back in `McpOAuthCallback`.
        state: String,
    },
    /// FASE 4: session analytics snapshot emitted after every turn.
    /// Enables the UI to display real-time cost/usage stats and
    /// drives data-informed decisions for Phase 4 features.
    AnalyticsEvent {
        session_id: String,
        turns_completed: u32,
        /// Cumulative token usage for the session.
        total_input_tokens: u64,
        total_output_tokens: u64,
        /// Cumulative USD cost for the session.  Absent when model pricing unknown.
        #[serde(skip_serializing_if = "Option::is_none")]
        total_cost_usd: Option<f64>,
        /// Top tools used in the session, sorted descending by call count.
        top_tools: Vec<ToolUsageStat>,
        /// Model identifier active for this session.
        model: String,
    },
    Pong,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolResultStatus {
    Success,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OutputType {
    Text,
    Diff,
    Image,
}

// ─────────────────────────────────────────────────────
// Client → Agent Commands (stdin, one JSON per line)
// ─────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AionrsCommand {
    Message {
        msg_id: String,
        content: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        files: Option<Vec<String>>,
    },
    Stop,
    ToolApprove {
        call_id: String,
        scope: ApprovalScope,
    },
    ToolDeny {
        call_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    InitHistory {
        text: String,
    },
    SetMode {
        mode: AgentMode,
    },
    SetConfig {
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        thinking: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        thinking_budget: Option<u32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        effort: Option<String>,
    },
    AddMcpServer {
        name: String,
        transport: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        command: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        args: Option<Vec<String>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        env: Option<HashMap<String, String>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        headers: Option<HashMap<String, String>>,
        /// FASE 2D: optional OAuth configuration.  When provided and the server
        /// returns 401, the agent emits `OAuthRequired` with the authorization URL.
        #[serde(skip_serializing_if = "Option::is_none")]
        oauth_config: Option<McpOAuthConfig>,
    },
    /// FASE 2D: sent by the UI after the user completes the OAuth browser flow.
    /// The agent saves the token, retries the MCP connection, and emits `McpReady`.
    McpOAuthCallback {
        server_name: String,
        access_token: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        refresh_token: Option<String>,
        /// Unix timestamp (seconds) when the token expires.
        #[serde(skip_serializing_if = "Option::is_none")]
        expires_at: Option<u64>,
        /// Echo of the state nonce from `OAuthRequired` — validated for CSRF protection.
        state: String,
    },
    Ping,
    /// Phase 3A: user approves the plan produced in Plan mode; execution begins.
    ApprovePlan {
        msg_id: String,
    },
    /// Phase 3A: user rejects the plan; agent replans with optional feedback.
    RejectPlan {
        msg_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        feedback: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalScope {
    Once,
    Always,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentMode {
    Default,
    AutoEdit,
    Yolo,
    /// Phase 3A: agent produces a written plan before executing any tools.
    /// After `PlanReady` is emitted, execution is gated until `ApprovePlan`.
    Plan,
}
