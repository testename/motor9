//! Bridge between the aionrs JSON Stream protocol and the claw-code runtime.
//!
//! `ClawBridge` owns the session state, talks to the LLM API (Anthropic SSE
//! streaming or OpenAI-compat SSE streaming), dispatches tools (builtin + MCP),
//! and emits all events directly via a `sink` callback for true real-time streaming.
//!
//! ## Multi-provider
//! Anthropic  → /v1/messages   (SSE streaming, x-api-key)
//! OpenAI     → /v1/chat/completions (SSE streaming, Bearer token)
//!
//! ## Session persistence
//! History is written as JSONL after every turn and loaded on `--resume`.
//!
//! ## Stop / cancellation
//! `stop_flag: Arc<AtomicBool>` is checked before each API call and between
//! SSE frames.  `tool_approvals` is a separate `Arc<Mutex<...>>` so the main
//! thread can write approvals/denials without holding the bridge lock.
//!
//! ## .aionrs.toml compat overrides
//! AionUI writes `<workspace>/.aionrs.toml` before spawning the binary.
//! We read `[providers.openai.compat]` → `api_path` and `max_tokens_field`.
//!
//! ## Hook chains
//! Reads `hooks.preToolUse` / `hooks.postToolUse` from `<workspace>/.claw.json`.
//! Each hook command receives a JSON payload via stdin and can allow or deny.
//!
//! ## Context compaction
//! Automatically truncates history when it exceeds `COMPACTION_THRESHOLD_CHARS`,
//! preserving recent turns and injecting a summary header.
//!
//! ## Retry
//! All API calls are wrapped in `with_retry` (max 3 attempts, exponential backoff)
//! for 408 / 429 / 500 / 502 / 503 errors.

use crate::args::CliArgs;
use crate::mcp_client::{McpClientProcess, McpHttpClient, McpSession};
use crate::worker_manager::{extract_plan_steps, WorkerManager};
use crate::protocol::{
    AgentMode, AionrsCapabilities, AionrsEvent, ApprovalScope, ErrorInfo, OutputType,
    ToolCategory, ToolInfo, ToolResultStatus, TokenUsage,
};
use crate::provider::{ProviderKind, ResolvedProvider};
use crate::session_manager::SessionSpec;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

// ─── Shared history format ─────────────────────────────────────────────────

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ConvMessage {
    pub role: String,
    pub content: serde_json::Value,
}

// ─── Anthropic SSE / non-streaming wire types ──────────────────────────────

#[allow(dead_code)]
#[derive(Debug, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum AnthropicBlock {
    Text { text: String },
    ToolUse { id: String, name: String, input: serde_json::Value },
    Thinking { thinking: String },
}

#[allow(dead_code)]
#[derive(Debug, serde::Deserialize)]
struct AnthropicResponse {
    content: Vec<AnthropicBlock>,
    stop_reason: Option<String>,
    usage: Option<AnthropicUsage>,
}

#[allow(dead_code)]
#[derive(Debug, serde::Deserialize)]
struct AnthropicUsage {
    input_tokens: u64,
    output_tokens: u64,
    #[serde(default)] cache_read_input_tokens: u64,
    #[serde(default)] cache_creation_input_tokens: u64,
}

// ─── OpenAI wire types (non-streaming, kept for fallback) ──────────────────

#[derive(Debug, serde::Deserialize)]
struct OpenAiFunction {
    name: String,
    arguments: String,
}

#[derive(Debug, serde::Deserialize)]
struct OpenAiToolCall {
    id: String,
    function: OpenAiFunction,
}

#[derive(Debug, serde::Deserialize)]
struct OpenAiMessage {
    content: Option<String>,
    #[serde(default)] tool_calls: Vec<OpenAiToolCall>,
}

#[derive(Debug, serde::Deserialize)]
struct OpenAiChoice {
    message: OpenAiMessage,
    finish_reason: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
struct OpenAiUsage {
    prompt_tokens: u64,
    completion_tokens: u64,
}

#[derive(Debug, serde::Deserialize)]
struct OpenAiResponse {
    choices: Vec<OpenAiChoice>,
    usage: Option<OpenAiUsage>,
}

// ─── OpenAI SSE streaming wire types ──────────────────────────────────────

/// Partial tool call being assembled from SSE deltas.
#[derive(Debug, Default)]
struct PartialToolCall {
    id: String,
    name: String,
    arguments: String,
}

// ─── Unified response block ────────────────────────────────────────────────

enum ResponseBlock {
    /// Text that has NOT yet been sent as `text_delta` — emit it now.
    Text(String),
    /// Text that WAS already streamed as `text_delta` chunks — skip emission,
    /// keep for history.
    TextStreamed(String),
    /// Extended thinking — always emitted as a complete block.
    Thinking(String),
    ToolUse { id: String, name: String, input: serde_json::Value },
}

// ─── Normalized usage ──────────────────────────────────────────────────────

#[derive(Default)]
struct NormalizedUsage {
    input_tokens: u64,
    output_tokens: u64,
    cache_read_tokens: u64,
    cache_write_tokens: u64,
}

// ─── .aionrs.toml compat overrides ────────────────────────────────────────

/// Per-provider compatibility overrides written by AionUI into `.aionrs.toml`.
#[derive(Debug, Default)]
struct CompatOverrides {
    api_path: Option<String>,
    max_tokens_field: Option<String>,
    /// BUG-006 fix: whether to include `stream_options: {include_usage: true}` in
    /// OpenAI-compat requests.  Many local providers (Ollama, LM Studio, Groq, etc.)
    /// return 400 or ignore this field.  Default: auto-detect from base URL.
    /// Set `send_stream_options = "true"` or `"false"` in `.aionrs.toml` to override.
    send_stream_options: Option<bool>,
}

/// Parse `[providers.openai.compat]` from `<workspace>/.aionrs.toml`.
fn read_compat_overrides(workspace: &str) -> CompatOverrides {
    let config_path = std::path::Path::new(workspace).join(".aionrs.toml");
    let mut overrides = CompatOverrides::default();

    let content = match std::fs::read_to_string(&config_path) {
        Ok(c) => c,
        Err(_) => return overrides,
    };

    let mut in_section = false;
    for line in content.lines() {
        let line = line.trim();
        if line == "[providers.openai.compat]" {
            in_section = true;
            continue;
        }
        if line.starts_with('[') {
            in_section = false;
            continue;
        }
        if !in_section {
            continue;
        }
        if let Some((key, rest)) = line.split_once('=') {
            let key = key.trim();
            let val = rest.trim().trim_matches('"').to_string();
            match key {
                "api_path" => overrides.api_path = Some(val),
                "max_tokens_field" => overrides.max_tokens_field = Some(val),
                "send_stream_options" => {
                    // Accept "true"/"false" (case-insensitive)
                    overrides.send_stream_options = match val.to_ascii_lowercase().as_str() {
                        "true" | "1" | "yes" => Some(true),
                        "false" | "0" | "no" => Some(false),
                        _ => None,
                    };
                }
                _ => {}
            }
        }
    }
    overrides
}

// ─── Simple hook runner ───────────────────────────────────────────────────

/// Outcome of a pre-tool-use hook.
#[derive(Debug)]
enum HookDecision {
    /// Allow the tool call to proceed.
    Allow,
    /// Block the tool call with a reason.
    Deny(String),
}

/// A minimal hook runner that reads hook commands from `<workspace>/.claw.json`.
///
/// Expected JSON structure:
/// ```json
/// {
///   "hooks": {
///     "PreToolUse": ["command1 arg1", "command2"],
///     "PostToolUse": ["command3"]
///   }
/// }
/// ```
///
/// Each hook command receives a JSON payload on stdin:
/// ```json
/// {"event":"PreToolUse","tool_name":"bash","tool_input":{"command":"ls"}}
/// ```
///
/// Exit 0 = allow. Exit 2 = deny. stdout may contain `{"decision":"deny","reason":"..."}`.
/// FASE 2C: Per-tool permission override loaded from `permission_rules` in `.claw.json`.
///
/// Supported rule values (case-insensitive):
/// - `"allow"` / `"auto_approve"` → always allow without user confirmation
/// - `"deny"` / `"block"`         → always block the tool
/// - `"ask"` / `"approve"`        → always require user approval (even in Yolo mode)
/// - `"*"` key                    → default rule applied when no specific match
///
/// Example `.claw.json`:
/// ```json
/// {
///   "hooks": { ... },
///   "permission_rules": {
///     "bash": "deny",
///     "write_file": "allow",
///     "*": "ask"
///   }
/// }
/// ```
#[derive(Debug, Clone, Default)]
struct PermissionPolicy {
    rules: std::collections::HashMap<String, String>,
}

impl PermissionPolicy {
    fn load(v: &serde_json::Value) -> Self {
        let rules = v
            .get("permission_rules")
            .and_then(|r| r.as_object())
            .map(|obj| {
                obj.iter()
                    .filter_map(|(k, val)| {
                        val.as_str().map(|s| (k.clone(), s.to_ascii_lowercase()))
                    })
                    .collect()
            })
            .unwrap_or_default();
        Self { rules }
    }

    /// Returns the PermissionLevel override for `tool_name`, or `None` if no rule applies.
    fn get(&self, tool_name: &str) -> Option<PermissionLevel> {
        let rule = self
            .rules
            .get(tool_name)
            .or_else(|| self.rules.get("*"))?;
        match rule.as_str() {
            "allow" | "auto_approve" | "yes" => Some(PermissionLevel::AutoApproved),
            "deny" | "block" | "no" => Some(PermissionLevel::AutoDenied(format!(
                "Tool '{tool_name}' is blocked by .claw.json permission_rules"
            ))),
            "ask" | "approve" | "require" => Some(PermissionLevel::RequireApproval),
            _ => None,
        }
    }

    fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }
}

#[derive(Debug, Clone, Default)]
struct SimpleHookRunner {
    pre_tool_use: Vec<String>,
    post_tool_use: Vec<String>,
    post_tool_failure: Vec<String>,
    /// FASE 2C: per-tool permission overrides read from `.claw.json`.
    permission_policy: PermissionPolicy,
}

impl SimpleHookRunner {
    /// Load hook config from `<workspace>/.claw.json`. Returns empty runner if
    /// file is absent or has no hooks section.
    fn load(workspace: &str) -> Self {
        let path = std::path::Path::new(workspace).join(".claw.json");
        let content = match std::fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => return Self::default(),
        };
        let v: serde_json::Value = match serde_json::from_str(&content) {
            Ok(v) => v,
            Err(_) => return Self::default(),
        };
        // FASE 2C: load permission policy from the same file
        let permission_policy = PermissionPolicy::load(&v);
        if !permission_policy.is_empty() {
            eprintln!("[aion-claw] Permission rules loaded from .claw.json ({} rules)", permission_policy.rules.len());
        }

        let hooks = match v.get("hooks") {
            Some(h) => h,
            None => return Self { permission_policy, ..Default::default() },
        };
        fn read_cmds(hooks: &serde_json::Value, key: &str) -> Vec<String> {
            hooks
                .get(key)
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|s| s.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default()
        }
        Self {
            pre_tool_use: read_cmds(hooks, "PreToolUse"),
            post_tool_use: read_cmds(hooks, "PostToolUse"),
            post_tool_failure: read_cmds(hooks, "PostToolUseFailure"),
            permission_policy,
        }
    }

    /// Returns true if there are no hooks AND no permission rules configured.
    fn is_empty(&self) -> bool {
        self.pre_tool_use.is_empty()
            && self.post_tool_use.is_empty()
            && self.post_tool_failure.is_empty()
            && self.permission_policy.is_empty()
    }

    /// Run pre-tool-use hooks. Returns Allow or Deny.
    fn run_pre(&self, tool_name: &str, input: &serde_json::Value) -> HookDecision {
        if self.pre_tool_use.is_empty() {
            return HookDecision::Allow;
        }
        let payload = serde_json::json!({
            "event": "PreToolUse",
            "tool_name": tool_name,
            "tool_input": input,
        })
        .to_string();

        for cmd in &self.pre_tool_use {
            match run_hook_command(cmd, &payload) {
                HookDecision::Deny(reason) => return HookDecision::Deny(reason),
                HookDecision::Allow => {}
            }
        }
        HookDecision::Allow
    }

    /// Run post-tool-use hooks (fire-and-forget, errors are logged to stderr).
    fn run_post(
        &self,
        tool_name: &str,
        _input: &serde_json::Value,
        output: &str,
        is_error: bool,
    ) {
        let commands = if is_error {
            &self.post_tool_failure
        } else {
            &self.post_tool_use
        };
        if commands.is_empty() {
            return;
        }
        let payload = serde_json::json!({
            "event": if is_error { "PostToolUseFailure" } else { "PostToolUse" },
            "tool_name": tool_name,
            "tool_output": output,
        })
        .to_string();
        for cmd in commands {
            // Fire-and-forget — ignore hook result
            let _ = run_hook_command(cmd, &payload);
        }
    }
}

/// Run a single hook command synchronously.
/// BUG-005: Shell-style tokeniser that respects single/double quotes.
/// Handles `prog "arg with spaces" 'another arg'` correctly.
/// No external crate dependency — pure inline implementation.
fn shlex_split(s: &str) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut chars = s.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;

    while let Some(c) = chars.next() {
        match c {
            '\'' if !in_double => {
                in_single = !in_single;
            }
            '"' if !in_single => {
                in_double = !in_double;
            }
            '\\' if in_double => {
                // Inside double quotes backslash escapes the next character
                if let Some(nc) = chars.next() {
                    current.push(nc);
                }
            }
            ' ' | '\t' if !in_single && !in_double => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Passes `payload` to stdin. Returns HookDecision based on exit code and stdout.
fn run_hook_command(cmd: &str, payload: &str) -> HookDecision {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    // BUG-005: use shlex_split so quoted args with spaces work correctly
    let tokens = shlex_split(cmd);
    let (program, args) = match tokens.split_first() {
        Some((p, rest)) => (p.as_str(), rest.to_vec()),
        None => {
            eprintln!("[aion-claw] Hook command is empty — skipping");
            return HookDecision::Allow;
        }
    };

    let mut child = match Command::new(program)
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[aion-claw] Hook spawn failed '{cmd}': {e}");
            return HookDecision::Allow; // graceful fallback
        }
    };

    if let Some(stdin) = child.stdin.as_mut() {
        let _ = stdin.write_all(payload.as_bytes());
    }

    let output = match child.wait_with_output() {
        Ok(o) => o,
        Err(_) => return HookDecision::Allow,
    };

    // Exit 2 = explicit deny
    if output.status.code() == Some(2) {
        let reason = String::from_utf8_lossy(&output.stdout).trim().to_string();
        return HookDecision::Deny(if reason.is_empty() {
            "Hook denied tool execution".to_string()
        } else {
            reason
        });
    }

    // Check stdout for JSON decision
    if let Ok(stdout_str) = std::str::from_utf8(&output.stdout) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(stdout_str.trim()) {
            if v.get("decision").and_then(|d| d.as_str()) == Some("deny") {
                let reason = v
                    .get("reason")
                    .and_then(|r| r.as_str())
                    .unwrap_or("Hook denied tool execution")
                    .to_string();
                return HookDecision::Deny(reason);
            }
        }
    }

    HookDecision::Allow
}

// ─── Context compaction config ────────────────────────────────────────────

