/**
 * @license
 * Copyright 2025 AionUi (aionui.com)
 * SPDX-License-Identifier: Apache-2.0
 */

import { existsSync } from 'node:fs';
import { join } from 'node:path';
import { execSync } from 'node:child_process';

/**
 * Returns the binary name for aion-claw on the current platform.
 */
function getAionClawBinaryName(): string {
  return process.platform === 'win32' ? 'aion-claw.exe' : 'aion-claw';
}

/**
 * Legacy: binary name for aionrs (closed-source fallback).
 */
function getAionrsBinaryName(): string {
  return process.platform === 'win32' ? 'aionrs.exe' : 'aionrs';
}

/**
 * Resolve the aionrs-compatible binary path.
 *
 * Search order (most-preferred first):
 *  1. aion-claw bundled with app  (open-source engine — preferred)
 *  2. aion-claw on system PATH
 *  3. aionrs bundled with app     (closed-source fallback)
 *  4. aionrs on system PATH
 */
export function resolveAionrsBinary(): string | null {
  const resourcesPath = (process as NodeJS.Process & { resourcesPath?: string }).resourcesPath;
  const runtimeKey = `${process.platform}-${process.arch}`;

  // 1. aion-claw bundled (production)
  if (resourcesPath) {
    const bundledClaw = join(resourcesPath, 'bundled-aion-claw', runtimeKey, getAionClawBinaryName());
    if (existsSync(bundledClaw)) return bundledClaw;
  }

  // 2. aion-claw on PATH
  try {
    const cmd = process.platform === 'win32' ? 'where aion-claw' : 'which aion-claw';
    const result = execSync(cmd, { encoding: 'utf-8', timeout: 5000 }).trim();
    if (result && existsSync(result)) return result;
  } catch {
    // not found in PATH
  }

  // 3. aionrs bundled (closed-source fallback)
  if (resourcesPath) {
    const bundledAionrs = join(resourcesPath, 'bundled-aionrs', runtimeKey, getAionrsBinaryName());
    if (existsSync(bundledAionrs)) return bundledAionrs;
  }

  // 4. aionrs on PATH
  try {
    const cmd = process.platform === 'win32' ? 'where aionrs' : 'which aionrs';
    const result = execSync(cmd, { encoding: 'utf-8', timeout: 5000 }).trim();
    if (result && existsSync(result)) return result;
  } catch {
    // not found in PATH
  }

  return null;
}

export function isAionrsAvailable(): boolean {
  return resolveAionrsBinary() !== null;
}

/**
 * Detect which binary is available and return info for the settings UI.
 */
export function detectAionrs(): {
  available: boolean;
  version?: string;
  path?: string;
  engine?: 'aion-claw' | 'aionrs';
} {
  const binaryPath = resolveAionrsBinary();
  if (!binaryPath) return { available: false };

  const engine = binaryPath.includes('aion-claw') ? 'aion-claw' : 'aionrs';

  try {
    const version = execSync(`"${binaryPath}" --version`, {
      encoding: 'utf-8',
      timeout: 5000,
    }).trim();
    return { available: true, version, path: binaryPath, engine };
  } catch {
    return { available: true, path: binaryPath, engine };
  }
}
