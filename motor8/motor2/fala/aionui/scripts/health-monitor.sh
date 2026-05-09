#!/bin/bash
# Monitor de saúde AionUI — verifica servidor e banco
# Uso: bash health-monitor.sh [URL_BASE]

BASE_URL="${1:-http://localhost:3000}"
DB_PATH="/home/runner/.aionui-server/aionui/aionui.db"
ERRORS=0

echo "=============================="
echo "AionUI Health Monitor"
echo "Data: $(date)"
echo "=============================="

# 1. Servidor HTTP responde
HTTP_STATUS=$(curl -s -o /dev/null -w "%{http_code}" "$BASE_URL/api/healthz" 2>/dev/null)
if [ "$HTTP_STATUS" = "403" ] || [ "$HTTP_STATUS" = "200" ]; then
    echo "[OK] Servidor HTTP responde: HTTP $HTTP_STATUS"
else
    echo "[ERRO] Servidor HTTP não responde: HTTP $HTTP_STATUS"
    ERRORS=$((ERRORS + 1))
fi

# 2. Porta 3000 listening
if ss -tlnp 2>/dev/null | grep -q ":3000" 2>/dev/null; then
    echo "[OK] Porta 3000 em LISTEN"
else
    echo "[AVISO] Porta 3000 não detectada via ss (pode ser proxy)"
fi

# 3. Banco de dados existe e tem tabelas
if [ -f "$DB_PATH" ]; then
    TABLE_COUNT=$(sqlite3 "$DB_PATH" "SELECT COUNT(*) FROM sqlite_master WHERE type='table';" 2>/dev/null)
    echo "[OK] SQLite DB existe: $TABLE_COUNT tabelas"
else
    echo "[ERRO] SQLite DB não encontrado: $DB_PATH"
    ERRORS=$((ERRORS + 1))
fi

# 4. Renderer compilado
if [ -f "/home/runner/workspace/aionui/out/renderer/index.html" ]; then
    echo "[OK] Renderer compilado: out/renderer/index.html presente"
else
    echo "[AVISO] Renderer não compilado — server usa proxy Vite"
fi

# 5. bin/aionrs executável
if [ -x "/home/runner/workspace/aionui/bin/aionrs" ]; then
    echo "[OK] bin/aionrs executável"
else
    echo "[ERRO] bin/aionrs não executável"
    ERRORS=$((ERRORS + 1))
fi

echo "=============================="
if [ $ERRORS -eq 0 ]; then
    echo "RESULTADO: SAUDÁVEL (0 erros)"
    exit 0
else
    echo "RESULTADO: $ERRORS ERRO(S) ENCONTRADO(S)"
    exit 1
fi