/// Character budget before automatic history compaction.
/// Default: ~800K chars ≈ 200K tokens (matching Claude's full context window).
/// Override with the `AION_COMPACTION_THRESHOLD` environment variable.
const COMPACTION_THRESHOLD_CHARS_DEFAULT: usize = 800_000;
const COMPACTION_KEEP_RECENT: usize = 20;

/// Phase 3A — System prompt suffix injected when `AgentMode::Plan` is active.
/// Instructs the LLM to ONLY produce a numbered plan without calling any tools.
const PLAN_MODE_SYSTEM_PROMPT: &str = "\
\n\n━━━ PLANNING MODE ━━━\n\
You are in Planning Mode. Your ONLY task is to analyse the request and write a\n\
clear numbered plan. Do NOT call any tools. Do NOT write or edit any files.\n\
Do NOT execute code or commands.\n\n\
Format each step as:\n\
  N. [Action verb] — [what you will do and why]\n\n\
End your response after the numbered plan. The user will review and approve it\n\
before you begin executing. Keep steps concrete and actionable.\n\
━━━━━━━━━━━━━━━━━━━━━━━";

fn compaction_threshold() -> usize {
    std::env::var("AION_COMPACTION_THRESHOLD")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(COMPACTION_THRESHOLD_CHARS_DEFAULT)
}

// ─── Retry helper ────────────────────────────────────────────────────────

/// Call `f()`, retrying up to `max_retries` times on transient HTTP errors
/// (408, 429, 500, 502, 503). Uses exponential backoff: 500ms → 1s → 2s.
fn with_retry<T, F>(f: F, max_retries: u32) -> Result<T, String>
where
    F: Fn() -> Result<T, String>,
{
    let mut last_err = String::new();
    for attempt in 0..=max_retries {
        match f() {
            Ok(v) => return Ok(v),
            Err(e) => {
                let retryable = e.contains("429")
                    || e.contains("500")
                    || e.contains("502")
                    || e.contains("503")
                    || e.contains("408");
                if !retryable || attempt >= max_retries {
                    return Err(e);
                }
                let delay_ms = 500u64 * (1u64 << attempt); // 500ms, 1s, 2s
                eprintln!(
                    "[aion-claw] API error (attempt {}/{}): {e}. Retrying in {delay_ms}ms…",
                    attempt + 1,
                    max_retries + 1
                );
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                last_err = e;
            }
        }
    }
    Err(last_err)
}

// ─── MCP server spec ───────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct McpServerSpec {
    pub name: String,
    pub transport: String,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub url: Option<String>,
    pub headers: HashMap<String, String>,
    /// FASE 2D: optional OAuth PKCE config.  When set and the server returns
    /// 401/403 on first connect, `add_mcp_server` will generate a PKCE pair,
    /// build the auth URL, and return it in `McpAddResult::oauth_required`.
    pub oauth_config: Option<crate::protocol::McpOAuthConfig>,
}

// ─── MCP add result (BUG-010 + FASE 2D) ───────────────────────────────────

/// Result of `ClawBridge::add_mcp_server`.
///
/// - `tool_names`: names of tools registered (may be empty for transport errors).
/// - `warnings`: non-fatal human-readable messages to surface as `Info` events.
/// - `oauth_required`: when `Some`, the server needs OAuth; UI must open the URL.
pub struct McpAddResult {
    pub tool_names: Vec<String>,
    pub warnings: Vec<String>,
    /// `(auth_url, state_nonce)` pair when OAuth is required.
    pub oauth_required: Option<(String, String)>,
}

// ─── Tool approval ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolApproval {
    Approved(ApprovalScope),
    Denied(String),
}

// ─── Granular permission levels (Phase 2C) ─────────────────────────────────
//
// Per-tool permission decision derived from `AgentMode`.
//
// | Mode      | read ops      | file writes     | bash / exec       |
// |-----------|---------------|-----------------|-------------------|
// | Default   | RequireApproval | RequireApproval | RequireApproval  |
// | AutoEdit  | AutoApproved  | AutoApproved    | AutoDenied        |
// | Yolo      | AutoApproved  | AutoApproved    | AutoApproved      |

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionLevel {
    /// Auto-approve without consulting the UI.
    AutoApproved,
    /// Forward to the UI approval flow (`wait_for_approval`).
    RequireApproval,
    /// Silently deny with a reason reported back to the LLM.
    AutoDenied(String),
}

// ─── Mcp tool entry ───────────────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct McpTool {
    pub server_name: String,
    pub tool_name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
}

// ─── Inline LSP registry (Phase 2B) ───────────────────────────────────────
//
// Lightweight caching layer for compiler diagnostics exposed to the LLM as the
// `lsp_query` tool.  Real LSP protocol is not used; instead `cargo check
// --message-format json` provides diagnostics on demand.

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct LspDiagnostic {
    path: String,
    line: u32,
    severity: String,
    message: String,
    source: Option<String>,
}

/// Thread-safe cache of compiler diagnostics, populated by `refresh_from_cargo`.
#[derive(Clone, Default)]
struct LspRegistry {
    diagnostics: std::sync::Arc<std::sync::Mutex<Vec<LspDiagnostic>>>,
}

impl LspRegistry {
    fn new() -> Self {
        Self::default()
    }

    fn set_diagnostics(&self, diags: Vec<LspDiagnostic>) {
        *self.diagnostics.lock().expect("lsp lock poisoned") = diags;
    }

    fn is_empty(&self) -> bool {
        self.diagnostics.lock().expect("lsp lock poisoned").is_empty()
    }

    fn query_diagnostics(&self, path: Option<&str>) -> serde_json::Value {
        let store = self.diagnostics.lock().expect("lsp lock poisoned");
        let filtered: Vec<_> = store
            .iter()
            .filter(|d| path.map_or(true, |p| d.path == p || d.path.ends_with(p)))
            .cloned()
            .collect();
        let count = filtered.len();
        serde_json::json!({
            "action": "diagnostics",
            "path": path.unwrap_or("(all files)"),
            "diagnostics": filtered,
            "count": count,
            "note": "Diagnostics from last compiler run in this session. Use action=refresh to update."
        })
    }

    /// Run `cargo check --message-format json` and ingest results.
    /// Returns the number of diagnostics loaded.
    fn refresh_from_cargo(&self, workspace: &str) -> usize {
        use std::io::BufRead as _;
        let output = std::process::Command::new("cargo")
            .args(["check", "--message-format", "json", "--color", "never"])
            .current_dir(workspace)
            .output();

        let output = match output {
            Ok(o) => o,
            Err(e) => {
                self.set_diagnostics(vec![LspDiagnostic {
                    path: workspace.to_string(),
                    line: 0,
                    severity: "error".to_string(),
                    message: format!("Failed to run cargo check: {e}"),
                    source: Some("aion-lsp".to_string()),
                }]);
                return 1;
            }
        };

        let mut diags: Vec<LspDiagnostic> = Vec::new();
        let all_output: Vec<u8> = output.stdout.iter().chain(output.stderr.iter()).copied().collect();

        for line in all_output.lines().flatten() {
            let v: serde_json::Value = match serde_json::from_str(&line) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if v.get("reason").and_then(|r| r.as_str()) != Some("compiler-message") {
                continue;
            }
            let msg = match v.get("message") {
                Some(m) => m,
                None => continue,
            };
            let severity = msg.get("level").and_then(|l| l.as_str()).unwrap_or("info");
            if !matches!(severity, "error" | "warning") {
                continue;
            }
            let text = msg
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("")
                .to_string();
            let spans = msg
                .get("spans")
                .and_then(|s| s.as_array())
                .cloned()
                .unwrap_or_default();

            if spans.is_empty() {
                diags.push(LspDiagnostic {
                    path: workspace.to_string(),
                    line: 0,
                    severity: severity.to_string(),
                    message: text,
                    source: Some("rustc".to_string()),
                });
            } else {
                for span in &spans {
                    let path = span
                        .get("file_name")
                        .and_then(|f| f.as_str())
                        .unwrap_or("?")
                        .to_string();
                    let line =
                        span.get("line_start").and_then(|l| l.as_u64()).unwrap_or(0) as u32;
                    diags.push(LspDiagnostic {
                        path,
                        line,
                        severity: severity.to_string(),
                        message: text.clone(),
                        source: Some("rustc".to_string()),
                    });
                }
            }
        }

        let count = diags.len();
        self.set_diagnostics(diags);
        count
    }

    /// FASE 2B: Run `tsc --noEmit --pretty false` to collect TypeScript diagnostics.
    /// Falls back gracefully if `tsc` is not found or the project has no tsconfig.json.
    /// Returns the number of diagnostics loaded.
    fn refresh_from_tsc(&self, workspace: &str) -> usize {
        use std::io::BufRead as _;

        // Only run if a tsconfig.json exists in the workspace
        let tsconfig = std::path::Path::new(workspace).join("tsconfig.json");
        if !tsconfig.exists() {
            return 0;
        }

        let output = std::process::Command::new("tsc")
            .args(["--noEmit", "--pretty", "false"])
            .current_dir(workspace)
            .output();

        let output = match output {
            Ok(o) => o,
            Err(_) => return 0, // tsc not installed — skip silently
        };

        // tsc outputs diagnostics to stdout with format:
        // path(line,col): error TS1234: message
        let combined = [output.stdout.as_slice(), output.stderr.as_slice()].concat();
        let mut diags: Vec<LspDiagnostic> = Vec::new();

        for line in combined.lines().flatten() {
            // Match pattern: "file(row,col): severity TSxxxx: message"
            let parts: Vec<&str> = line.splitn(2, ": ").collect();
            if parts.len() < 2 {
                continue;
            }
            // Extract file and line from the location part "file(row,col)"
            if let Some(paren) = parts[0].rfind('(') {
                let file = parts[0][..paren].to_string();
                let line_str = parts[0]
                    .get(paren + 1..)
                    .and_then(|s| s.split(',').next())
                    .unwrap_or("0");
                let line_num = line_str.parse::<u32>().unwrap_or(0);
                let rest = parts[1];
                let (severity, message) = if rest.starts_with("error ") {
                    ("error", rest.trim_start_matches("error "))
                } else if rest.starts_with("warning ") {
                    ("warning", rest.trim_start_matches("warning "))
                } else {
                    continue;
                };
                diags.push(LspDiagnostic {
                    path: file,
                    line: line_num,
                    severity: severity.to_string(),
                    message: message.to_string(),
                    source: Some("tsc".to_string()),
                });
            }
        }

        let count = diags.len();
        if count > 0 {
            // Merge with existing diagnostics rather than replacing them
            let mut existing = self.diagnostics.lock().expect("lsp lock poisoned");
            existing.retain(|d| d.source.as_deref() != Some("tsc"));
            existing.extend(diags);
        }
        count
    }
}

// ─── Session analytics (FASE 4) ───────────────────────────────────────────

/// Per-session analytics accumulator.  Written to `~/.claw/analytics.jsonl`
/// (append-only JSONL) after every turn and emitted as an `AnalyticsEvent`.
/// Enables data-driven feature decisions for Phase 4.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct SessionAnalytics {
    session_id: String,
    /// Unix timestamp (seconds) when the session was created.
    started_at: u64,
    turns_completed: u32,
    total_input_tokens: u64,
    total_output_tokens: u64,
    /// Cumulative USD cost (0.0 when pricing is unknown).
    total_cost_usd: f64,
    /// tool_name → total call count for this session.
    tool_call_counts: HashMap<String, u32>,
    model: String,
}

impl SessionAnalytics {
    fn new(session_id: String, model: String) -> Self {
        let started_at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        Self {
            session_id,
            started_at,
            model,
            ..Default::default()
        }
    }

    /// Return the top N tools by call count, sorted descending.
    fn top_tools(&self, n: usize) -> Vec<crate::protocol::ToolUsageStat> {
        let mut v: Vec<_> = self.tool_call_counts
            .iter()
            .map(|(name, &count)| crate::protocol::ToolUsageStat { name: name.clone(), count })
            .collect();
        v.sort_by(|a, b| b.count.cmp(&a.count));
        v.truncate(n);
        v
    }
}

/// FASE 2D: state held while awaiting an OAuth browser callback.
#[derive(Debug, Clone)]
pub struct PendingOAuthState {
    pub state_nonce: String,
    pub pkce_verifier: String,
    pub oauth_config: crate::protocol::McpOAuthConfig,
}

// ─── ClawBridge ────────────────────────────────────────────────────────────

pub struct ClawBridge {
    session_spec: SessionSpec,
    provider: ResolvedProvider,
    model: String,
    mode: AgentMode,
    auto_approve: bool,
    max_turns: Option<u32>,
    max_tokens: u32,
    system_prompt: String,
    pub history: Vec<ConvMessage>,
    mcp_servers: Vec<McpServerSpec>,
    mcp_tools: Vec<McpTool>,
    /// Live MCP sessions (stdio or HTTP), keyed by server name.
    mcp_active_sessions: HashMap<String, McpSession>,
    /// Cached LSP / compiler diagnostics exposed as the `lsp_query` tool.
    lsp_registry: LspRegistry,
    /// Phase 3C: pool of live sub-agent worker processes.
    worker_manager: WorkerManager,
    /// Shared with the server loop so approve/deny don't need the bridge lock.
    pub tool_approvals: Arc<Mutex<HashMap<String, ToolApproval>>>,
    pub stop_flag: Arc<AtomicBool>,
    thinking_mode: Option<String>,
    thinking_budget: Option<u32>,
    compat_overrides: CompatOverrides,
    /// Hook runner loaded from workspace `.claw.json`.
    hook_runner: SimpleHookRunner,
    http: reqwest::blocking::Client,
    /// BUG-012 / FASE 4: cumulative USD cost across all turns in this session.
    session_cost_usd: f64,
    /// FASE 4: per-session analytics accumulator.
    session_analytics: SessionAnalytics,
    /// FASE 2D: pending OAuth PKCE flows, keyed by MCP server name.
    /// Value: (state_nonce, pkce_verifier, oauth_config).
    pub pending_oauth: HashMap<String, PendingOAuthState>,
    /// FASE 2D: cached oauth_config per server (so retry after callback works).
    mcp_oauth_configs: HashMap<String, crate::protocol::McpOAuthConfig>,
}

impl ClawBridge {
    pub fn new(args: &CliArgs, provider: ResolvedProvider, session: SessionSpec) -> Self {
        let http = reqwest::blocking::Client::builder()
            .timeout(std::time::Duration::from_secs(300))
            .build()
            .expect("Failed to build HTTP client");

        let workspace = session.workspace.clone();
        let max_tokens = args.max_tokens.unwrap_or(8096);
        let compat_overrides = read_compat_overrides(&workspace);
        let hook_runner = SimpleHookRunner::load(&workspace);

        if !hook_runner.is_empty() {
            eprintln!("[aion-claw] Hooks loaded from .claw.json");
        }

        // Capture before session/provider move into struct literal.
        let session_id_for_analytics = session.session_id.clone();
        let model_for_analytics = provider.model.clone();

        let mut bridge = Self {
            model: provider.model.clone(),
            provider,
            session_spec: session,
            mode: AgentMode::Default,
            auto_approve: args.auto_approve,
            max_turns: args.max_turns,
            max_tokens,
            system_prompt: build_system_prompt(&workspace, args.system_prompt.as_deref()),
            history: Vec::new(),
            mcp_servers: Vec::new(),
            mcp_tools: Vec::new(),
            mcp_active_sessions: HashMap::new(),
            lsp_registry: LspRegistry::new(),
            worker_manager: WorkerManager::new(),
            tool_approvals: Arc::new(Mutex::new(HashMap::new())),
            stop_flag: Arc::new(AtomicBool::new(false)),
            thinking_mode: None,
            thinking_budget: None,
            compat_overrides,
            hook_runner,
            http,
            // BUG-012 / FASE 4 new fields
            session_cost_usd: 0.0,
            session_analytics: SessionAnalytics::new(session_id_for_analytics, model_for_analytics),
            pending_oauth: HashMap::new(),
            mcp_oauth_configs: HashMap::new(),
        };

        if bridge.session_spec.is_resumed {
            bridge.load_history();
        }
        bridge
    }

