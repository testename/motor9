import { serve } from 'bun';
import { readFileSync } from 'fs';
import { join, dirname } from 'path';
import { fileURLToPath } from 'url';

const __dirname = dirname(fileURLToPath(import.meta.url));
const PORT = 3001;

// Groq — transcrição (Whisper) + respostas (Llama)
const GROQ_KEY          = process.env.groq;
const GROQ_BASE         = 'https://api.groq.com/openai/v1';
const GROQ_CHAT_MODEL   = 'llama-3.3-70b-versatile';
const GROQ_WHISPER_MODEL = 'whisper-large-v3-turbo';

serve({
  port: PORT,
  async fetch(req) {
    const url = new URL(req.url);

    // ── Static files ──
    if (url.pathname === '/' || url.pathname === '/index.html') {
      const html = readFileSync(join(__dirname, 'index.html'), 'utf-8');
      return new Response(html, { headers: { 'Content-Type': 'text/html; charset=utf-8' } });
    }

    // ── Audio transcription via Groq Whisper ──
    if (url.pathname === '/transcribe' && req.method === 'POST') {
      try {
        const { audio, mimeType = 'audio/webm' } = await req.json();
        if (!audio) return Response.json({ error: 'No audio data' }, { status: 400 });
        if (!GROQ_KEY) return Response.json({ error: 'Groq API key não encontrada' }, { status: 500 });

        // Decode base64 → Buffer → Blob
        const buf      = Buffer.from(audio, 'base64');
        const ext      = mimeType.includes('ogg') ? 'ogg' : mimeType.includes('mp4') ? 'mp4' : 'webm';
        const audioBlob = new Blob([buf], { type: mimeType });

        const form = new FormData();
        form.append('file', audioBlob, `audio.${ext}`);
        form.append('model', GROQ_WHISPER_MODEL);
        form.append('language', 'pt');
        form.append('response_format', 'json');

        const whisperRes = await fetch(`${GROQ_BASE}/audio/transcriptions`, {
          method: 'POST',
          headers: { 'Authorization': `Bearer ${GROQ_KEY}` },
          body: form,
        });

        if (!whisperRes.ok) {
          const err = await whisperRes.text();
          console.error('[Whisper error]', err);
          return Response.json({ error: 'Whisper error: ' + err }, { status: 500 });
        }

        const data       = await whisperRes.json();
        const transcript = (data.text ?? '').trim();
        console.log('[Transcribed]', transcript);
        return Response.json({ transcript });
      } catch (e) {
        console.error('[Transcribe exception]', e);
        return Response.json({ error: String(e) }, { status: 500 });
      }
    }

    // ── Chat response via Groq ──
    if (url.pathname === '/voice' && req.method === 'POST') {
      try {
        const { text, history = [] } = await req.json();
        if (!text) return Response.json({ error: 'No text' }, { status: 400 });

        if (!GROQ_KEY) {
          return Response.json({ error: 'Groq API key (groq) not found in secrets' }, { status: 500 });
        }

        const messages = [
          {
            role: 'system',
            content: 'Você é um assistente de voz em português. Responda de forma concisa e natural para áudio falado — idealmente 1 a 3 frases curtas. Evite markdown, listas ou formatação. Fale naturalmente como em uma conversa.',
          },
          ...history,
          { role: 'user', content: text },
        ];

        const groqRes = await fetch(`${GROQ_BASE}/chat/completions`, {
          method: 'POST',
          headers: {
            'Content-Type': 'application/json',
            'Authorization': `Bearer ${GROQ_KEY}`,
          },
          body: JSON.stringify({
            model: GROQ_CHAT_MODEL,
            messages,
            max_tokens: 300,
            temperature: 0.7,
          }),
        });

        if (!groqRes.ok) {
          const err = await groqRes.text();
          console.error('[Groq error]', err);
          return Response.json({ error: 'Groq error: ' + err }, { status: 500 });
        }

        const data = await groqRes.json();
        const reply = data.choices?.[0]?.message?.content ?? 'Sem resposta.';
        console.log('[Groq reply]', reply.slice(0, 80));
        return Response.json({ reply });
      } catch (e) {
        console.error('[Voice exception]', e);
        return Response.json({ error: String(e) }, { status: 500 });
      }
    }

    // ── TTS via Google Translate (proxy evita CORS) ──
    if (url.pathname === '/tts' && req.method === 'POST') {
      try {
        const { text } = await req.json();
        if (!text) return Response.json({ error: 'No text' }, { status: 400 });

        // Divide em frases ≤ 190 chars para respeitar limite do Google TTS
        const chunks = splitText(text, 190);
        const parts  = [];

        for (const chunk of chunks) {
          const ttsUrl = 'https://translate.google.com/translate_tts?ie=UTF-8'
            + '&tl=pt-BR&client=tw-ob&q=' + encodeURIComponent(chunk);
          const r = await fetch(ttsUrl, {
            headers: { 'User-Agent': 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36' },
          });
          if (r.ok) parts.push(new Uint8Array(await r.arrayBuffer()));
        }

        if (!parts.length) return Response.json({ error: 'TTS falhou' }, { status: 500 });

        // Concatena todos os MP3 chunks em um único buffer
        const total    = parts.reduce((s, p) => s + p.length, 0);
        const combined = new Uint8Array(total);
        let off = 0;
        for (const p of parts) { combined.set(p, off); off += p.length; }

        console.log('[TTS] gerado', total, 'bytes para', chunks.length, 'chunk(s)');
        return new Response(combined, {
          headers: { 'Content-Type': 'audio/mpeg', 'Cache-Control': 'no-cache' },
        });
      } catch (e) {
        console.error('[TTS exception]', e);
        return Response.json({ error: String(e) }, { status: 500 });
      }
    }

    return new Response('Not found', { status: 404 });
  },
});

// Divide texto em pedaços ≤ maxLen chars nas fronteiras de frase
function splitText(text, maxLen) {
  if (text.length <= maxLen) return [text];
  const out = [];
  let cur   = '';
  for (const part of text.split(/(?<=[.!?;,])\s+/u)) {
    if ((cur ? cur + ' ' : '') .length + part.length <= maxLen) {
      cur = cur ? cur + ' ' + part : part;
    } else {
      if (cur) out.push(cur.trim());
      // parte maior que maxLen → corta por palavras
      if (part.length > maxLen) {
        const words = part.split(' ');
        cur = '';
        for (const w of words) {
          if ((cur ? cur + ' ' : '').length + w.length <= maxLen) {
            cur = cur ? cur + ' ' + w : w;
          } else { if (cur) out.push(cur.trim()); cur = w; }
        }
      } else { cur = part; }
    }
  }
  if (cur.trim()) out.push(cur.trim());
  return out.length ? out : [text.slice(0, maxLen)];
}

console.log(`[Voice Demo] Servidor na porta ${PORT}`);
console.log(`[Voice Demo] Groq Whisper + Llama: ${GROQ_KEY ? 'OK' : 'FALTANDO — adicione o secret "groq"'}`);
