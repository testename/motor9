#!/bin/bash
# AionUI start script - motor2/fala/aionui
# Uses aion-claw motor (bundled-aion-claw) instead of original aionrs

AIONUI_DIR="/home/runner/workspace/motor2/fala/aionui"
cd "$AIONUI_DIR"

# Add bin to PATH so aionrs JS fallback works if aion-claw not found
export PATH="$AIONUI_DIR/bin:$PATH"

echo "[start-dev] Starting AionUI (motor: aion-claw)..."
echo "[start-dev] Dir: $AIONUI_DIR"
echo "[start-dev] Server: dist-server/server.mjs"
echo "[start-dev] Renderer: out/renderer/index.html"

ALLOW_REMOTE=true PORT="${PORT:-3000}" NODE_ENV=production bun dist-server/server.mjs
