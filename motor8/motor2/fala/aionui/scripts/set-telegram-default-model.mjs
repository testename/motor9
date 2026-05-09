#!/usr/bin/env bun
/**
 * Define o modelo padrão do Telegram como replit-ai-openai / gpt-4.1 no ProcessConfig.
 * Formato do arquivo: base64( urlEncoded( JSON ) )
 */

import { readFileSync, writeFileSync, copyFileSync } from "fs";
import { join } from "path";
import os from "os";
import { Buffer } from "buffer";

const CONFIG_PATH = join(os.homedir(), ".aionui-server", "config", "aionui-config.txt");
const BACKUP_PATH = CONFIG_PATH + ".bak." + Date.now();

console.log("[set-telegram-model] Lendo config:", CONFIG_PATH);

const raw = readFileSync(CONFIG_PATH, "utf8").trim();

// Decodificar base64 → URL-encoded → JSON
const urlEncoded = Buffer.from(raw, "base64").toString("utf8");
const jsonStr = decodeURIComponent(urlEncoded);
const data = JSON.parse(jsonStr);

console.log("[set-telegram-model] Total de chaves no config:", Object.keys(data).length);

// Mostrar chaves relevantes
Object.keys(data).filter(k => k.includes("telegram") || k.includes("assistant")).forEach(k => {
  console.log(" ", k, "=", JSON.stringify(data[k]).slice(0, 120));
});

// Backup antes de modificar
copyFileSync(CONFIG_PATH, BACKUP_PATH);
console.log("[set-telegram-model] Backup salvo em:", BACKUP_PATH);

// Definir modelo padrão do Telegram: replit-ai-openai / gpt-4.1
data["assistant.telegram.defaultModel"] = {
  id: "replit-ai-openai",
  useModel: "gpt-4.1"
};

// Definir agent backend do Telegram como openai
data["assistant.telegram.agent"] = {
  backend: "openai"
};

// Re-serializar: JSON → URL-encode → base64
const newJsonStr = JSON.stringify(data);
const newUrlEncoded = encodeURIComponent(newJsonStr);
const newBase64 = Buffer.from(newUrlEncoded, "utf8").toString("base64");

writeFileSync(CONFIG_PATH, newBase64, "utf8");

console.log("\n[set-telegram-model] ✅ Config atualizada com sucesso!");
console.log("[set-telegram-model] assistant.telegram.defaultModel =", JSON.stringify(data["assistant.telegram.defaultModel"]));
console.log("[set-telegram-model] assistant.telegram.agent =", JSON.stringify(data["assistant.telegram.agent"]));
