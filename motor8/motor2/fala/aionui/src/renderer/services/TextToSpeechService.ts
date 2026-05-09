/**
 * @license
 * Copyright 2025 AionUi (aionui.com)
 * SPDX-License-Identifier: Apache-2.0
 */

export type TTSVoice = 'alloy' | 'echo' | 'fable' | 'onyx' | 'nova' | 'shimmer';

export type TTSRequest = {
  text: string;
  voice?: TTSVoice;
};

export type TTSError =
  | 'network'
  | 'not-configured'
  | 'request-failed'
  | 'empty-text'
  | 'aborted'
  | 'unknown';

const parseTTSError = (error: unknown): TTSError => {
  if (error instanceof Error) {
    if (error.name === 'AbortError') return 'aborted';
    const msg = error.message;
    if (msg.includes('TTS_NOT_CONFIGURED')) return 'not-configured';
    if (msg.includes('TTS_EMPTY_TEXT')) return 'empty-text';
    if (msg.includes('TTS_REQUEST_FAILED')) return 'request-failed';
    if (msg.includes('network') || msg.includes('fetch')) return 'network';
  }
  return 'unknown';
};

/**
 * Calls the server-side /api/tts endpoint and returns an ArrayBuffer of audio/mpeg.
 * The caller is responsible for playing the audio.
 */
export async function synthesizeSpeech(
  request: TTSRequest,
  signal?: AbortSignal
): Promise<ArrayBuffer> {
  const text = request.text.trim();
  if (!text) {
    throw Object.assign(new Error('TTS_EMPTY_TEXT'), { ttsErrorCode: 'empty-text' as TTSError });
  }

  try {
    const response = await fetch('/api/tts', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      credentials: 'include',
      body: JSON.stringify({ text, voice: request.voice }),
      signal,
    });

    if (!response.ok) {
      let msg = `${response.status} ${response.statusText}`;
      try {
        const payload = (await response.json()) as { msg?: string };
        msg = payload.msg || msg;
      } catch {
        // ignore
      }
      throw Object.assign(new Error(`TTS_REQUEST_FAILED:${msg}`), {
        ttsErrorCode: 'request-failed' as TTSError,
      });
    }

    return await response.arrayBuffer();
  } catch (error) {
    if (error instanceof Error && (error as Error & { ttsErrorCode?: string }).ttsErrorCode) {
      throw error;
    }
    const code = parseTTSError(error);
    throw Object.assign(error instanceof Error ? error : new Error(String(error)), {
      ttsErrorCode: code,
    });
  }
}
