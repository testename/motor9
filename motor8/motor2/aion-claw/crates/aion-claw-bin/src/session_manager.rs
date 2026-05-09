//! Session lifecycle management.
//!
//! Handles: new session creation, session resumption, session forking.
//! Sessions are stored in the aion-claw config directory as JSONL files.

use crate::args::resolve_config_path;
use anyhow::Result;
use std::path::PathBuf;

/// Resolved session state before starting the conversation loop.
#[derive(Debug, Clone)]
pub struct SessionSpec {
    /// Unique session identifier (UUID v4)
    pub session_id: String,
    /// Path to the session file (for persistence)
    pub session_path: PathBuf,
    /// Whether this is a resumed session
    pub is_resumed: bool,
    /// Optional pre-injected history text (from init_history command)
    #[allow(dead_code)]
    pub history_text: Option<String>,
    /// Working directory for this session
    pub workspace: String,
}

impl SessionSpec {
    /// Create a new session spec with a fresh session ID.
    pub fn new(workspace: impl Into<String>) -> Self {
        let session_id = uuid::Uuid::new_v4().to_string();
        let session_path = resolve_session_path(&session_id);
        Self {
            session_id,
            session_path,
            is_resumed: false,
            history_text: None,
            workspace: workspace.into(),
        }
    }

    /// Create a session spec for resuming an existing session.
    pub fn resume(session_id: impl Into<String>, workspace: impl Into<String>) -> Self {
        let session_id = session_id.into();
        let session_path = resolve_session_path(&session_id);
        Self {
            session_id,
            session_path,
            is_resumed: true,
            history_text: None,
            workspace: workspace.into(),
        }
    }

    /// Create a session spec with a pre-defined session ID (no resume).
    pub fn with_id(session_id: impl Into<String>, workspace: impl Into<String>) -> Self {
        let session_id = session_id.into();
        let session_path = resolve_session_path(&session_id);
        Self {
            session_id,
            session_path,
            is_resumed: false,
            history_text: None,
            workspace: workspace.into(),
        }
    }
}

/// Resolve the path to a session file given a session ID.
fn resolve_session_path(session_id: &str) -> PathBuf {
    let config_path = resolve_config_path();
    let config_dir = PathBuf::from(config_path)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    config_dir.join("sessions").join(format!("{session_id}.jsonl"))
}

/// Ensure the sessions directory exists.
pub fn ensure_sessions_dir() -> Result<()> {
    let config_path = resolve_config_path();
    let config_dir = PathBuf::from(config_path)
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let sessions_dir = config_dir.join("sessions");
    std::fs::create_dir_all(&sessions_dir)?;
    Ok(())
}