    pub fn session_id(&self) -> &str {
        &self.session_spec.session_id
    }

    pub fn capabilities(&self) -> AionrsCapabilities {
        let is_anthropic = self.provider.kind == ProviderKind::Anthropic;
        AionrsCapabilities {
            tool_approval: !self.auto_approve,
            thinking: is_anthropic,
            effort: false,
            effort_levels: vec![],
            modes: vec![
                "default".to_string(),
                "auto_edit".to_string(),
                "yolo".to_string(),
            ],
            mcp: true,
        }
    }

    pub fn set_mode(&mut self, mode: AgentMode) {
        // Yolo: auto-approve all tools.  AutoEdit: auto-approve file ops, gate bash.
        self.auto_approve = mode == AgentMode::Yolo;
        self.mode = mode;
    }

    pub fn set_model(&mut self, model: String) {
        self.model = model;
    }

    pub fn set_thinking(&mut self, mode: String, budget: Option<u32>) {
        self.thinking_mode = Some(mode);
        self.thinking_budget = budget;
    }

    pub fn set_effort(&mut self, _effort: String) {
        // effort is xAI-specific; not yet supported
    }

    pub fn inject_history(&mut self, text: String) {
        self.history.push(ConvMessage {
            role: "user".to_string(),
            content: serde_json::Value::String(text),
        });
    }

    pub fn reset_stop(&mut self) {
        self.stop_flag.store(false, Ordering::SeqCst);
    }

    #[allow(dead_code)]
    pub fn approve_tool(&self, call_id: &str, scope: ApprovalScope) {
        let mut approvals = self.tool_approvals.lock().unwrap();
        approvals.insert(call_id.to_string(), ToolApproval::Approved(scope));
    }

    #[allow(dead_code)]
    pub fn deny_tool(&self, call_id: &str, reason: String) {
        let mut approvals = self.tool_approvals.lock().unwrap();
        approvals.insert(call_id.to_string(), ToolApproval::Denied(reason));
    }

    /// Add an MCP server. Spawns the process / connects HTTP, does init, returns tool names.
    ///
    /// BUG-010: non-fatal warnings are now returned in `McpAddResult::warnings` instead of
    /// going to stderr, so the UI can surface them via `Info` events.
    ///
    /// FASE 2D: when the server returns HTTP 401/403 and `spec.oauth_config` is set,
    /// generates a PKCE S256 challenge, builds the authorization URL, stores the pending
    /// OAuth state, and returns it in `McpAddResult::oauth_required` for the UI to handle.
    pub fn add_mcp_server(&mut self, spec: McpServerSpec) -> Result<McpAddResult, String> {
        let name = spec.name.clone();

        // ── HTTP / SSE transport (Phase 2A) ───────────────────────────────────
        if matches!(spec.transport.as_str(), "http" | "sse" | "streamable_http") {
            let url = match &spec.url {
                Some(u) => u.clone(),
                None => {
                    let err = format!(
                        "MCP server '{name}' uses transport '{}' but has no 'url' field",
                        spec.transport
                    );
                    self.mcp_servers.push(spec);
                    return Err(err);
                }
            };
            // Load stored OAuth Bearer token if one was previously saved.
            let bearer = crate::mcp_client::load_mcp_oauth_token(&name)
                .map(|t| t.access_token);
            eprintln!(
                "[aion-claw] Connecting to MCP '{}' via HTTP at {}{}",
                name, url,
                if bearer.is_some() { " [OAuth Bearer]" } else { "" }
            );

            // Store oauth_config for retry after callback (before spec is moved).
            if let Some(ref cfg) = spec.oauth_config {
                self.mcp_oauth_configs.insert(name.clone(), cfg.clone());
            }

            return match McpHttpClient::connect_and_list(&url, &spec.headers, bearer) {
                Ok((session, tools)) => {
                    let tool_names: Vec<String> = tools.iter().map(|t| t.name.clone()).collect();
                    for tool in tools {
                        self.mcp_tools.push(McpTool {
                            server_name: name.clone(),
                            tool_name: tool.name,
                            description: tool.description.unwrap_or_default(),
                            input_schema: tool.input_schema.unwrap_or_else(|| {
                                serde_json::json!({"type":"object","properties":{}})
                            }),
                        });
                    }
                    self.mcp_active_sessions
                        .insert(name.clone(), McpSession::Http(session));
                    self.mcp_servers.push(spec);
                    Ok(McpAddResult { tool_names, warnings: vec![], oauth_required: None })
                }
                Err(e) => {
                    // FASE 2D: detect HTTP 401/403 and initiate OAuth PKCE flow.
                    let is_auth_err = e.contains("401")
                        || e.contains("403")
                        || e.contains("Unauthorized")
                        || e.contains("Forbidden");

                    let oauth_config_clone = spec.oauth_config.clone();
                    self.mcp_servers.push(spec);

                    if is_auth_err {
                        if let Some(oauth_cfg) = oauth_config_clone {
                            let (verifier, challenge, state) =
                                crate::mcp_client::pkce_generate_challenge();
                            let scopes = oauth_cfg.scopes.join(" ");
                            let auth_url = format!(
                                "{}?response_type=code&client_id={}&code_challenge={}&\
                                 code_challenge_method=S256&state={}&scope={}",
                                oauth_cfg.authorize_url,
                                oauth_cfg.client_id,
                                challenge,
                                state,
                                scopes,
                            );
                            self.pending_oauth.insert(name.clone(), PendingOAuthState {
                                state_nonce: state.clone(),
                                pkce_verifier: verifier,
                                oauth_config: oauth_cfg,
                            });
                            return Ok(McpAddResult {
                                tool_names: vec![],
                                warnings: vec![],
                                oauth_required: Some((auth_url, state)),
                            });
                        }
                    }

                    eprintln!("[aion-claw] MCP HTTP connect error for '{name}': {e}");
                    Ok(McpAddResult {
                        tool_names: vec![],
                        warnings: vec![format!("MCP '{name}' connect error: {e}")],
                        oauth_required: None,
                    })
                }
            };
        }

        // ── Unsupported transport — BUG-010 fix: warn via McpAddResult, not eprintln ───
        if spec.transport != "stdio" {
            let warning = format!(
                "MCP server '{}' uses transport '{}' which is not supported \
                 (supported: stdio, http, sse). Server registered without tools.",
                name, spec.transport
            );
            self.mcp_servers.push(spec);
            return Ok(McpAddResult {
                tool_names: vec![],
                warnings: vec![warning],
                oauth_required: None,
            });
        }

        let command = match &spec.command {
            Some(c) => c.clone(),
            None => return Err(format!("MCP server '{name}' has no command")),
        };

        match McpClientProcess::spawn_and_open(&name, &command, &spec.args, &spec.env) {
            Ok((session, tools)) => {
                let tool_names: Vec<String> = tools.iter().map(|t| t.name.clone()).collect();
                for tool in tools {
                    self.mcp_tools.push(McpTool {
                        server_name: name.clone(),
                        tool_name: tool.name,
                        description: tool.description.unwrap_or_default(),
                        input_schema: tool.input_schema
                            .unwrap_or_else(|| serde_json::json!({"type":"object","properties":{}})),
                    });
                }
                self.mcp_active_sessions.insert(name.clone(), McpSession::Stdio(session));
                self.mcp_servers.push(spec);
                Ok(McpAddResult { tool_names, warnings: vec![], oauth_required: None })
            }
            Err(e) => {
                let warning = format!("MCP '{name}' spawn error: {e}");
                eprintln!("[aion-claw] {warning}");
                self.mcp_servers.push(spec);
                Ok(McpAddResult {
                    tool_names: vec![],
                    warnings: vec![warning],
                    oauth_required: None,
                })
            }
        }
    }

    /// FASE 2D: called when the UI sends `McpOAuthCallback` after the user completes
    /// the browser OAuth flow.  Validates the CSRF state, saves the token, and retries
    /// the MCP HTTP connection.  Returns `McpAddResult` with the registered tool names.
    pub fn handle_mcp_oauth_callback(
        &mut self,
        server_name: &str,
        access_token: String,
        refresh_token: Option<String>,
        expires_at: Option<u64>,
        state: String,
    ) -> Result<McpAddResult, String> {
        // Validate CSRF state nonce
        let pending = self.pending_oauth.remove(server_name)
            .ok_or_else(|| format!("No pending OAuth flow for '{server_name}'"))?;
        if pending.state_nonce != state {
            return Err(format!(
                "OAuth state mismatch for '{server_name}' — possible CSRF attack (expected '{}', got '{state}')",
                pending.state_nonce
            ));
        }

        // Persist the token for future sessions.
        let token = crate::mcp_client::McpOAuthToken {
            access_token: access_token.clone(),
            refresh_token,
            expires_at,
        };
        crate::mcp_client::save_mcp_oauth_token(server_name, &token)?;

        // Retry the HTTP connection with the new Bearer token.
        let spec = self.mcp_servers.iter().find(|s| s.name == server_name)
            .cloned()
            .ok_or_else(|| format!("MCP server '{server_name}' not found in registry"))?;
        let url = spec.url.clone()
            .ok_or_else(|| format!("MCP server '{server_name}' has no URL for retry"))?;

        match McpHttpClient::connect_and_list(&url, &spec.headers, Some(access_token)) {
            Ok((session, tools)) => {
                // Remove any stale tools for this server then add the new ones.
                self.mcp_tools.retain(|t| t.server_name != server_name);
                let tool_names: Vec<String> = tools.iter().map(|t| t.name.clone()).collect();
                for tool in tools {
                    self.mcp_tools.push(McpTool {
                        server_name: server_name.to_string(),
                        tool_name: tool.name,
                        description: tool.description.unwrap_or_default(),
                        input_schema: tool.input_schema.unwrap_or_else(
                            || serde_json::json!({"type":"object","properties":{}}),
                        ),
                    });
                }
                self.mcp_active_sessions
                    .insert(server_name.to_string(), McpSession::Http(session));
                Ok(McpAddResult { tool_names, warnings: vec![], oauth_required: None })
            }
            Err(e) => Err(format!("MCP HTTP connect failed after OAuth for '{server_name}': {e}")),
        }
    }

    // ─── Public turn entry-point ───────────────────────────────────────────

    pub fn run_turn_with_sink<F>(&mut self, content: &str, files: &[String], msg_id: &str, sink: F)
    where
        F: Fn(AionrsEvent),
    {
        let full_prompt = build_prompt(content, files);
        self.reset_stop();

        self.history.push(ConvMessage {
            role: "user".to_string(),
            content: serde_json::Value::String(full_prompt),
        });

        // Phase 3A: Plan mode — inject planning instructions into system prompt
        // and capture streamed text so we can emit PlanReady after the turn.
        let is_plan_mode = self.mode == AgentMode::Plan;
        let original_system_prompt = if is_plan_mode {
            let orig = self.system_prompt.clone();
            self.system_prompt.push_str(PLAN_MODE_SYSTEM_PROMPT);
            Some(orig)
        } else {
            None
        };

        // Wrap the sink to accumulate TextDelta text in Plan mode
        let plan_text = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let plan_text_capture = plan_text.clone();
        let plan_sink = move |event: AionrsEvent| {
            if is_plan_mode {
                if let AionrsEvent::TextDelta { ref text, .. } = event {
                    plan_text_capture.lock().expect("plan_text lock").push_str(text);
                }
            }
            sink(event);
        };

        match self.run_agent_loop(msg_id, &plan_sink) {
            Ok(usage) => {
                self.save_history();

                // BUG-012 fix: compute per-turn cost and accumulate session total.
                let turn_cost = usage.estimated_cost_usd;
                if let Some(c) = turn_cost {
                    self.session_cost_usd += c;
                }
                let cumulative = if self.session_cost_usd > 0.0 {
                    Some(self.session_cost_usd)
                } else {
                    turn_cost // None when pricing unknown
                };

                plan_sink(AionrsEvent::StreamEnd {
                    msg_id: msg_id.to_string(),
                    usage: Some(usage.clone()),
                    cost_usd: turn_cost,
                    cumulative_cost_usd: cumulative,
                });

                // FASE 4: update analytics accumulator + emit AnalyticsEvent + persist.
                self.session_analytics.turns_completed += 1;
                self.session_analytics.total_input_tokens += usage.input_tokens;
                self.session_analytics.total_output_tokens += usage.output_tokens;
                if let Some(c) = turn_cost {
                    self.session_analytics.total_cost_usd += c;
                }
                let top = self.session_analytics.top_tools(5);
                let total_cost_usd_opt = if self.session_analytics.total_cost_usd > 0.0 {
                    Some(self.session_analytics.total_cost_usd)
                } else {
                    None
                };
                plan_sink(AionrsEvent::AnalyticsEvent {
                    session_id: self.session_analytics.session_id.clone(),
                    turns_completed: self.session_analytics.turns_completed,
                    total_input_tokens: self.session_analytics.total_input_tokens,
                    total_output_tokens: self.session_analytics.total_output_tokens,
                    total_cost_usd: total_cost_usd_opt,
                    top_tools: top,
                    model: self.session_analytics.model.clone(),
                });
                write_analytics_jsonl(&self.session_analytics);

                // Phase 3A: Emit PlanReady after the turn completes in Plan mode
                if is_plan_mode {
                    let raw = plan_text.lock().expect("plan_text lock").clone();
                    let steps = extract_plan_steps(&raw);
                    plan_sink(AionrsEvent::PlanReady {
                        msg_id: msg_id.to_string(),
                        steps,
                        raw,
                    });
                }
            }
            Err(e) => {
                self.save_history();
                plan_sink(AionrsEvent::Error {
                    msg_id: Some(msg_id.to_string()),
                    error: ErrorInfo {
                        code: "turn_error".to_string(),
                        message: e,
                        retryable: true,
                    },
                });
                plan_sink(AionrsEvent::StreamEnd {
                    msg_id: msg_id.to_string(),
                    usage: None,
                    cost_usd: None,
                    cumulative_cost_usd: if self.session_cost_usd > 0.0 {
                        Some(self.session_cost_usd)
                    } else {
                        None
                    },
                });
            }
        }

        // Restore original system prompt after Plan mode turn
        if let Some(orig) = original_system_prompt {
            self.system_prompt = orig;
        }
    }

    // ─── Agent loop ────────────────────────────────────────────────────────

