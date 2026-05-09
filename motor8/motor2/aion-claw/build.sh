#!/usr/bin/env bash
# aion-claw build script
# Builds the release binary and installs it into AionUI's resources structure.
#
# Usage:
#   ./build.sh                     → build + install to ../AionUi/resources/bundled-aion-claw/<platform>-<arch>/
#   ./build.sh --check             → cargo check only (fast)
#   ./build.sh --no-install        → build only, skip install
#   CARGO_PROFILE=dev ./build.sh   → debug build

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CARGO_PROFILE="${CARGO_PROFILE:-release}"

# ── Platform detection ────────────────────────────────────────────────────────

case "$(uname -s)" in
  Linux*)   PLATFORM="linux" ;;
  Darwin*)  PLATFORM="darwin" ;;
  MINGW*|MSYS*|CYGWIN*) PLATFORM="win32" ;;
  *)        PLATFORM="linux" ;;
esac

case "$(uname -m)" in
  x86_64|amd64) ARCH="x64" ;;
  aarch64|arm64) ARCH="arm64" ;;
  *)            ARCH="x64" ;;
esac

RUNTIME_KEY="${PLATFORM}-${ARCH}"
BINARY_NAME="aion-claw"
[[ "$PLATFORM" == "win32" ]] && BINARY_NAME="aion-claw.exe"

echo "==> Building aion-claw [${CARGO_PROFILE}] for ${RUNTIME_KEY}"

# ── Build ─────────────────────────────────────────────────────────────────────

if [[ "${1:-}" == "--check" ]]; then
  cargo check
  echo "==> Check passed!"
  exit 0
fi

if [[ "$CARGO_PROFILE" == "release" ]]; then
  cargo build --release
  BINARY_PATH="${SCRIPT_DIR}/target/release/${BINARY_NAME}"
else
  cargo build
  BINARY_PATH="${SCRIPT_DIR}/target/debug/${BINARY_NAME}"
fi

echo "==> Built: ${BINARY_PATH} ($(du -sh "$BINARY_PATH" | cut -f1))"

# ── Smoke test ────────────────────────────────────────────────────────────────

VERSION=$("${BINARY_PATH}" --version)
echo "==> Smoke test: ${VERSION} ✓"

# ── Install to AionUI resources ───────────────────────────────────────────────

if [[ "${1:-}" == "--no-install" ]]; then
  echo "==> Skipping install (--no-install)"
  exit 0
fi

AIONUI_DIR="${SCRIPT_DIR}/../AionUi"
if [[ ! -d "$AIONUI_DIR" ]]; then
  echo "WARN: AionUI directory not found at ${AIONUI_DIR}, skipping install"
  exit 0
fi

DEST="${AIONUI_DIR}/resources/bundled-aion-claw/${RUNTIME_KEY}"
mkdir -p "$DEST"
cp "$BINARY_PATH" "${DEST}/${BINARY_NAME}"
echo "==> Installed to: ${DEST}/${BINARY_NAME}"

echo ""
echo "  Done! aion-claw ${VERSION} is ready."
echo "  Update AionUI's binaryResolver.ts to use 'aion-claw' instead of 'aionrs'."
