# aion-claw brain

This directory contains the cognitive engine extracted from
[claw-code](https://github.com/anthropics/claude-code) (open-source, Claude Code DNA).

It replaces `aionrs`, the closed-source motor previously shipped with AionUI.

## Crate layout

| Crate | Role |
|-------|------|
| `crates/api` | Anthropic / OpenAI-compat HTTP clients, auth, streaming |
| `crates/runtime` | Conversation loop, session persistence, permissions, MCP plumbing |
| `crates/tools` | Built-in tool registry (`bash`, `read_file`, `write_file`, `glob_search`, …) |
| `crates/commands` | Higher-level CLI command building blocks |
| `crates/plugins` | Plugin lifecycle and discovery |
| `crates/telemetry` | Tracing / metrics |
| `crates/rusty-claude-cli` | Reference implementation (full CLI) |

## How aion-claw uses the brain

`aion-claw` (in `../crates/aion-claw-bin/`) depends on `tools` for the
`GlobalToolRegistry` and `mvp_tool_specs`, and uses the Anthropic API directly
via `reqwest::blocking` for Phase 1.

Phase 2 will migrate to `runtime::ConversationRuntime` once the async→sync
bridge in claw-code's `api::ProviderClient` is stabilized.

## Keeping it up to date

The brain crates are a snapshot of the claw-code repository. To update:

```bash
# In the workspace root
git -C ../claw-code pull
rsync -av --delete ../claw-code/rust/crates/ brain/crates/
```

Or re-run the project setup to re-clone and re-copy.