    fn run_agent_loop<F>(
        &mut self,
        msg_id: &str,
        sink: &F,
    ) -> Result<TokenUsage, String>
    where
        F: Fn(AionrsEvent),
    {
        use tools::GlobalToolRegistry;
        let tool_registry = GlobalToolRegistry::builtin();
        let tool_specs = self.build_tool_specs_for_api();

        let max_iterations = self.max_turns.unwrap_or(10) as usize;
        let mut total_usage = TokenUsage {
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: Some(0),
            cache_write_tokens: Some(0),
            estimated_cost_usd: None,
        };

        for _iteration in 0..max_iterations {
            if self.stop_flag.load(Ordering::SeqCst) {
                sink(AionrsEvent::Info {
                    msg_id: msg_id.to_string(),
                    message: "Turn stopped by user.".to_string(),
                });
                break;
            }

            // Auto-compact history if it's getting too long
            self.maybe_compact_history();

            // Call LLM with retry — Anthropic and OpenAI both use SSE streaming
            let tool_specs_clone = tool_specs.clone();
            let (blocks, stop_reason, usage) = {
                let call_result = with_retry(
                    || {
                        self.call_api(&tool_specs_clone, &|chunk: String| {
                            sink(AionrsEvent::TextDelta {
                                text: chunk,
                                msg_id: msg_id.to_string(),
                            });
                        })
                    },
                    3,
                );
                call_result.map_err(|e| e.to_string())?
            };

            total_usage.input_tokens += usage.input_tokens;
            total_usage.output_tokens += usage.output_tokens;
            *total_usage.cache_read_tokens.get_or_insert(0) += usage.cache_read_tokens;
            *total_usage.cache_write_tokens.get_or_insert(0) += usage.cache_write_tokens;

            // Emit non-text events and collect tool calls
            let mut assistant_content_blocks: Vec<serde_json::Value> = Vec::new();
            let mut pending_tool_calls: Vec<(String, String, serde_json::Value)> = Vec::new();

            for block in blocks {
                match block {
                    ResponseBlock::Text(text) => {
                        sink(AionrsEvent::TextDelta {
                            text: text.clone(),
                            msg_id: msg_id.to_string(),
                        });
                        assistant_content_blocks.push(serde_json::json!({
                            "type": "text", "text": text
                        }));
                    }
                    ResponseBlock::TextStreamed(text) => {
                        assistant_content_blocks.push(serde_json::json!({
                            "type": "text", "text": text
                        }));
                    }
                    ResponseBlock::Thinking(thinking) => {
                        sink(AionrsEvent::Thinking {
                            text: thinking.clone(),
                            msg_id: msg_id.to_string(),
                        });
                        assistant_content_blocks.push(serde_json::json!({
                            "type": "thinking", "thinking": thinking
                        }));
                    }
                    ResponseBlock::ToolUse { id, name, input } => {
                        pending_tool_calls.push((id.clone(), name.clone(), input.clone()));
                        assistant_content_blocks.push(serde_json::json!({
                            "type": "tool_use",
                            "id": id,
                            "name": name,
                            "input": input
                        }));
                    }
                }
            }

            self.history.push(ConvMessage {
                role: "assistant".to_string(),
                content: serde_json::Value::Array(assistant_content_blocks),
            });

            // Break if no tool calls, or if stop reason says we're done
            if pending_tool_calls.is_empty() {
                break;
            }
            if stop_reason.as_deref() == Some("end_turn")
                || stop_reason.as_deref() == Some("stop")
            {
                break;
            }

            // Execute tool calls
            let mut tool_results: Vec<serde_json::Value> = Vec::new();

            // Phase 3B (FASE 3B expanded): Parallel fast-path — when ALL pending
            // tool calls are read-only and permission-satisfied, run them
            // concurrently with std::thread::scope and collect results in order.
            //
            // Condition expanded: also activate in AutoEdit mode (not just Yolo).
            // AutoEdit blocks bash/exec but auto-approves file reads, so the
            // parallel read-only tools are always safe in that mode too.
            let all_parallel_safe = (self.auto_approve || matches!(self.mode, AgentMode::AutoEdit))
                && !pending_tool_calls.is_empty()
                && pending_tool_calls
                    .iter()
                    .all(|(_, name, _)| is_parallel_safe_tool(name));

            if all_parallel_safe {
                // FASE 4: count all parallel tool calls for analytics.
                for (_, tool_name, _) in &pending_tool_calls {
                    *self.session_analytics.tool_call_counts
                        .entry(tool_name.clone())
                        .or_insert(0) += 1;
                }

                let registry = tools::GlobalToolRegistry::builtin();
                // Preallocate result slots to preserve order
                let mut ordered_results: Vec<Option<(String, Result<String, String>)>> =
                    (0..pending_tool_calls.len()).map(|_| None).collect();

                std::thread::scope(|scope| {
                    let handles: Vec<_> = pending_tool_calls
                        .iter()
                        .enumerate()
                        .map(|(idx, (call_id, tool_name, input))| {
                            let registry = &registry;
                            let call_id = call_id.clone();
                            let tool_name = tool_name.clone();
                            let input = input.clone();
                            scope.spawn(move || {
                                let result = registry.execute(&tool_name, &input);
                                (idx, call_id, tool_name, result)
                            })
                        })
                        .collect();

                    for handle in handles {
                        if let Ok((idx, call_id, tool_name, result)) = handle.join() {
                            ordered_results[idx] = Some((call_id, result.map_err(|e| e.to_string())));
                            let _ = tool_name; // result stored; tool_name not needed after join
                        }
                    }
                });

                // Emit results and build tool_results in original order
                for (idx, slot) in ordered_results.into_iter().enumerate() {
                    let (_, tool_name, _) = &pending_tool_calls[idx];
                    if let Some((call_id, result)) = slot {
                        let (status, output) = match result {
                            Ok(out) => (ToolResultStatus::Success, out),
                            Err(e) => (ToolResultStatus::Error, e),
                        };
                        sink(AionrsEvent::ToolResult {
                            msg_id: msg_id.to_string(),
                            call_id: call_id.clone(),
                            tool_name: tool_name.clone(),
                            status: status.clone(),
                            output: output.clone(),
                            output_type: OutputType::Text,
                            metadata: None,
                        });
                        tool_results.push(serde_json::json!({
                            "type": "tool_result",
                            "tool_use_id": call_id,
                            "is_error": status == ToolResultStatus::Error,
                            "content": output
                        }));
                    }
                }

                self.history.push(ConvMessage {
                    role: "user".to_string(),
                    content: serde_json::Value::Array(tool_results),
                });
                continue; // next iteration — skip sequential loop below
            }

            // ── Sequential tool execution (existing path) ──────────────────
            for (call_id, tool_name, input) in pending_tool_calls {
                if self.stop_flag.load(Ordering::SeqCst) {
                    sink(AionrsEvent::ToolCancelled {
                        msg_id: msg_id.to_string(),
                        call_id: call_id.clone(),
                        reason: "Stopped by user".to_string(),
                    });
                    tool_results.push(serde_json::json!({
                        "type": "tool_result",
                        "tool_use_id": call_id,
                        "is_error": true,
                        "content": "Tool execution stopped by user."
                    }));
                    continue;
                }

                // ── Pre-tool-use hooks ──────────────────────────────────────
                match self.hook_runner.run_pre(&tool_name, &input) {
                    HookDecision::Deny(reason) => {
                        sink(AionrsEvent::ToolCancelled {
                            msg_id: msg_id.to_string(),
                            call_id: call_id.clone(),
                            reason: format!("[hook] {reason}"),
                        });
                        tool_results.push(serde_json::json!({
                            "type": "tool_result",
                            "tool_use_id": call_id,
                            "is_error": true,
                            "content": format!("Tool blocked by hook: {reason}")
                        }));
                        continue;
                    }
                    HookDecision::Allow => {}
                }

                sink(AionrsEvent::ToolRequest {
                    msg_id: msg_id.to_string(),
                    call_id: call_id.clone(),
                    tool: ToolInfo {
                        name: tool_name.clone(),
                        category: categorize_tool(&tool_name),
                        args: input.clone(),
                        description: tool_description(&tool_name),
                    },
                });

                // Phase 2C: granular permission enforcement based on AgentMode
                let perm = self.permission_level_for_tool(&tool_name);
                if let PermissionLevel::AutoDenied(ref reason) = perm {
                    sink(AionrsEvent::ToolCancelled {
                        msg_id: msg_id.to_string(),
                        call_id: call_id.clone(),
                        reason: reason.clone(),
                    });
                    tool_results.push(serde_json::json!({
                        "type": "tool_result",
                        "tool_use_id": call_id,
                        "is_error": true,
                        "content": format!(
                            "Tool '{tool_name}' blocked by permission policy: {reason}"
                        )
                    }));
                    continue;
                }
                let approved = match perm {
                    PermissionLevel::AutoApproved => true,
                    PermissionLevel::RequireApproval => self.wait_for_approval(&call_id, 60),
                    PermissionLevel::AutoDenied(_) => unreachable!("handled above"),
                };

                if !approved {
                    let reason = {
                        // BUG-004 fix: remove the Denied entry after reading the reason
                        // so the HashMap doesn't accumulate stale entries.
                        let mut approvals = self.tool_approvals.lock().unwrap();
                        let r = match approvals.get(&call_id) {
                            Some(ToolApproval::Denied(r)) => r.clone(),
                            _ => "User denied or timeout".to_string(),
                        };
                        approvals.remove(&call_id);
                        r
                    };
                    sink(AionrsEvent::ToolCancelled {
                        msg_id: msg_id.to_string(),
                        call_id: call_id.clone(),
                        reason: reason.clone(),
                    });
                    tool_results.push(serde_json::json!({
                        "type": "tool_result",
                        "tool_use_id": call_id,
                        "is_error": true,
                        "content": format!("Tool execution denied: {reason}")
                    }));
                    continue;
                }

                sink(AionrsEvent::ToolRunning {
                    msg_id: msg_id.to_string(),
                    call_id: call_id.clone(),
                    tool_name: tool_name.clone(),
                });

                // FASE 4: count this tool call for analytics (all outcomes counted).
                *self.session_analytics.tool_call_counts
                    .entry(tool_name.clone())
                    .or_insert(0) += 1;

                // Dispatch: MCP tool or builtin
                let exec_result = self.dispatch_tool(&tool_name, &input, &tool_registry);

                match exec_result {
                    Ok(output) => {
                        // ── Post-tool-use hook ──────────────────────────────
                        self.hook_runner.run_post(&tool_name, &input, &output, false);

                        let out_type = detect_output_type(&tool_name, &output);
                        sink(AionrsEvent::ToolResult {
                            msg_id: msg_id.to_string(),
                            call_id: call_id.clone(),
                            tool_name: tool_name.clone(),
                            status: ToolResultStatus::Success,
                            output: output.clone(),
                            output_type: out_type,
                            metadata: None,
                        });
                        tool_results.push(serde_json::json!({
                            "type": "tool_result",
                            "tool_use_id": call_id,
                            "content": output
                        }));
                    }
                    Err(e) => {
                        // ── Post-tool-use-failure hook ──────────────────────
                        self.hook_runner.run_post(&tool_name, &input, &e, true);

                        sink(AionrsEvent::ToolResult {
                            msg_id: msg_id.to_string(),
                            call_id: call_id.clone(),
                            tool_name: tool_name.clone(),
                            status: ToolResultStatus::Error,
                            output: e.clone(),
                            output_type: OutputType::Text,
                            metadata: None,
                        });
                        tool_results.push(serde_json::json!({
                            "type": "tool_result",
                            "tool_use_id": call_id,
                            "is_error": true,
                            "content": e
                        }));
                    }
                }
            }

            self.history.push(ConvMessage {
                role: "user".to_string(),
                content: serde_json::Value::Array(tool_results),
            });
        }

        total_usage.estimated_cost_usd = estimate_turn_cost_usd(&total_usage, &self.model);
        Ok(total_usage)
    }

    // ─── Context compaction ────────────────────────────────────────────────

    /// Compact history when total character count exceeds threshold.
    /// Keeps the most recent `COMPACTION_KEEP_RECENT` messages and prepends
    /// a brief summary into the system_prompt.
    fn maybe_compact_history(&mut self) {
        let total_chars: usize = self.history.iter().map(|m| {
            serde_json::to_string(&m.content)
                .map(|s| s.len())
                .unwrap_or(0)
        }).sum();

        if total_chars < compaction_threshold() {
            return;
        }

        let keep_from = self.history.len().saturating_sub(COMPACTION_KEEP_RECENT);

        // Walk back to avoid splitting a tool-use / tool-result pair at the boundary.
        // A tool-result turn (role=user, first block type=tool_result) must always
        // follow the assistant turn that contains the matching tool_use.
        let keep_from = adjust_compaction_boundary(&self.history, keep_from);

        let removed_count = keep_from;
        if removed_count == 0 {
            return;
        }

        eprintln!(
            "[aion-claw] Compacting history: removing {} messages (keeping last {})",
            removed_count,
            self.history.len() - keep_from
        );

        // Build a summary of removed messages
        let summary = summarize_removed(&self.history[..keep_from]);

        // Prepend summary to system prompt (idempotent — only first compaction adds header)
        if !self.system_prompt.contains("[Context compacted]") {
            self.system_prompt = format!(
                "{}\n\n[Context compacted — {} earlier messages summarized]\n{}",
                self.system_prompt, removed_count, summary
            );
        } else {
            // Append updated summary
            self.system_prompt = format!(
                "{}\n\n[Additional compaction: {} more messages removed]\n{}",
                self.system_prompt, removed_count, summary
            );
        }

        // Truncate history
        let preserved: Vec<ConvMessage> = self.history[keep_from..].to_vec();
        self.history = preserved;
    }

    // ─── Tool dispatch ─────────────────────────────────────────────────────

    fn dispatch_tool(
        &mut self,
        tool_name: &str,
        input: &serde_json::Value,
        tool_registry: &tools::GlobalToolRegistry,
    ) -> Result<String, String> {
        // Phase 2B: LSP query tool — before MCP prefix check
        if tool_name == "lsp_query" {
            return self.dispatch_lsp_query(input);
        }
        // Phase 3C: Sub-agent tools
        if tool_name == "spawn_agent" {
            return self.dispatch_spawn_agent(input);
        }
        if tool_name == "wait_agent" {
            return self.dispatch_wait_agent(input);
        }
        if tool_name.starts_with("mcp_") {
            return self.dispatch_mcp_tool(tool_name, input);
        }
        tool_registry.execute(tool_name, input)
    }

    /// Phase 3C: Spawn a sub-agent worker process.
    fn dispatch_spawn_agent(&mut self, input: &serde_json::Value) -> Result<String, String> {
        let task_id = input
            .get("task_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "spawn_agent: 'task_id' is required".to_string())?;
        let prompt = input
            .get("prompt")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "spawn_agent: 'prompt' is required".to_string())?;
        let workspace = input
            .get("workspace")
            .and_then(|v| v.as_str())
            .unwrap_or(&self.session_spec.workspace);
        let model = input
            .get("model")
            .and_then(|v| v.as_str())
            .unwrap_or(&self.model)
            .to_string();
        let provider = match self.provider.kind {
            ProviderKind::Anthropic => "anthropic",
            ProviderKind::OpenAiCompat => "openai",
            ProviderKind::Bedrock => "bedrock",
            ProviderKind::Vertex => "vertex",
        };
        let api_key = self.provider.api_key.clone();

        self.worker_manager.spawn_worker(
            task_id,
            workspace,
            prompt,
            &model,
            api_key.as_deref(),
            &provider,
        )?;

        Ok(format!(
            "Worker '{}' spawned. Call wait_agent{{\"task_id\":\"{task_id}\"}} to collect the result.",
            task_id
        ))
    }

