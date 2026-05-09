#!/bin/bash
AIONUI_DIR="/home/runner/workspace/motor8/motor2/fala/aionui"
cd "$AIONUI_DIR"
export PATH="$AIONUI_DIR/bin:$PATH"
echo "[start-dev] Starting AionUI (motor: aion-claw)..."
echo "[start-dev] Dir: $AIONUI_DIR"
ALLOW_REMOTE=true PORT="${PORT:-3000}" NODE_ENV=production bun dist-server/server.mjs
