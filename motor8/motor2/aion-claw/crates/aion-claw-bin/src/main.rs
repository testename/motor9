//! aion-claw — The open-source brain for AionUI.
//!
//! Replaces `aionrs` (closed-source iOfficeAI motor) with claw-code's
//! cognitive engine (open-source, Claude Code DNA).
//!
//! ## Wire protocol
//!
//! The binary communicates with AionUI via the aionrs JSON Stream Protocol:
//! - stdin:  AionrsCommand JSON lines (commands from AionUI)
//! - stdout: AionrsEvent  JSON lines (events to AionUI)
//! - stderr: diagnostic logs (never parsed by AionUI)
//!
//! ## Startup
//!
//! ```bash
//! aion-claw --json-stream --provider anthropic --model claude-opus-4-6 [options]
//! ```
//!
//! See args.rs for the full set of supported flags.

mod args;
mod bridge;
mod mcp_client;
mod protocol;
mod provider;
mod server;
mod session_manager;
mod worker_manager;

use anyhow::Result;
use args::parse_args;
use bridge::ClawBridge;
use provider::resolve_provider;
use session_manager::{ensure_sessions_dir, SessionSpec};

fn main() -> Result<()> {
    // Suppress noisy crate logs unless RUST_LOG is set
    if std::env::var("RUST_LOG").is_err() {
        std::env::set_var("RUST_LOG", "warn");
    }

    // Parse CLI args — exits early for --version and --config-path
    let Some(args) = parse_args().map_err(|e| anyhow::anyhow!(e))? else {
        return Ok(());
    };

    // Resolve provider from args + env
    let provider = resolve_provider(&args)?;

    // Ensure sessions directory exists
    let _ = ensure_sessions_dir();

    // Determine session spec
    let workspace = std::env::current_dir()
        .unwrap_or_else(|_| std::path::PathBuf::from("."))
        .to_string_lossy()
        .to_string();

    let session = if let Some(resume_id) = &args.resume {
        SessionSpec::resume(resume_id.clone(), &workspace)
    } else if let Some(session_id) = &args.session_id {
        SessionSpec::with_id(session_id.clone(), &workspace)
    } else {
        SessionSpec::new(&workspace)
    };

    // Build bridge (claw-code ↔ aionrs protocol adapter)
    let bridge = ClawBridge::new(&args, provider, session);

    // Run the JSON stream server loop (blocks until stdin closes)
    server::run_server(bridge)?;

    Ok(())
}