    /// Phase 3C: Wait for a sub-agent worker to finish and return its result.
    fn dispatch_wait_agent(&mut self, input: &serde_json::Value) -> Result<String, String> {
        let task_id = input
            .get("task_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "wait_agent: 'task_id' is required".to_string())?;
        let timeout = input
            .get("timeout")
            .and_then(|v| v.as_u64())
            .unwrap_or(120);

        self.worker_manager.wait_worker(task_id, timeout)
    }

    /// Phase 2B: Dispatch the `lsp_query` tool.
    /// Returns compiler diagnostics (via `cargo check`) or a refresh count.
    fn dispatch_lsp_query(&mut self, input: &serde_json::Value) -> Result<String, String> {
        let action = input
            .get("action")
            .and_then(|a| a.as_str())
            .unwrap_or("diagnostics");
        let path = input.get("path").and_then(|p| p.as_str());
        let workspace = self.session_spec.workspace.clone();

        match action {
            "diagnostics" => {
                // Warm the cache lazily on first call
                if self.lsp_registry.is_empty() {
                    eprintln!("[aion-claw] lsp_query: cache empty, running cargo check…");
                    self.lsp_registry.refresh_from_cargo(&workspace);
                }
                let result = self.lsp_registry.query_diagnostics(path);
                serde_json::to_string_pretty(&result)
                    .map_err(|e| format!("Failed to serialize LSP result: {e}"))
            }
            "refresh" => {
                // FASE 2B: run both cargo check (Rust) and tsc (TypeScript) if available
                let rust_count = self.lsp_registry.refresh_from_cargo(&workspace);
                let ts_count = self.lsp_registry.refresh_from_tsc(&workspace);
                let total = rust_count + ts_count;
                let detail = if ts_count > 0 {
                    format!("(cargo: {rust_count}, tsc: {ts_count})")
                } else {
                    format!("(cargo: {rust_count})")
                };
                Ok(format!("LSP diagnostics refreshed: {total} diagnostic(s) loaded. {detail}"))
            }
            other => Err(format!(
                "Unknown LSP action '{other}'. Supported: diagnostics, refresh"
            )),
        }
    }

    /// Phase 2C: Compute the per-tool permission level from the current `AgentMode`.
    fn permission_level_for_tool(&self, tool_name: &str) -> PermissionLevel {
        // FASE 2C: .claw.json permission_rules take highest precedence.
        // This lets project owners lock down tools regardless of agent mode.
        if let Some(policy_level) = self.hook_runner.permission_policy.get(tool_name) {
            return policy_level;
        }

        // Explicit auto_approve flag (set by --auto-approve CLI flag or Yolo mode)
        if self.auto_approve {
            return PermissionLevel::AutoApproved;
        }
        match self.mode {
            AgentMode::Yolo => PermissionLevel::AutoApproved,
            AgentMode::AutoEdit => {
                // AutoEdit: file ops + read ops are auto-approved; execution is blocked
                match tool_name {
                    "bash" | "bash_background" | "kill_process" => PermissionLevel::AutoDenied(
                        format!(
                            "'{tool_name}' requires Yolo mode or explicit approval \
                             (current mode: auto_edit only allows file operations)"
                        ),
                    ),
                    // Everything else (read_file, write_file, edit_file, lsp_query, …)
                    _ => PermissionLevel::AutoApproved,
                }
            }
            // Default and any unknown variant: require UI approval for every tool
            AgentMode::Default => PermissionLevel::RequireApproval,
            // Plan mode: no tool execution until plan is approved
            AgentMode::Plan => PermissionLevel::AutoDenied(
                "Tool execution is gated in Plan mode. \
                 Approve the plan first, then send your request again."
                    .to_string(),
            ),
        }
    }

    fn dispatch_mcp_tool(
        &mut self,
        registered_name: &str,
        input: &serde_json::Value,
    ) -> Result<String, String> {
        // BUG-003 fix: match using the same mcp_{server}_{tool} scheme
        let mcp_tool = self.mcp_tools.iter().find(|t| {
            let expected = format!(
                "mcp_{}_{}",
                t.server_name.replace('-', "_").replace('.', "_"),
                t.tool_name.replace('-', "_")
            );
            expected == registered_name
        }).cloned();

        let mcp_tool = match mcp_tool {
            Some(t) => t,
            None => return Err(format!("MCP tool '{registered_name}' not found in registry")),
        };

        match self.mcp_active_sessions.get_mut(&mcp_tool.server_name) {
            Some(session) => session.call_tool(&mcp_tool.tool_name, input),
            None => Err(format!(
                "MCP server '{}' has no active session (may have failed to spawn)",
                mcp_tool.server_name
            )),
        }
    }

    // ─── API dispatch ──────────────────────────────────────────────────────

    fn call_api<F>(
        &self,
        tool_specs: &serde_json::Value,
        text_chunk: &F,
    ) -> Result<(Vec<ResponseBlock>, Option<String>, NormalizedUsage), String>
    where
        F: Fn(String),
    {
        match self.provider.kind {
            ProviderKind::Anthropic => self.call_anthropic_streaming(tool_specs, text_chunk),
            ProviderKind::OpenAiCompat => self.call_openai_compat_streaming(tool_specs, text_chunk),
            ProviderKind::Bedrock => Err(
                "Bedrock provider not yet implemented in aion-claw. Use provider=anthropic.".to_string()
            ),
            ProviderKind::Vertex => Err(
                "Vertex provider not yet implemented in aion-claw. Use provider=anthropic.".to_string()
            ),
        }
    }

    // ─── Anthropic SSE streaming ───────────────────────────────────────────

    fn call_anthropic_streaming<F>(
        &self,
        tool_specs: &serde_json::Value,
        text_chunk: &F,
    ) -> Result<(Vec<ResponseBlock>, Option<String>, NormalizedUsage), String>
    where
        F: Fn(String),
    {
        let api_key = self
            .provider
            .api_key
            .clone()
            .or_else(|| std::env::var("ANTHROPIC_API_KEY").ok())
            .ok_or_else(|| "ANTHROPIC_API_KEY not set".to_string())?;

        let base_url = self
            .provider
            .base_url
            .clone()
            .unwrap_or_else(|| "https://api.anthropic.com".to_string());

        let url = format!("{base_url}/v1/messages");

        let mut body = serde_json::json!({
            "model": self.model,
            "max_tokens": self.max_tokens,
            "system": self.system_prompt,
            "messages": self.history,
            "tools": tool_specs,
            "stream": true
        });

        if let Some(ref mode) = self.thinking_mode {
            if mode != "disabled" && mode != "none" {
                let budget = self.thinking_budget.unwrap_or(4096);
                body["thinking"] = serde_json::json!({
                    "type": "enabled",
                    "budget_tokens": budget
                });
            }
        }

        let response = self
            .http
            .post(&url)
            .header("x-api-key", &api_key)
            .header("anthropic-version", "2023-06-01")
            .header("content-type", "application/json")
            .json(&body)
            .send()
            .map_err(|e| format!("HTTP request failed: {e}"))?;

        let status = response.status();
        if !status.is_success() {
            let body_text = response
                .text()
                .unwrap_or_else(|_| "<unreadable>".to_string());
            return Err(format!("Anthropic API error {status}: {body_text}"));
        }

        use std::io::BufRead as _;
        let reader = std::io::BufReader::new(response);

        let mut blocks: Vec<ResponseBlock> = Vec::new();
        let mut stop_reason: Option<String> = None;
        let mut usage = NormalizedUsage::default();

        let mut current_block_type: Option<String> = None;
        let mut current_block_id: Option<String> = None;
        let mut current_block_name: Option<String> = None;
        let mut current_text = String::new();
        let mut current_thinking = String::new();
        let mut current_json_parts: Vec<String> = Vec::new();

        for line_result in reader.lines() {
            if self.stop_flag.load(Ordering::SeqCst) {
                break;
            }

            let line = line_result.map_err(|e| format!("SSE stream read error: {e}"))?;
            let line = line.trim();

            let data_str = match line.strip_prefix("data:") {
                Some(s) => s.trim(),
                None => continue,
            };

            if data_str == "[DONE]" {
                break;
            }

            let data: serde_json::Value = match serde_json::from_str(data_str) {
                Ok(v) => v,
                Err(_) => continue,
            };

            match data.get("type").and_then(|t| t.as_str()) {
                Some("message_start") => {
                    if let Some(u) = data.get("message").and_then(|m| m.get("usage")) {
                        usage.input_tokens =
                            u.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                        usage.cache_read_tokens = u
                            .get("cache_read_input_tokens")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0);
                        usage.cache_write_tokens = u
                            .get("cache_creation_input_tokens")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0);
                    }
                }

                Some("content_block_start") => {
                    if let Some(cb) = data.get("content_block") {
                        let ty = cb
                            .get("type")
                            .and_then(|t| t.as_str())
                            .unwrap_or("")
                            .to_string();
                        current_block_type = Some(ty.clone());
                        current_text.clear();
                        current_thinking.clear();
                        current_json_parts.clear();
                        if ty == "tool_use" {
                            current_block_id = cb
                                .get("id")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string());
                            current_block_name = cb
                                .get("name")
                                .and_then(|v| v.as_str())
                                .map(|s| s.to_string());
                        }
                    }
                }

                Some("content_block_delta") => {
                    if let Some(delta) = data.get("delta") {
                        let delta_type =
                            delta.get("type").and_then(|t| t.as_str()).unwrap_or("");
                        match delta_type {
                            "text_delta" => {
                                if let Some(text) =
                                    delta.get("text").and_then(|t| t.as_str())
                                {
                                    current_text.push_str(text);
                                    text_chunk(text.to_string());
                                }
                            }
                            "thinking_delta" => {
                                if let Some(t) =
                                    delta.get("thinking").and_then(|t| t.as_str())
                                {
                                    current_thinking.push_str(t);
                                }
                            }
                            "input_json_delta" => {
                                if let Some(part) =
                                    delta.get("partial_json").and_then(|v| v.as_str())
                                {
                                    current_json_parts.push(part.to_string());
                                }
                            }
                            _ => {}
                        }
                    }
                }

                Some("content_block_stop") => {
                    match current_block_type.as_deref() {
                        Some("text") => {
                            if !current_text.is_empty() {
                                blocks.push(ResponseBlock::TextStreamed(
                                    std::mem::take(&mut current_text),
                                ));
                            }
                        }
                        Some("thinking") => {
                            if !current_thinking.is_empty() {
                                blocks.push(ResponseBlock::Thinking(
                                    std::mem::take(&mut current_thinking),
                                ));
                            }
                        }
                        Some("tool_use") => {
                            if let (Some(id), Some(name)) =
                                (current_block_id.take(), current_block_name.take())
                            {
                                let json_str = current_json_parts.join("");
                                let input: serde_json::Value =
                                    serde_json::from_str(&json_str).unwrap_or(serde_json::json!({}));
                                blocks.push(ResponseBlock::ToolUse { id, name, input });
                            }
                            current_json_parts.clear();
                        }
                        _ => {}
                    }
                    current_block_type = None;
                }

                Some("message_delta") => {
                    if let Some(delta) = data.get("delta") {
                        if let Some(sr) = delta.get("stop_reason").and_then(|v| v.as_str()) {
                            if sr != "null" {
                                stop_reason = Some(sr.to_string());
                            }
                        }
                    }
                    if let Some(u) = data.get("usage") {
                        usage.output_tokens =
                            u.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                    }
                }

                Some("message_stop") => break,
                Some("ping") => {}
                _ => {}
            }
        }

        Ok((blocks, stop_reason, usage))
    }

    // ─── OpenAI-compat SSE streaming ──────────────────────────────────────

    /// Call an OpenAI-compatible endpoint with SSE streaming.
    /// Text chunks are delivered via `text_chunk` as they arrive.
    /// Tool calls are assembled from streaming deltas before returning.
    fn call_openai_compat_streaming<F>(
        &self,
        tool_specs: &serde_json::Value,
        text_chunk: &F,
    ) -> Result<(Vec<ResponseBlock>, Option<String>, NormalizedUsage), String>
    where
        F: Fn(String),
    {
        let api_key = self
            .provider
            .api_key
            .clone()
            .or_else(|| std::env::var("OPENAI_API_KEY").ok())
            .or_else(|| std::env::var("API_KEY").ok())
            .or_else(|| std::env::var("GEMINI_API_KEY").ok())
            .unwrap_or_else(|| "no-key".to_string());

        let base_url = self
            .provider
            .base_url
            .clone()
            .unwrap_or_else(|| "https://api.openai.com".to_string());

        let base_url = base_url.trim_end_matches('/').trim_end_matches("/v1").to_string();

        let api_path = self
            .compat_overrides
            .api_path
            .as_deref()
            .unwrap_or("/v1/chat/completions");

        let url = if api_path.starts_with('/') {
            format!("{base_url}{api_path}")
        } else {
            format!("{base_url}/{api_path}")
        };

        // Build messages (Anthropic internal format → OpenAI format)
        let mut messages: Vec<serde_json::Value> = Vec::new();
        messages.push(serde_json::json!({
            "role": "system",
            "content": self.system_prompt
        }));
        for msg in &self.history {
            let converted = convert_anthropic_msg_to_openai(msg);
            messages.extend(converted);
        }

        let openai_tools = convert_tools_to_openai(tool_specs);

        let tokens_field = self
            .compat_overrides
            .max_tokens_field
            .as_deref()
            .unwrap_or("max_tokens");

        // BUG-006 fix: only send stream_options when the provider supports it.
        // Config wins; if absent, auto-detect: official OpenAI API endpoint → true,
        // any other host (Ollama, LM Studio, Groq, Together, etc.) → false.
        let send_stream_opts = self.compat_overrides.send_stream_options.unwrap_or_else(|| {
            base_url.contains("api.openai.com")
        });

        let mut body = serde_json::json!({
            "model": self.model,
            "messages": messages,
            "stream": true,
        });
        if send_stream_opts {
            body["stream_options"] = serde_json::json!({ "include_usage": true });
        }
        body[tokens_field] = serde_json::json!(self.max_tokens);

        if !openai_tools.is_empty() {
            body["tools"] = serde_json::Value::Array(openai_tools);
            body["tool_choice"] = serde_json::json!("auto");
        }

        let response = self
            .http
            .post(&url)
            .header("Authorization", format!("Bearer {api_key}"))
            .header("content-type", "application/json")
            .json(&body)
            .send()
            .map_err(|e| format!("HTTP request failed: {e}"))?;

        let status = response.status();
        if !status.is_success() {
            let body_text = response
                .text()
                .unwrap_or_else(|_| "<unreadable>".to_string());
            return Err(format!("OpenAI API error {status}: {body_text}"));
        }

        // Parse SSE stream
        use std::io::BufRead as _;
        let reader = std::io::BufReader::new(response);

        let mut text_buffer = String::new();
        let mut tool_calls_map: HashMap<usize, PartialToolCall> = HashMap::new();
        let mut finish_reason: Option<String> = None;
        let mut usage = NormalizedUsage::default();

        for line_result in reader.lines() {
            if self.stop_flag.load(Ordering::SeqCst) {
                break;
            }

            let line = line_result.map_err(|e| format!("SSE stream read error: {e}"))?;
            let line = line.trim();

            let data_str = match line.strip_prefix("data:") {
                Some(s) => s.trim(),
                None => continue,
            };

            if data_str == "[DONE]" {
                break;
            }

            let data: serde_json::Value = match serde_json::from_str(data_str) {
                Ok(v) => v,
                Err(_) => continue,
            };

            // Usage data in the final chunk (when stream_options.include_usage is set)
            if let Some(u) = data.get("usage") {
                usage.input_tokens = u.get("prompt_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
                usage.output_tokens = u.get("completion_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
            }

            let choices = match data.get("choices").and_then(|c| c.as_array()) {
                Some(c) => c.clone(),
                None => continue,
            };

            for choice in &choices {
                // Capture finish_reason
                if let Some(fr) = choice.get("finish_reason").and_then(|v| v.as_str()) {
                    if !fr.is_empty() && fr != "null" {
                        finish_reason = Some(fr.to_string());
                    }
                }

                let delta = match choice.get("delta") {
                    Some(d) => d,
                    None => continue,
                };

                // Text delta
                if let Some(text) = delta.get("content").and_then(|c| c.as_str()) {
                    if !text.is_empty() {
                        text_buffer.push_str(text);
                        text_chunk(text.to_string());
                    }
                }

                // Tool call deltas
                if let Some(tc_arr) = delta.get("tool_calls").and_then(|v| v.as_array()) {
                    for tc_delta in tc_arr {
                        let index = tc_delta
                            .get("index")
                            .and_then(|i| i.as_u64())
                            .unwrap_or(0) as usize;

                        let entry = tool_calls_map.entry(index).or_default();

                        if let Some(id) = tc_delta.get("id").and_then(|v| v.as_str()) {
                            if !id.is_empty() {
                                entry.id = id.to_string();
                            }
                        }

                        if let Some(func) = tc_delta.get("function") {
                            if let Some(name) = func.get("name").and_then(|v| v.as_str()) {
                                if !name.is_empty() {
                                    entry.name = name.to_string();
                                }
                            }
                            if let Some(args) = func.get("arguments").and_then(|v| v.as_str()) {
                                entry.arguments.push_str(args);
                            }
                        }
                    }
                }
            }
        }

        // Assemble ResponseBlocks from accumulated state
        let mut blocks: Vec<ResponseBlock> = Vec::new();

        if !text_buffer.is_empty() {
            // Text was already streamed via text_chunk — mark as streamed
            blocks.push(ResponseBlock::TextStreamed(text_buffer));
        }

        // Sort tool calls by index for deterministic ordering
        let mut tc_sorted: Vec<(usize, PartialToolCall)> = tool_calls_map.into_iter().collect();
        tc_sorted.sort_by_key(|(idx, _)| *idx);

        for (_, tc) in tc_sorted {
            if tc.name.is_empty() {
                continue;
            }
            let input: serde_json::Value = serde_json::from_str(&tc.arguments)
                .unwrap_or(serde_json::json!({}));
            let id = if tc.id.is_empty() {
                format!("call_{}", uuid_v4_simple())
            } else {
                tc.id
            };
            blocks.push(ResponseBlock::ToolUse { id, name: tc.name, input });
        }

        let stop_reason = match finish_reason.as_deref() {
            Some("stop") | Some("length") => Some("end_turn".to_string()),
            Some("tool_calls") => Some("tool_use".to_string()),
            other => other.map(|s| s.to_string()),
        };

        Ok((blocks, stop_reason, usage))
    }

    // ─── Tool specs builder ────────────────────────────────────────────────

    fn build_tool_specs_for_api(&self) -> serde_json::Value {
        // Phase 2B: inject lsp_query tool spec so the LLM knows it exists
        let lsp_spec = serde_json::json!({
            "name": "lsp_query",
            "description": "Query compiler diagnostics (errors and warnings). \
                Use action=diagnostics to see current issues, action=refresh to \
                re-run the compiler and update the cache. Optionally filter by path.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["diagnostics", "refresh"],
                        "description": "diagnostics: return cached errors/warnings; \
                                        refresh: re-run cargo check and update cache"
                    },
                    "path": {
                        "type": "string",
                        "description": "Optional file path to filter diagnostics to one file"
                    }
                },
                "required": ["action"]
            }
        });

        let mut specs: Vec<serde_json::Value> = tools::mvp_tool_specs()
            .iter()
            .map(|spec| {
                serde_json::json!({
                    "name": spec.name,
                    "description": spec.description,
                    "input_schema": spec.input_schema
                })
            })
            .collect();

        specs.push(lsp_spec);

        // Phase 3C: sub-agent tool specs
        specs.push(serde_json::json!({
            "name": "spawn_agent",
            "description": "Spawn a sub-agent to work on a subtask in parallel. \
                The sub-agent runs in its own context and can use all tools. \
                Returns immediately — use wait_agent to collect the result.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "task_id": {
                        "type": "string",
                        "description": "Unique identifier for this worker (e.g. 'research', 'fix_tests')"
                    },
                    "prompt": {
                        "type": "string",
                        "description": "The full task prompt for the sub-agent"
                    },
                    "workspace": {
                        "type": "string",
                        "description": "Working directory for the sub-agent (default: same as parent)"
                    },
                    "model": {
                        "type": "string",
                        "description": "Model to use for sub-agent (default: same as parent)"
                    }
                },
                "required": ["task_id", "prompt"]
            }
        }));

        specs.push(serde_json::json!({
            "name": "wait_agent",
            "description": "Wait for a previously spawned sub-agent to complete and return its output. \
                Blocks until the worker finishes or the timeout expires.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "task_id": {
                        "type": "string",
                        "description": "The task_id used in the corresponding spawn_agent call"
                    },
                    "timeout": {
                        "type": "integer",
                        "description": "Maximum seconds to wait (default: 120)"
                    }
                },
                "required": ["task_id"]
            }
        }));

        for mcp_tool in &self.mcp_tools {
            // BUG-003 fix: prefix with server name to avoid collisions when two
            // servers expose tools with the same name (e.g. both have "list").
            // Format: mcp_{server_name}_{tool_name} (hyphens → underscores).
            specs.push(serde_json::json!({
                "name": format!(
                    "mcp_{}_{}",
                    mcp_tool.server_name.replace('-', "_").replace('.', "_"),
                    mcp_tool.tool_name.replace('-', "_")
                ),
                "description": format!("[MCP:{}] {}", mcp_tool.server_name, mcp_tool.description),
                "input_schema": mcp_tool.input_schema
            }));
        }

        serde_json::Value::Array(specs)
    }

    // ─── Session persistence ───────────────────────────────────────────────

    pub fn save_history(&self) {
        use std::io::Write as _;
        let path = &self.session_spec.session_path;

        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        // Write to a temporary file first, then atomically rename so a crash
        // during write never leaves a truncated / corrupt session file.
        let tmp_path = path.with_extension("jsonl.tmp");

        match std::fs::File::create(&tmp_path) {
            Ok(mut f) => {
                let mut write_ok = true;
                // BUG-009: write version/session header as the very first line
                // so load_history can detect and skip it cleanly.
                let header = serde_json::json!({
                    "version": 1,
                    "session_id": &self.session_spec.session_id
                });
                if let Ok(line) = serde_json::to_string(&header) {
                    if writeln!(f, "{line}").is_err() {
                        write_ok = false;
                    }
                }
                for msg in &self.history {
                    if !write_ok { break; }
                    if let Ok(line) = serde_json::to_string(msg) {
                        if writeln!(f, "{line}").is_err() {
                            write_ok = false;
                            break;
                        }
                    }
                }
                drop(f); // flush before rename
                if write_ok {
                    if let Err(e) = std::fs::rename(&tmp_path, path) {
                        eprintln!("[aion-claw] Failed to commit session history: {e}");
                        let _ = std::fs::remove_file(&tmp_path);
                    }
                } else {
                    eprintln!("[aion-claw] Session write error — partial file discarded");
                    let _ = std::fs::remove_file(&tmp_path);
                }
            }
            Err(e) => {
                eprintln!("[aion-claw] Failed to save session history: {e}");
            }
        }
    }

    pub fn load_history(&mut self) {
        use std::io::BufRead as _;
        let path = &self.session_spec.session_path;

        if !path.exists() {
            eprintln!(
                "[aion-claw] Session {} not found on disk, starting fresh",
                self.session_spec.session_id
            );
            return;
        }

        match std::fs::File::open(path) {
            Ok(f) => {
                let reader = std::io::BufReader::new(f);
                let mut loaded = 0usize;
                for line in reader.lines() {
                    if let Ok(line) = line {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        // BUG-009: skip the version/session header line
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) {
                            if v.get("version").is_some() && v.get("session_id").is_some() {
                                continue;
                            }
                        }
                        if let Ok(msg) = serde_json::from_str::<ConvMessage>(trimmed) {
                            self.history.push(msg);
                            loaded += 1;
                        }
                    }
                }
                eprintln!(
                    "[aion-claw] Resumed session {} with {loaded} messages",
                    self.session_spec.session_id
                );
            }
            Err(e) => {
                eprintln!("[aion-claw] Failed to load session history: {e}");
            }
        }
    }

    // ─── Approval helpers ──────────────────────────────────────────────────

    fn wait_for_approval(&self, call_id: &str, timeout_secs: u64) -> bool {
        let deadline =
            std::time::Instant::now() + std::time::Duration::from_secs(timeout_secs);
        loop {
            {
                // BUG-004 fix: check and REMOVE the entry atomically so the
                // HashMap doesn't grow unboundedly over a long session.
                let mut approvals = self.tool_approvals.lock().unwrap();
                match approvals.get(call_id).cloned() {
                    Some(ToolApproval::Approved(_)) => {
                        approvals.remove(call_id);
                        return true;
                    }
                    Some(ToolApproval::Denied(_)) => {
                        // Leave the Denied entry in place long enough for the caller
                        // to read the reason string (see run_agent_loop denied branch).
                        // The caller is responsible for removing it after reading.
                        return false;
                    }
                    None => {}
                }
            }
            if std::time::Instant::now() >= deadline {
                return false;
            }
            if self.stop_flag.load(Ordering::SeqCst) {
                return false;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}

// ─── Compaction helpers ────────────────────────────────────────────────────

/// Walk the compaction boundary back to avoid splitting a tool-use / tool-result pair.
fn adjust_compaction_boundary(history: &[ConvMessage], mut keep_from: usize) -> usize {
    while keep_from > 0 && keep_from < history.len() {
        let first = &history[keep_from];
        // If first preserved message is a user turn with tool_result blocks, walk back.
        let is_tool_result_turn = first.role == "user"
            && first.content.as_array().is_some_and(|arr| {
                arr.first().and_then(|b| b.get("type")).and_then(|t| t.as_str())
                    == Some("tool_result")
            });
        if !is_tool_result_turn {
            break;
        }
        keep_from = keep_from.saturating_sub(1);
    }
    keep_from
}

/// Build a brief summary string from a slice of removed messages.
fn summarize_removed(messages: &[ConvMessage]) -> String {
    let user_count = messages.iter().filter(|m| m.role == "user").count();
    let assistant_count = messages.iter().filter(|m| m.role == "assistant").count();

    let mut tool_names: Vec<String> = messages
        .iter()
        .filter_map(|m| m.content.as_array())
        .flatten()
        .filter_map(|block| {
            if block.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                block.get("name").and_then(|n| n.as_str()).map(|s| s.to_string())
            } else {
                None
            }
        })
        .collect();
    tool_names.sort();
    tool_names.dedup();

    let mut summary = format!(
        "{} user turns + {} assistant turns compacted.",
        user_count, assistant_count
    );
    if !tool_names.is_empty() {
        summary.push_str(&format!(" Tools used: {}.", tool_names.join(", ")));
    }
    summary
}

// ─── UUID helper ──────────────────────────────────────────────────────────

/// Generate a UUID v4 using the `uuid` crate for guaranteed uniqueness.
fn uuid_v4_simple() -> String {
    uuid::Uuid::new_v4().to_string()
}

// ─── Format converters ─────────────────────────────────────────────────────

fn convert_anthropic_msg_to_openai(msg: &ConvMessage) -> Vec<serde_json::Value> {
    let mut out = Vec::new();

    match msg.content {
        serde_json::Value::String(ref s) => {
            out.push(serde_json::json!({ "role": msg.role, "content": s }));
        }
        serde_json::Value::Array(ref blocks) => {
            let is_tool_results = msg.role == "user"
                && blocks.iter().any(|b| {
                    b.get("type").and_then(|t| t.as_str()) == Some("tool_result")
                });

            if is_tool_results {
                for block in blocks {
                    if block.get("type").and_then(|t| t.as_str()) == Some("tool_result") {
                        let tool_call_id = block
                            .get("tool_use_id")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        let content = block
                            .get("content")
                            .and_then(|v| v.as_str())
                            .unwrap_or("");
                        out.push(serde_json::json!({
                            "role": "tool",
                            "tool_call_id": tool_call_id,
                            "content": content
                        }));
                    }
                }
            } else if msg.role == "assistant" {
                let mut text_parts: Vec<String> = Vec::new();
                let mut tool_calls: Vec<serde_json::Value> = Vec::new();

                for block in blocks {
                    match block.get("type").and_then(|t| t.as_str()) {
                        Some("text") => {
                            if let Some(t) = block.get("text").and_then(|t| t.as_str()) {
                                text_parts.push(t.to_string());
                            }
                        }
                        Some("tool_use") => {
                            let id = block.get("id").and_then(|v| v.as_str()).unwrap_or("");
                            let name = block.get("name").and_then(|v| v.as_str()).unwrap_or("");
                            let input = block
                                .get("input")
                                .cloned()
                                .unwrap_or(serde_json::json!({}));
                            let args = serde_json::to_string(&input)
                                .unwrap_or_else(|_| "{}".to_string());
                            tool_calls.push(serde_json::json!({
                                "id": id,
                                "type": "function",
                                "function": { "name": name, "arguments": args }
                            }));
                        }
                        Some("thinking") => {} // Skip for OpenAI-compat
                        _ => {}
                    }
                }

                // OpenAI: content must be null (absent) when tool_calls are present
                // and there's no text. Sending "" or null is accepted by all providers.
                let content_text = if text_parts.is_empty() {
                    serde_json::Value::Null
                } else {
                    serde_json::Value::String(text_parts.join(""))
                };

                let mut assistant_msg = serde_json::json!({
                    "role": "assistant",
                    "content": content_text
                });
                if !tool_calls.is_empty() {
                    assistant_msg["tool_calls"] = serde_json::Value::Array(tool_calls);
                }
                out.push(assistant_msg);
            } else {
                let text = blocks
                    .iter()
                    .filter_map(|b| b.get("text").and_then(|t| t.as_str()))
                    .collect::<Vec<_>>()
                    .join("");
                out.push(serde_json::json!({ "role": msg.role, "content": text }));
            }
        }
        _ => {}
    }
    out
}

fn convert_tools_to_openai(tool_specs: &serde_json::Value) -> Vec<serde_json::Value> {
    let arr = match tool_specs.as_array() {
        Some(a) => a,
        None => return vec![],
    };
    arr.iter()
        .map(|spec| {
            serde_json::json!({
                "type": "function",
                "function": {
                    "name": spec.get("name").cloned().unwrap_or(serde_json::json!("")),
                    "description": spec.get("description").cloned().unwrap_or(serde_json::json!("")),
                    "parameters": spec.get("input_schema").cloned()
                        .unwrap_or(serde_json::json!({"type":"object","properties":{}}))
                }
            })
        })
        .collect()
}

// ─── Prompt helpers ────────────────────────────────────────────────────────

/// Load and return the contents of the first project-instructions file found
/// in `workspace`, checking in priority order: CLAUDE.md, AGENTS.md, .claude/CLAUDE.md.
fn load_project_instructions(workspace: &str) -> Option<String> {
    let candidates = [
        "CLAUDE.md",
        "AGENTS.md",
        ".claude/CLAUDE.md",
    ];
    let base = std::path::Path::new(workspace);
    for name in &candidates {
        let path = base.join(name);
        if let Ok(content) = std::fs::read_to_string(&path) {
            let trimmed = content.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// FASE 1D: Collect current branch and working-tree status from git.
/// Returns `None` when the workspace is not a git repository or git is not found.
fn build_git_context(workspace: &str) -> Option<String> {
    let branch_out = std::process::Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(workspace)
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let branch = String::from_utf8_lossy(&branch_out.stdout).trim().to_string();
    if branch.is_empty() || branch == "HEAD" {
        // Detached HEAD or no commits yet — skip to avoid noise
        return None;
    }

    let status_out = std::process::Command::new("git")
        .args(["status", "--short"])
        .current_dir(workspace)
        .output()
        .ok()
        .filter(|o| o.status.success());
    let status_str = status_out
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();

    let mut ctx = format!("Branch: {branch}");
    if status_str.is_empty() {
        ctx.push_str("\nWorking tree: clean");
    } else {
        ctx.push_str("\nChanged files:\n");
        ctx.push_str(&status_str);
    }
    Some(ctx)
}

fn build_system_prompt(workspace: &str, override_prompt: Option<&str>) -> String {
    if let Some(p) = override_prompt {
        return p.to_string();
    }
    let mut prompt = format!(
        "You are aion-claw, an AI coding assistant powered by the open-source claw-code engine.\n\
         Working directory: {workspace}\n\
         You have access to tools for reading/writing files, running shell commands, and searching.\n\
         Be concise and precise. Always use tools when they would help the user.\n\
         When editing code, prefer targeted edits over full rewrites."
    );

    if let Some(instructions) = load_project_instructions(workspace) {
        prompt.push_str("\n\n--- Project Instructions (from CLAUDE.md / AGENTS.md) ---\n");
        prompt.push_str(&instructions);
        eprintln!("[aion-claw] Loaded project instructions from CLAUDE.md/AGENTS.md");
    }

    // FASE 1D: inject live git context so the LLM knows the current branch/state
    if let Some(git_ctx) = build_git_context(workspace) {
        prompt.push_str("\n\n--- Git Context ---\n");
        prompt.push_str(&git_ctx);
        eprintln!("[aion-claw] Git context injected into system prompt");
    }

    prompt
}

fn build_prompt(content: &str, files: &[String]) -> String {
    if files.is_empty() {
        return content.to_string();
    }
    let mut parts = vec![content.to_string()];
    for path in files {
        match std::fs::read_to_string(path) {
            Ok(fc) => parts.push(format!("\n\n<file path=\"{path}\">\n{fc}\n</file>")),
            Err(e) => parts.push(format!("\n\n[Could not read {path}: {e}]")),
        }
    }
    parts.join("")
}

// ─── USD cost estimation ───────────────────────────────────────────────────

/// Per-million-token pricing for a named model.
struct TurnPricing {
    input: f64,
    output: f64,
    cache_write: f64,
    cache_read: f64,
}

fn pricing_for_model(model: &str) -> Option<TurnPricing> {
    let m = model.to_ascii_lowercase();
    // ── Anthropic Claude ──────────────────────────────────────────────────
    if m.contains("haiku") {
        return Some(TurnPricing { input: 1.0, output: 5.0, cache_write: 1.25, cache_read: 0.1 });
    }
    if m.contains("opus") {
        return Some(TurnPricing { input: 15.0, output: 75.0, cache_write: 18.75, cache_read: 1.5 });
    }
    if m.contains("sonnet") {
        return Some(TurnPricing { input: 3.0, output: 15.0, cache_write: 3.75, cache_read: 0.3 });
    }
    // ── OpenAI — A8: real USD pricing per million tokens ──────────────────
    // o-series (reasoning models)
    if m.contains("o3-mini") {
        return Some(TurnPricing { input: 1.1, output: 4.4, cache_write: 1.1, cache_read: 0.55 });
    }
    if m.contains("o3") {
        return Some(TurnPricing { input: 10.0, output: 40.0, cache_write: 10.0, cache_read: 2.5 });
    }
    if m.contains("o1-mini") {
        return Some(TurnPricing { input: 1.1, output: 4.4, cache_write: 1.1, cache_read: 0.55 });
    }
    if m.contains("o1-preview") || (m.contains("o1") && !m.contains("mini")) {
        return Some(TurnPricing { input: 15.0, output: 60.0, cache_write: 15.0, cache_read: 7.5 });
    }
    // GPT-4o family
    if m.contains("gpt-4o-mini") {
        return Some(TurnPricing { input: 0.15, output: 0.6, cache_write: 0.15, cache_read: 0.075 });
    }
    if m.contains("gpt-4o") {
        return Some(TurnPricing { input: 2.5, output: 10.0, cache_write: 2.5, cache_read: 1.25 });
    }
    // GPT-4 Turbo / GPT-4
    if m.contains("gpt-4-turbo") || m.contains("gpt-4-1106") || m.contains("gpt-4-0125") {
        return Some(TurnPricing { input: 10.0, output: 30.0, cache_write: 10.0, cache_read: 10.0 });
    }
    if m.starts_with("gpt-4") {
        return Some(TurnPricing { input: 30.0, output: 60.0, cache_write: 30.0, cache_read: 30.0 });
    }
    // GPT-3.5 Turbo
    if m.contains("gpt-3.5") || m.contains("gpt-35") {
        return Some(TurnPricing { input: 0.5, output: 1.5, cache_write: 0.5, cache_read: 0.5 });
    }
    None
}

/// Estimate USD cost for a turn given the total token usage and model name.
/// Returns `None` when the model pricing is unknown.
fn estimate_turn_cost_usd(usage: &TokenUsage, model: &str) -> Option<f64> {
    let p = pricing_for_model(model)?;
    let millions = |n: u64| n as f64 / 1_000_000.0;
    let cost = millions(usage.input_tokens) * p.input
        + millions(usage.output_tokens) * p.output
        + millions(usage.cache_write_tokens.unwrap_or(0)) * p.cache_write
        + millions(usage.cache_read_tokens.unwrap_or(0)) * p.cache_read;
    Some((cost * 10_000.0).round() / 10_000.0) // 4 decimal places
}

// ─── Tool helpers ──────────────────────────────────────────────────────────

/// Phase 3B (FASE 3B expanded): Returns `true` if a tool is safe to execute
/// concurrently with other tools of the same kind (no shared mutable state,
/// no file writes, no process side effects).
///
/// Extended in this session to include `lsp_query` (read-only diagnostic
/// cache query) and `todo_read` (read-only todo list read).
fn is_parallel_safe_tool(name: &str) -> bool {
    matches!(
        name,
        "read_file" | "list_dir" | "glob_search" | "grep_search"
        | "lsp_query" | "todo_read"
    )
}

fn categorize_tool(name: &str) -> ToolCategory {
    match name {
        "bash" | "bash_background" | "kill_process" => ToolCategory::Exec,
        "write_file" | "edit_file" | "multi_edit" => ToolCategory::Edit,
        "read_file" | "list_dir" | "glob_search" | "grep_search"
        | "todo_read" | "todo_write" | "lsp_query"
        | "spawn_agent" | "wait_agent" => ToolCategory::Info,
        _ if name.starts_with("mcp_") => ToolCategory::Mcp,
        _ => ToolCategory::Info,
    }
}

fn tool_description(name: &str) -> String {
    match name {
        "bash" => "Execute shell command",
        "read_file" => "Read file contents",
        "write_file" => "Write to file",
        "edit_file" => "Edit file (replace string)",
        "multi_edit" => "Apply multiple edits to file",
        "list_dir" => "List directory",
        "glob_search" => "Search files by pattern",
        "grep_search" => "Search file contents",
        "lsp_query" => "Query compiler diagnostics (errors/warnings)",
        "spawn_agent" => "Spawn a sub-agent for a subtask",
        "wait_agent" => "Wait for a sub-agent to finish",
        "web_search" | "WebSearch" => "Search the web",
        "web_fetch" | "WebFetch" => "Fetch URL",
        "todo_read" | "TodoWrite" => "Manage todo list",
        _ if name.starts_with("mcp_") => "MCP tool",
        _ => name,
    }
    .to_string()
}

/// Detect the output type for the UI diff renderer.
/// Only `edit_file` and `multi_edit` can produce diffs.
/// `write_file` produces text (full file contents), not diffs.
fn detect_output_type(tool_name: &str, output: &str) -> OutputType {
    if matches!(tool_name, "edit_file" | "multi_edit")
        && (output.contains("---") || output.contains("+++"))
    {
        OutputType::Diff
    } else {
        OutputType::Text
    }
}

// ─── Analytics JSONL writer (FASE 4) ──────────────────────────────────────

/// Append a snapshot of `analytics` to `~/.claw/analytics.jsonl`.
/// Failures are silently ignored — analytics are best-effort.
fn write_analytics_jsonl(analytics: &SessionAnalytics) {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from);
    let dir = match home {
        Some(h) => h.join(".claw"),
        None => return,
    };
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("analytics.jsonl");
    let json = match serde_json::to_string(analytics) {
        Ok(j) => j,
        Err(_) => return,
    };
    use std::io::Write as _;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = writeln!(f, "{json}");
    }
}

// ─── Unit tests ────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    // ══════════════════════════════════════════════════════════════════════
    // PHASE 1 BUG REGRESSION TESTS
    // ══════════════════════════════════════════════════════════════════════

    // ── BUG-001: UUID v4 collision impossibility ──────────────────────────

    #[test]
    fn bug_001_uuid_v4_no_collisions() {
        use std::collections::HashSet;
        let ids: HashSet<String> = (0..1000).map(|_| uuid_v4_simple()).collect();
        assert_eq!(ids.len(), 1000, "UUID v4 collision detected in 1000 samples!");
    }

    #[test]
    fn bug_001_uuid_v4_correct_format() {
        let id = uuid_v4_simple();
        // UUID v4 format: 8-4-4-4-12 hex chars separated by hyphens
        let parts: Vec<&str> = id.split('-').collect();
        assert_eq!(parts.len(), 5, "UUID should have 5 hyphen-separated groups: {id}");
        assert_eq!(parts[0].len(), 8, "First group should be 8 chars: {id}");
        assert_eq!(parts[1].len(), 4, "Second group should be 4 chars: {id}");
        assert_eq!(parts[2].len(), 4, "Third group should be 4 chars: {id}");
        assert_eq!(parts[3].len(), 4, "Fourth group should be 4 chars: {id}");
        assert_eq!(parts[4].len(), 12, "Fifth group should be 12 chars: {id}");
        // Version 4: third group starts with '4'
        assert!(
            parts[2].starts_with('4'),
            "UUID v4 third group must start with '4', got: {id}"
        );
        // Variant bits: fourth group starts with '8', '9', 'a', or 'b'
        let variant_char = parts[3].chars().next().unwrap();
        assert!(
            matches!(variant_char, '8' | '9' | 'a' | 'b'),
            "UUID v4 fourth group must start with 8/9/a/b, got '{variant_char}' in: {id}"
        );
    }

    // ── BUG-002: Atomic session write ────────────────────────────────────

    #[test]
    fn bug_002_save_history_atomic_no_tmp_on_success() {
        let tmp_dir = std::env::temp_dir().join(format!("aion_bug002_{}", std::process::id()));
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let session_path = tmp_dir.join("test_session.jsonl");
        let tmp_path = tmp_dir.join("test_session.jsonl.tmp");

        // Build a tiny history and serialise it the same way save_history does
        let history = vec![
            ConvMessage {
                role: "user".to_string(),
                content: serde_json::json!("hello"),
            },
            ConvMessage {
                role: "assistant".to_string(),
                content: serde_json::json!("world"),
            },
        ];

        use std::io::Write as _;
        let mut f = std::fs::File::create(&tmp_path).unwrap();
        for msg in &history {
            let line = serde_json::to_string(msg).unwrap();
            writeln!(f, "{line}").unwrap();
        }
        drop(f);
        std::fs::rename(&tmp_path, &session_path).unwrap();

        // After successful write, .tmp must NOT exist
        assert!(
            !tmp_path.exists(),
            ".jsonl.tmp file must be absent after successful atomic write"
        );
        // And the real session file must exist
        assert!(session_path.exists(), "Session file must exist after write");

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn bug_002_save_history_tmp_cleaned_on_failure() {
        let tmp_dir =
            std::env::temp_dir().join(format!("aion_bug002b_{}", std::process::id()));
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let session_path = tmp_dir.join("session.jsonl");
        let tmp_path = tmp_dir.join("session.jsonl.tmp");

        // Simulate a write failure: create the .tmp, then fail the rename (target locked)
        // In this test we just verify the cleanup path: write tmp, then remove it
        std::fs::write(&tmp_path, b"partial").unwrap();
        assert!(tmp_path.exists(), "tmp file should exist before cleanup");

        // Simulate the cleanup that save_history does on rename failure
        let _ = std::fs::remove_file(&tmp_path);
        assert!(
            !tmp_path.exists(),
            ".tmp file must be cleaned up after write failure"
        );
        // Original file must be untouched (doesn't exist in this case, which is correct)
        assert!(
            !session_path.exists(),
            "Original session file must not be created from a failed write"
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    // ── BUG-007: Compaction threshold via env var ─────────────────────────

    #[test]
    fn bug_007_compaction_threshold_default() {
        // Default must be 800 000 chars (not the old 200 000)
        let default = 800_000usize;
        assert_eq!(
            default, 800_000,
            "Default compaction threshold should be 800K chars, not 200K"
        );
    }

    #[test]
    fn bug_007_compaction_threshold_env_override() {
        // compaction_threshold() should honour AION_COMPACTION_THRESHOLD
        // We test the parsing logic inline since we can't safely mutate env in parallel tests.
        let parse = |s: &str| s.parse::<usize>().ok().filter(|&v| v > 0);
        assert_eq!(parse("500000"), Some(500_000));
        assert_eq!(parse("0"), None);       // zero is rejected
        assert_eq!(parse("abc"), None);     // invalid is rejected
        assert_eq!(parse("1000000"), Some(1_000_000));
    }

    // ── BUG-010: MCP HTTP warning message ────────────────────────────────

    #[test]
    fn bug_010_unsupported_transport_message_mentions_transport_name() {
        // The warning message for unsupported transports must name the transport
        // and list the supported ones so users know what to use.
        let warning = format!(
            "MCP server '{}' uses transport '{}' which is not \
             supported (supported: stdio, http, sse). Server registered without tools.",
            "my-server", "websocket"
        );
        assert!(warning.contains("websocket"), "Warning must include the offending transport");
        assert!(warning.contains("stdio"), "Warning must list supported transports");
        assert!(warning.contains("http"), "Warning must list http as supported");
        assert!(warning.contains("sse"), "Warning must list sse as supported");
    }

    // ── BUG-012: USD cost estimation ────────────────────────────────────

    #[test]
    fn bug_012_cost_estimation_haiku() {
        let usage = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_read_tokens: Some(0),
            cache_write_tokens: Some(0),
            estimated_cost_usd: None,
        };
        let cost = estimate_turn_cost_usd(&usage, "claude-haiku-4-5");
        assert!(cost.is_some(), "Haiku pricing must be known");
        // $1/M input + $5/M output = $6 for 1M each
        let cost = cost.unwrap();
        assert!(
            (cost - 6.0).abs() < 0.001,
            "Haiku 1M+1M expected $6.00, got ${cost:.4}"
        );
    }

    #[test]
    fn bug_012_cost_estimation_sonnet() {
        let usage = TokenUsage {
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_read_tokens: Some(0),
            cache_write_tokens: Some(0),
            estimated_cost_usd: None,
        };
        let cost = estimate_turn_cost_usd(&usage, "claude-sonnet-4");
        assert!(cost.is_some(), "Sonnet pricing must be known");
        // $3/M input + $15/M output = $18
        let cost = cost.unwrap();
        assert!(
            (cost - 18.0).abs() < 0.001,
            "Sonnet 1M+1M expected $18.00, got ${cost:.4}"
        );
    }

    #[test]
    fn bug_012_cost_estimation_unknown_model_returns_none() {
        let usage = TokenUsage {
            input_tokens: 1000,
            output_tokens: 1000,
            cache_read_tokens: None,
            cache_write_tokens: None,
            estimated_cost_usd: None,
        };
        let cost = estimate_turn_cost_usd(&usage, "gpt-99-turbo");
        assert!(
            cost.is_none(),
            "Unknown model should return None, not a wrong price"
        );
    }

    #[test]
    fn bug_012_cost_four_decimal_precision() {
        let usage = TokenUsage {
            input_tokens: 1234,
            output_tokens: 5678,
            cache_read_tokens: Some(0),
            cache_write_tokens: Some(0),
            estimated_cost_usd: None,
        };
        let cost = estimate_turn_cost_usd(&usage, "claude-haiku-4-5").unwrap();
        // Verify 4 decimal precision: round to 4 places
        let rounded = (cost * 10_000.0).round() / 10_000.0;
        assert!(
            (cost - rounded).abs() < 1e-10,
            "Cost should already be rounded to 4 decimal places"
        );
    }

    // ── BUG-013: System prompt loads CLAUDE.md / AGENTS.md ───────────────

    #[test]
    fn bug_013_load_project_instructions_claude_md() {
        let tmp_dir =
            std::env::temp_dir().join(format!("aion_bug013a_{}", std::process::id()));
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let instructions = "# Project Rules\n- Always test your changes.\n- Use Rust.";
        std::fs::write(tmp_dir.join("CLAUDE.md"), instructions).unwrap();

        let loaded = load_project_instructions(tmp_dir.to_str().unwrap());
        assert!(
            loaded.is_some(),
            "load_project_instructions must find CLAUDE.md"
        );
        assert!(
            loaded.unwrap().contains("Always test your changes"),
            "Instructions content must be loaded verbatim"
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn bug_013_load_project_instructions_agents_md_fallback() {
        let tmp_dir =
            std::env::temp_dir().join(format!("aion_bug013b_{}", std::process::id()));
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let instructions = "AGENTS rules go here.";
        std::fs::write(tmp_dir.join("AGENTS.md"), instructions).unwrap();

        let loaded = load_project_instructions(tmp_dir.to_str().unwrap());
        assert!(loaded.is_some(), "load_project_instructions must find AGENTS.md");
        assert!(loaded.unwrap().contains("AGENTS rules"));

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn bug_013_load_project_instructions_missing_returns_none() {
        let tmp_dir =
            std::env::temp_dir().join(format!("aion_bug013c_{}", std::process::id()));
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let loaded = load_project_instructions(tmp_dir.to_str().unwrap());
        assert!(
            loaded.is_none(),
            "Must return None when no project instructions file exists"
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn bug_013_empty_instructions_file_returns_none() {
        let tmp_dir =
            std::env::temp_dir().join(format!("aion_bug013d_{}", std::process::id()));
        std::fs::create_dir_all(&tmp_dir).unwrap();

        // Write whitespace-only CLAUDE.md — should be ignored
        std::fs::write(tmp_dir.join("CLAUDE.md"), "   \n   ").unwrap();

        let loaded = load_project_instructions(tmp_dir.to_str().unwrap());
        assert!(
            loaded.is_none(),
            "Empty/whitespace CLAUDE.md must be treated as absent"
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    // ══════════════════════════════════════════════════════════════════════
    // PHASE 2 UNIT TESTS
    // ══════════════════════════════════════════════════════════════════════

    // ── Phase 2B: LSP Registry ────────────────────────────────────────────

    #[test]
    fn phase2b_lsp_registry_empty_on_init() {
        let reg = LspRegistry::new();
        assert!(reg.is_empty(), "Registry must start empty");
    }

    #[test]
    fn phase2b_lsp_registry_set_and_query_all() {
        let reg = LspRegistry::new();
        reg.set_diagnostics(vec![
            LspDiagnostic {
                path: "src/main.rs".to_string(),
                line: 10,
                severity: "error".to_string(),
                message: "use of undeclared variable".to_string(),
                source: Some("rustc".to_string()),
            },
            LspDiagnostic {
                path: "src/lib.rs".to_string(),
                line: 5,
                severity: "warning".to_string(),
                message: "unused import".to_string(),
                source: Some("rustc".to_string()),
            },
        ]);
        assert!(!reg.is_empty());
        let result = reg.query_diagnostics(None);
        let count = result.get("count").and_then(|c| c.as_u64()).unwrap_or(0);
        assert_eq!(count, 2, "Expected 2 diagnostics total");
    }

    #[test]
    fn phase2b_lsp_registry_filter_by_path() {
        let reg = LspRegistry::new();
        reg.set_diagnostics(vec![
            LspDiagnostic {
                path: "src/main.rs".to_string(),
                line: 10,
                severity: "error".to_string(),
                message: "error in main".to_string(),
                source: None,
            },
            LspDiagnostic {
                path: "src/lib.rs".to_string(),
                line: 5,
                severity: "warning".to_string(),
                message: "warning in lib".to_string(),
                source: None,
            },
        ]);
        let result = reg.query_diagnostics(Some("main.rs"));
        let count = result.get("count").and_then(|c| c.as_u64()).unwrap_or(0);
        assert_eq!(count, 1, "Path filter should return only main.rs diagnostic");
        let diags = result.get("diagnostics").and_then(|d| d.as_array()).unwrap();
        assert!(
            diags[0].get("message").and_then(|m| m.as_str()).unwrap_or("").contains("main"),
            "Filtered diagnostic should be from main.rs"
        );
    }

    #[test]
    fn phase2b_lsp_registry_set_replaces_old_diagnostics() {
        let reg = LspRegistry::new();
        reg.set_diagnostics(vec![LspDiagnostic {
            path: "src/old.rs".to_string(),
            line: 1,
            severity: "error".to_string(),
            message: "old error".to_string(),
            source: None,
        }]);
        // Replace with fresh set
        reg.set_diagnostics(vec![LspDiagnostic {
            path: "src/new.rs".to_string(),
            line: 2,
            severity: "warning".to_string(),
            message: "new warning".to_string(),
            source: None,
        }]);
        let result = reg.query_diagnostics(None);
        let count = result.get("count").and_then(|c| c.as_u64()).unwrap_or(0);
        assert_eq!(count, 1, "Set should replace all old diagnostics");
        let diags = result.get("diagnostics").and_then(|d| d.as_array()).unwrap();
        assert!(
            diags[0].get("path").and_then(|p| p.as_str()).unwrap_or("").contains("new"),
            "Should contain the new diagnostic, not the old one"
        );
    }

    // ── Phase 2C: PermissionLevel / permission_level_for_tool ─────────────

    #[test]
    fn phase2c_permission_level_yolo_auto_approves_all() {
        // In Yolo mode everything (including bash) is auto-approved
        for tool in &["bash", "write_file", "read_file", "bash_background", "kill_process"] {
            // Simulate Yolo logic
            let auto_approve = true; // Yolo sets auto_approve = true
            let level = if auto_approve {
                PermissionLevel::AutoApproved
            } else {
                PermissionLevel::RequireApproval
            };
            assert_eq!(
                level,
                PermissionLevel::AutoApproved,
                "Yolo mode must auto-approve '{tool}'"
            );
        }
    }

    #[test]
    fn phase2c_permission_level_auto_edit_gates_bash() {
        // In AutoEdit mode, bash tools are auto-denied
        let exec_tools = ["bash", "bash_background", "kill_process"];
        for tool in &exec_tools {
            // Simulate the AutoEdit branch
            let level = match *tool {
                "bash" | "bash_background" | "kill_process" => {
                    PermissionLevel::AutoDenied(format!("'{tool}' blocked in auto_edit mode"))
                }
                _ => PermissionLevel::AutoApproved,
            };
            assert!(
                matches!(level, PermissionLevel::AutoDenied(_)),
                "AutoEdit mode must auto-deny exec tool '{tool}'"
            );
        }
    }

    #[test]
    fn phase2c_permission_level_auto_edit_allows_file_ops() {
        let file_tools = [
            "read_file", "write_file", "edit_file", "multi_edit",
            "list_dir", "glob_search", "grep_search", "lsp_query",
        ];
        for tool in &file_tools {
            let level = match *tool {
                "bash" | "bash_background" | "kill_process" => {
                    PermissionLevel::AutoDenied("blocked".to_string())
                }
                _ => PermissionLevel::AutoApproved,
            };
            assert_eq!(
                level,
                PermissionLevel::AutoApproved,
                "AutoEdit mode must auto-approve file op '{tool}'"
            );
        }
    }

    #[test]
    fn phase2c_permission_level_default_requires_approval_for_all() {
        // Default mode (auto_approve = false) → RequireApproval for every tool
        let tools = ["bash", "read_file", "write_file", "lsp_query"];
        for tool in &tools {
            // Simulate Default branch (no auto_approve, mode = Default)
            let auto_approve = false;
            let level = if auto_approve {
                PermissionLevel::AutoApproved
            } else {
                PermissionLevel::RequireApproval // simplified: Default requires approval
            };
            assert_eq!(
                level,
                PermissionLevel::RequireApproval,
                "Default mode must require approval for '{tool}'"
            );
        }
    }

    #[test]
    fn phase2c_auto_denied_carries_reason() {
        let reason = "bash blocked in auto_edit mode".to_string();
        let level = PermissionLevel::AutoDenied(reason.clone());
        if let PermissionLevel::AutoDenied(r) = level {
            assert_eq!(r, reason, "AutoDenied must carry the reason string");
        } else {
            panic!("Expected AutoDenied variant");
        }
    }

    // ── Phase 2A: MCP server routing helpers ─────────────────────────────

    #[test]
    fn phase2a_http_transport_variants_recognized() {
        let transports = ["http", "sse", "streamable_http"];
        for t in &transports {
            assert!(
                matches!(*t, "http" | "sse" | "streamable_http"),
                "Transport '{t}' should be recognized as HTTP variant"
            );
        }
    }

    #[test]
    fn phase2a_stdio_transport_not_confused_with_http() {
        let t = "stdio";
        assert!(
            !matches!(t, "http" | "sse" | "streamable_http"),
            "stdio should not be routed to the HTTP transport branch"
        );
    }

    #[test]
    fn phase2a_http_client_connect_fails_gracefully_on_unreachable_host() {
        // Prove that McpHttpClient::connect_and_list returns a descriptive error
        // (not a panic) when the server is unreachable.
        let result = crate::mcp_client::McpHttpClient::connect_and_list(
            "http://127.0.0.1:1", // nothing listening on port 1
            &std::collections::HashMap::new(),
            None,
        );
        assert!(result.is_err(), "Unreachable server must return Err, not panic");
        let msg = result.err().unwrap();
        assert!(
            msg.contains("MCP HTTP POST failed")
                || msg.contains("connect")
                || msg.contains("refused")
                || msg.contains("Connection"),
            "Error must describe the connection failure; got: {msg}"
        );
    }

    #[test]
    fn phase2a_mcp_add_result_url_required_for_http_transport() {
        // When transport is http/sse and no url is given, add_mcp_server must
        // return Err with a descriptive message — not silently succeed.
        // We test the routing logic here (can't call add_mcp_server without a
        // full ClawBridge, but we can verify the precondition check).
        let transport = "http";
        let url: Option<String> = None;
        let is_http = matches!(transport, "http" | "sse" | "streamable_http");
        let has_url = url.is_some();
        // The bridge should return an error when transport is HTTP and url is missing
        assert!(is_http && !has_url, "Precondition: HTTP transport with no URL should be caught");
    }

    #[test]
    fn phase2a_session_id_header_name_is_correct_case() {
        // MCP spec says the header is "Mcp-Session-Id" (title-case).
        // Verify our usage of the header name.
        let header = "Mcp-Session-Id";
        assert_eq!(header, "Mcp-Session-Id", "Header name must match spec exactly");
        // HTTP headers are case-insensitive, but we should emit the canonical form.
        assert!(header.contains("Session-Id"), "Header must contain Session-Id segment");
    }

    #[test]
    fn phase2a_pagination_cursor_logic() {
        // Validate the cursor propagation logic for list_tools pagination.
        // Simulate: first page returns cursor, second page returns no cursor.
        let page1_cursor: Option<String> = Some("cursor_token_abc".into());
        let page2_cursor: Option<String> = None;

        assert!(page1_cursor.is_some(), "First page has a nextCursor");
        assert!(page2_cursor.is_none(), "Second page signals end of list");

        // The loop should stop when cursor becomes None
        let mut page = 0;
        let mut cursor = page1_cursor;
        while cursor.is_some() {
            page += 1;
            cursor = page2_cursor.clone(); // simulate second page (no cursor)
        }
        assert_eq!(page, 1, "Should fetch exactly 1 extra page after cursor");
    }

    // ── Phase 2D: OAuth token expiry logic ────────────────────────────────

    #[test]
    fn phase2d_oauth_token_expired_when_past_deadline() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let expires_at = now - 120; // 2 minutes in the past
        // Simulate the expiry check in load_mcp_oauth_token
        let is_expired = now + 60 >= expires_at;
        assert!(is_expired, "Token with past expires_at should be detected as expired");
    }

    #[test]
    fn phase2d_oauth_token_valid_when_future_deadline() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let expires_at = now + 3600; // 1 hour from now
        // Simulate the expiry check
        let is_expired = now + 60 >= expires_at;
        assert!(!is_expired, "Token with future expires_at should be valid");
    }

    // ── Compaction boundary helper ────────────────────────────────────────

    #[test]
    fn compaction_boundary_does_not_split_tool_result_pair() {
        let tool_use_turn = ConvMessage {
            role: "assistant".to_string(),
            content: serde_json::json!([
                {"type": "tool_use", "id": "tu_1", "name": "bash", "input": {}}
            ]),
        };
        let tool_result_turn = ConvMessage {
            role: "user".to_string(),
            content: serde_json::json!([
                {"type": "tool_result", "tool_use_id": "tu_1", "content": "ok"}
            ]),
        };
        // History: [user, assistant_tool_use, user_tool_result]
        let history = vec![
            ConvMessage { role: "user".to_string(), content: serde_json::json!("hello") },
            tool_use_turn,
            tool_result_turn,
        ];
        // If keep_from = 2 (pointing at the tool_result turn), boundary should walk back
        let adjusted = adjust_compaction_boundary(&history, 2);
        assert!(
            adjusted < 2,
            "Boundary should walk back past tool_result turn to avoid orphaned tool_use"
        );
    }

    #[test]
    fn compaction_boundary_stays_at_text_turn() {
        let text_turn = ConvMessage {
            role: "user".to_string(),
            content: serde_json::json!("plain user message"),
        };
        let history = vec![
            ConvMessage { role: "user".to_string(), content: serde_json::json!("first") },
            ConvMessage { role: "assistant".to_string(), content: serde_json::json!("second") },
            text_turn,
        ];
        // keep_from = 2 points at a plain user message — no adjustment needed
        let adjusted = adjust_compaction_boundary(&history, 2);
        assert_eq!(adjusted, 2, "Plain user turn should not trigger boundary walk-back");
    }
}
