/**
 * @license
 * Copyright 2025 AionUi (aionui.com)
 * SPDX-License-Identifier: Apache-2.0
 */

import { useCallback, useEffect, useRef, useState } from 'react';
import { synthesizeSpeech, type TTSVoice } from '@/renderer/services/TextToSpeechService';

export type TTSStatus = 'idle' | 'loading' | 'playing' | 'error';

type UseTTSOptions = {
  voice?: TTSVoice;
  /** Max characters to speak; longer text is truncated. Default: 1500 */
  maxLength?: number;
};

/**
 * useTTS — Text-to-speech hook.
 *
 * Usage:
 *   const tts = useTTS();
 *   tts.speak("Hello world");   // fetches audio and plays it
 *   tts.cancel();               // stops playback immediately
 */
export const useTTS = (options: UseTTSOptions = {}) => {
  const { voice, maxLength = 1500 } = options;
  const [status, setStatus] = useState<TTSStatus>('idle');
  const audioRef = useRef<HTMLAudioElement | null>(null);
  const abortControllerRef = useRef<AbortController | null>(null);
  const objectUrlRef = useRef<string | null>(null);

  const revokeObjectUrl = () => {
    if (objectUrlRef.current) {
      URL.revokeObjectURL(objectUrlRef.current);
      objectUrlRef.current = null;
    }
  };

  const cancelAudio = useCallback(() => {
    // Abort any in-flight fetch
    if (abortControllerRef.current) {
      abortControllerRef.current.abort();
      abortControllerRef.current = null;
    }
    // Stop playing audio
    const audio = audioRef.current;
    if (audio) {
      audio.pause();
      audio.src = '';
      audioRef.current = null;
    }
    revokeObjectUrl();
    setStatus('idle');
  }, []);

  const speak = useCallback(
    async (rawText: string) => {
      const text = rawText.trim().slice(0, maxLength);
      if (!text) return;

      // Cancel any previous speech before starting a new one
      cancelAudio();

      const controller = new AbortController();
      abortControllerRef.current = controller;
      setStatus('loading');

      try {
        const audioBuffer = await synthesizeSpeech({ text, voice }, controller.signal);

        // If cancelled while fetching, exit silently
        if (controller.signal.aborted) {
          return;
        }

        const blob = new Blob([audioBuffer], { type: 'audio/mpeg' });
        const url = URL.createObjectURL(blob);
        objectUrlRef.current = url;

        const audio = new Audio(url);
        audioRef.current = audio;

        audio.onended = () => {
          revokeObjectUrl();
          audioRef.current = null;
          abortControllerRef.current = null;
          setStatus('idle');
        };

        audio.onerror = () => {
          revokeObjectUrl();
          audioRef.current = null;
          abortControllerRef.current = null;
          setStatus('error');
        };

        setStatus('playing');
        await audio.play();
      } catch (error) {
        // Ignore abort errors — user cancelled intentionally
        if (error instanceof Error && error.name === 'AbortError') {
          setStatus('idle');
          return;
        }
        abortControllerRef.current = null;
        setStatus('error');
      }
    },
    [cancelAudio, maxLength, voice]
  );

  // Cleanup on unmount
  useEffect(() => {
    return () => {
      cancelAudio();
    };
  }, [cancelAudio]);

  return {
    status,
    speak,
    cancel: cancelAudio,
    isPlaying: status === 'playing',
    isLoading: status === 'loading',
  };
};
