//! JSON Stream Server — the core of the AionUI ↔ aion-claw integration.
//!
//! Reads AionrsCommand JSON lines from stdin, processes them, and writes
//! AionrsEvent JSON lines to stdout.
//!
//! ## Threading model
//!
//! The server runs on a single stdin-reading thread.  When a `message` command
//! arrives, a new OS thread is spawned for the turn.  The bridge is wrapped in
//! `Arc<Mutex<ClawBridge>>` and held for the entire turn duration.
//!
//! ## Approval / stop without deadlock
//!
//! `tool_approvals` and `stop_flag` are extracted from the bridge *before* it
//! is wrapped in `Arc<Mutex<>>`.  This lets the main thread handle
//! `tool_approve`, `tool_deny`, and `stop` commands by writing directly into
//! those shared objects — no bridge lock required, so there is no deadlock
//! while a turn is blocking inside `run_turn_with_sink`.

use crate::bridge::{ClawBridge, McpServerSpec, ToolApproval};
use crate::protocol::{AionrsCommand, AionrsEvent, ErrorInfo};
use anyhow::Result;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Emit a single event to stdout as a JSON line.
pub fn emit(stdout: &Arc<Mutex<std::io::Stdout>>, event: &AionrsEvent) {
    let json = serde_json::to_string(event).unwrap_or_else(|e| {
        format!(r#"{{"type":"error","msg_id":null,"error":{{"code":"serialize_error","message":"{e}","retryable":false}}}}"#)
    });
    let mut out = stdout.lock().unwrap();
    let _ = writeln!(out, "{json}");
    let _ = out.flush();
}

/// Main server loop.
///
/// 1. Emits `ready` with session_id and capabilities.
/// 2. Reads commands from stdin line by line.
/// 3. Dispatches commands; `message` runs in a background thread.
pub fn run_server(bridge: ClawBridge) -> Result<()> {
    let stdout = Arc::new(Mutex::new(std::io::stdout()));

    // Extract shared state BEFORE wrapping bridge — avoids deadlock on
    // approve/deny while a turn holds the bridge lock.
    let stop_flag = bridge.stop_flag.clone();
    let tool_approvals: Arc<Mutex<HashMap<String, ToolApproval>>> =
        bridge.tool_approvals.clone();

    let bridge = Arc::new(Mutex::new(bridge));

    // Emit ready event
    {
        let b = bridge.lock().unwrap();
        emit(
            &stdout,
            &AionrsEvent::Ready {
                version: env!("CARGO_PKG_VERSION").to_string(),
                session_id: Some(b.session_id().to_string()),
                capabilities: b.capabilities(),
            },
        );
    }

    // Flag: is a turn currently running?
    let turn_running = Arc::new(AtomicBool::new(false));

    let stdin = std::io::stdin();
    let reader = BufReader::new(stdin.lock());

    for line_result in reader.lines() {
        let line = match line_result {
            Ok(l) => l,
            Err(_) => break,
        };

        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let command: AionrsCommand = match serde_json::from_str(trimmed) {
            Ok(cmd) => cmd,
            Err(e) => {
                emit(
                    &stdout,
                    &AionrsEvent::Error {
                        msg_id: None,
                        error: ErrorInfo {
                            code: "parse_error".to_string(),
                            message: format!("Failed to parse command: {e}"),
                            retryable: false,
                        },
                    },
                );
                continue;
            }
        };

        handle_command(
            command,
            &bridge,
            &stdout,
            &stop_flag,
            &tool_approvals,
            &turn_running,
        );
    }

    Ok(())
}

fn handle_command(
    command: AionrsCommand,
    bridge: &Arc<Mutex<ClawBridge>>,
    stdout: &Arc<Mutex<std::io::Stdout>>,
    stop_flag: &Arc<AtomicBool>,
    tool_approvals: &Arc<Mutex<HashMap<String, ToolApproval>>>,
    turn_running: &Arc<AtomicBool>,
) {
    match command {
        AionrsCommand::Ping => {
            emit(stdout, &AionrsEvent::Pong);
        }

        AionrsCommand::Stop => {
            // Write directly into the atomic — no bridge lock needed
            stop_flag.store(true, Ordering::SeqCst);
        }

        // ── Approval commands (no bridge lock needed — avoids deadlock) ──

        AionrsCommand::ToolApprove { call_id, scope } => {
            let approval = ToolApproval::Approved(scope);
            tool_approvals.lock().unwrap().insert(call_id, approval);
        }

        AionrsCommand::ToolDeny { call_id, reason } => {
            let approval = ToolApproval::Denied(reason.unwrap_or_default());
            tool_approvals.lock().unwrap().insert(call_id, approval);
        }

        // ── Config commands ───────────────────────────────────────────────

        AionrsCommand::SetMode { mode } => {
            let mut b = bridge.lock().unwrap();
            b.set_mode(mode);
            let caps = b.capabilities();
            drop(b);
            emit(stdout, &AionrsEvent::ConfigChanged { capabilities: caps });
        }

        AionrsCommand::SetConfig {
            model,
            thinking,
            thinking_budget,
            effort,
        } => {
            let mut b = bridge.lock().unwrap();
            if let Some(m) = model {
                b.set_model(m);
            }
            if let Some(t) = thinking {
                b.set_thinking(t, thinking_budget);
            }
            if let Some(e) = effort {
                b.set_effort(e);
            }
            let caps = b.capabilities();
            drop(b);
            emit(stdout, &AionrsEvent::ConfigChanged { capabilities: caps });
        }

        AionrsCommand::InitHistory { text } => {
            bridge.lock().unwrap().inject_history(text);
        }

        // ── MCP server registration ───────────────────────────────────────

        AionrsCommand::AddMcpServer {
            name,
            transport,
            command,
            args,
            env,
            url,
            headers,
            oauth_config,
        } => {
            let spec = McpServerSpec {
                name: name.clone(),
                transport,
                command,
                args: args.unwrap_or_default(),
                env: env.unwrap_or_default(),
                url,
                headers: headers.unwrap_or_default(),
                oauth_config,
            };

            let result = bridge.lock().unwrap().add_mcp_server(spec);

            match result {
                Ok(add_result) => {
                    // BUG-010: surface each non-fatal warning as an Info event
                    // so the UI can display them — no more silent stderr drops.
                    for warning in &add_result.warnings {
                        emit(
                            stdout,
                            &AionrsEvent::Info {
                                msg_id: "mcp_warning".to_string(),
                                message: warning.clone(),
                            },
                        );
                    }
                    // FASE 2D: when OAuth is required emit OAuthRequired instead of
                    // McpReady — tools are not registered until the token is received.
                    if let Some((auth_url, state)) = add_result.oauth_required {
                        emit(
                            stdout,
                            &AionrsEvent::OAuthRequired {
                                server_name: name,
                                auth_url,
                                state,
                            },
                        );
                    } else {
                        emit(
                            stdout,
                            &AionrsEvent::McpReady {
                                name,
                                tools: add_result.tool_names,
                            },
                        );
                    }
                }
                Err(e) => {
                    emit(
                        stdout,
                        &AionrsEvent::Error {
                            msg_id: None,
                            error: ErrorInfo {
                                code: "mcp_error".to_string(),
                                message: e,
                                retryable: false,
                            },
                        },
                    );
                }
            }
        }

        // ── FASE 2D: OAuth PKCE callback ──────────────────────────────────
        // The UI sends this after the user completes the browser OAuth flow.
        // We validate the state nonce, save the token, retry the MCP connection,
        // and emit McpReady with the registered tool names.

        AionrsCommand::McpOAuthCallback {
            server_name,
            access_token,
            refresh_token,
            expires_at,
            state,
        } => {
            let result = bridge.lock().unwrap().handle_mcp_oauth_callback(
                &server_name,
                access_token,
                refresh_token,
                expires_at,
                state,
            );
            match result {
                Ok(add_result) => {
                    for warning in &add_result.warnings {
                        emit(
                            stdout,
                            &AionrsEvent::Info {
                                msg_id: "mcp_warning".to_string(),
                                message: warning.clone(),
                            },
                        );
                    }
                    emit(
                        stdout,
                        &AionrsEvent::McpReady {
                            name: server_name,
                            tools: add_result.tool_names,
                        },
                    );
                }
                Err(e) => {
                    emit(
                        stdout,
                        &AionrsEvent::Error {
                            msg_id: None,
                            error: ErrorInfo {
                                code: "mcp_oauth_error".to_string(),
                                message: e,
                                retryable: false,
                            },
                        },
                    );
                }
            }
        }

        // ── Phase 3A: Plan mode approval ──────────────────────────────────

        AionrsCommand::ApprovePlan { msg_id: _ } => {
            // Switch to Default mode so the next message executes the plan
            let mut b = bridge.lock().unwrap();
            b.set_mode(crate::protocol::AgentMode::Default);
            let caps = b.capabilities();
            drop(b);
            emit(stdout, &AionrsEvent::ConfigChanged { capabilities: caps });
            emit(
                stdout,
                &AionrsEvent::Info {
                    msg_id: "plan_approved".to_string(),
                    message: "Plan approved. Send the same request again to execute it.".to_string(),
                },
            );
        }

        AionrsCommand::RejectPlan { msg_id: _, feedback } => {
            // Stay in Plan mode; emit info so the UI can prompt the user to revise
            let msg = feedback
                .map(|f| format!("Plan rejected: {f}. Send a revised request."))
                .unwrap_or_else(|| "Plan rejected. Send a revised request.".to_string());
            emit(
                stdout,
                &AionrsEvent::Info {
                    msg_id: "plan_rejected".to_string(),
                    message: msg,
                },
            );
        }

        // ── Conversation turn ─────────────────────────────────────────────

        AionrsCommand::Message { msg_id, content, files } => {
            if turn_running
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
            {
                emit(
                    stdout,
                    &AionrsEvent::Info {
                        msg_id: msg_id.clone(),
                        message: "A turn is already in progress. Please wait.".to_string(),
                    },
                );
                return;
            }

            let bridge_clone = bridge.clone();
            let stdout_clone = stdout.clone();
            let turn_running_clone = turn_running.clone();

            std::thread::spawn(move || {
                run_turn(
                    &bridge_clone,
                    &stdout_clone,
                    msg_id,
                    content,
                    files.unwrap_or_default(),
                );
                turn_running_clone.store(false, Ordering::SeqCst);
            });
        }
    }
}

/// Execute a single conversation turn in the calling thread.
///
/// The bridge lock is held for the full duration of the turn.
/// `tool_approve` / `tool_deny` / `stop` commands bypass the lock via the
/// separately extracted `tool_approvals` and `stop_flag` Arcs.
fn run_turn(
    bridge: &Arc<Mutex<ClawBridge>>,
    stdout: &Arc<Mutex<std::io::Stdout>>,
    msg_id: String,
    content: String,
    files: Vec<String>,
) {
    emit(stdout, &AionrsEvent::StreamStart { msg_id: msg_id.clone() });

    // The sink closure emits events immediately — this is where real-time
    // streaming text_delta events flow.
    let stdout_for_sink = stdout.clone();
    {
        let mut b = bridge.lock().unwrap();
        b.run_turn_with_sink(&content, &files, &msg_id, |event| {
            emit(&stdout_for_sink, &event);
        });
    }
}
