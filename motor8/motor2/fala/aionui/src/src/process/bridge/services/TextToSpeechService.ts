/**
 * @license
 * Copyright 2025 AionUi (aionui.com)
 * SPDX-License-Identifier: Apache-2.0
 */

import { mainError, mainLog, mainWarn } from '@process/utils/mainLogger';
import { ProcessConfig } from '@process/utils/initStorage';

const TTS_LOG_TAG = '[TextToSpeech]';
const DEFAULT_OPENAI_BASE_URL = 'https://api.openai.com/v1';
const DEFAULT_TTS_MODEL = 'tts-1';
const DEFAULT_TTS_VOICE = 'alloy';
const MAX_TTS_TEXT_LENGTH = 4096;

const normalizeBaseUrl = (baseUrl: string | undefined, fallback: string): string => {
  const trimmed = baseUrl?.trim();
  return trimmed && trimmed.length > 0 ? trimmed.replace(/\/+$/, '') : fallback;
};

const buildTTSUrl = (baseUrl?: string): string => {
  const normalized = normalizeBaseUrl(baseUrl, DEFAULT_OPENAI_BASE_URL);
  return `${normalized}/audio/speech`;
};

type TTSRequest = {
  text: string;
  voice?: string;
  model?: string;
};

type ResolvedConfig = {
  apiKey: string;
  baseUrl?: string;
  isReplitProxy: boolean;
};

type ChatCompletionAudioResponse = {
  choices?: Array<{
    message?: {
      audio?: {
        data?: string;
      };
    };
  }>;
  error?: { message?: string };
};

export class TextToSpeechService {
  static async synthesize(request: TTSRequest): Promise<Buffer> {
    const text = request.text.slice(0, MAX_TTS_TEXT_LENGTH).trim();
    if (!text) {
      throw new Error('TTS_EMPTY_TEXT');
    }

    mainLog(TTS_LOG_TAG, 'TTS synthesis requested', { textLength: text.length });

    const config = await this.resolveApiConfig();
    const voice = request.voice || DEFAULT_TTS_VOICE;

    if (config.isReplitProxy) {
      return this.synthesizeViaProxy(config.apiKey, config.baseUrl!, text, voice);
    }

    return this.synthesizeViaSpeechApi(config.apiKey, config.baseUrl, text, voice, request.model);
  }

  /**
   * Synthesize via OpenAI speech API (direct / user-configured key).
   */
  private static async synthesizeViaSpeechApi(
    apiKey: string,
    baseUrl: string | undefined,
    text: string,
    voice: string,
    modelOverride?: string
  ): Promise<Buffer> {
    const model = modelOverride || DEFAULT_TTS_MODEL;
    const response = await fetch(buildTTSUrl(baseUrl), {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${apiKey}`,
        'Content-Type': 'application/json',
      },
      body: JSON.stringify({ model, input: text, voice }),
    });

    if (!response.ok) {
      let errorMsg = `${response.status} ${response.statusText}`;
      try {
        const payload = (await response.json()) as { error?: { message?: string } };
        errorMsg = payload.error?.message || errorMsg;
      } catch {
        // ignore json parse failure
      }
      mainError(TTS_LOG_TAG, 'TTS speech API request failed', { status: response.status, errorMsg });
      throw new Error(`TTS_REQUEST_FAILED:${errorMsg}`);
    }

    const arrayBuffer = await response.arrayBuffer();
    mainLog(TTS_LOG_TAG, 'TTS synthesis completed via speech API', { bytes: arrayBuffer.byteLength });
    return Buffer.from(arrayBuffer);
  }

  /**
   * Synthesize via chat completions with audio output (Replit AI proxy path).
   * The proxy supports gpt-audio-mini with audio modality output.
   */
  private static async synthesizeViaProxy(
    apiKey: string,
    baseUrl: string,
    text: string,
    voice: string
  ): Promise<Buffer> {
    const chatUrl = `${normalizeBaseUrl(baseUrl, DEFAULT_OPENAI_BASE_URL)}/chat/completions`;
    mainLog(TTS_LOG_TAG, 'Using chat-completions audio output for TTS (Replit proxy)');

    const response = await fetch(chatUrl, {
      method: 'POST',
      headers: {
        Authorization: `Bearer ${apiKey}`,
        'Content-Type': 'application/json',
      },
      body: JSON.stringify({
        model: 'gpt-audio-mini',
        messages: [{ role: 'user', content: text }],
        modalities: ['text', 'audio'],
        audio: { voice, format: 'mp3' },
      }),
    });

    if (!response.ok) {
      let errorMsg = `${response.status} ${response.statusText}`;
      try {
        const payload = (await response.json()) as ChatCompletionAudioResponse;
        errorMsg = payload.error?.message || errorMsg;
      } catch {
        // ignore json parse failure
      }
      mainError(TTS_LOG_TAG, 'TTS proxy request failed', { status: response.status, errorMsg });
      throw new Error(`TTS_REQUEST_FAILED:${errorMsg}`);
    }

    const json = (await response.json()) as ChatCompletionAudioResponse;
    const audioData = json.choices?.[0]?.message?.audio?.data;
    if (!audioData) {
      mainError(TTS_LOG_TAG, 'TTS proxy returned no audio data');
      throw new Error('TTS_REQUEST_FAILED:No audio data in proxy response');
    }

    const buffer = Buffer.from(audioData, 'base64');
    mainLog(TTS_LOG_TAG, 'TTS synthesis completed via proxy', { bytes: buffer.byteLength });
    return buffer;
  }

  private static async resolveApiConfig(): Promise<ResolvedConfig> {
    // 1. Try user-configured STT OpenAI key (reuse for TTS)
    try {
      const sttConfig = await ProcessConfig.get('tools.speechToText');
      if (sttConfig?.enabled && sttConfig?.provider === 'openai' && sttConfig?.openai?.apiKey?.trim()) {
        return {
          apiKey: sttConfig.openai.apiKey.trim(),
          baseUrl: sttConfig.openai.baseUrl,
          isReplitProxy: false,
        };
      }
    } catch {
      mainWarn(TTS_LOG_TAG, 'Could not read STT config, falling back to env vars');
    }

    // 2. Fall back to Replit AI Integration env vars
    const envApiKey = process.env.AI_INTEGRATIONS_OPENAI_API_KEY?.trim();
    const envBaseUrl = process.env.AI_INTEGRATIONS_OPENAI_BASE_URL?.trim();

    if (envApiKey) {
      return { apiKey: envApiKey, baseUrl: envBaseUrl, isReplitProxy: true };
    }

    throw new Error('TTS_NOT_CONFIGURED: No OpenAI API key found');
  }
}
