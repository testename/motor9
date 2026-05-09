#!/bin/bash
# Backup automático do SQLite — AionUI
# Executar: bash /home/runner/workspace/aionui/scripts/backup-db.sh

DB_SRC="/home/runner/.aionui-server/aionui/aionui.db"
BACKUP_DIR="/home/runner/.aionui-server/aionui/backups"
DATE=$(date +%Y%m%d_%H%M%S)
BACKUP_FILE="$BACKUP_DIR/aionui_$DATE.db"

# Criar diretório se não existir
mkdir -p "$BACKUP_DIR"

# Usar sqlite3 dump para backup atômico (WAL safe)
if sqlite3 "$DB_SRC" ".backup '$BACKUP_FILE'" 2>/dev/null; then
    echo "[OK] Backup criado: $BACKUP_FILE ($(du -sh "$BACKUP_FILE" | cut -f1))"
else
    echo "[ERRO] Falha no backup com .backup — tentando cp..."
    cp "$DB_SRC" "$BACKUP_FILE" && echo "[OK] Backup via cp: $BACKUP_FILE"
fi

# Manter apenas os últimos 7 backups
ls -t "$BACKUP_DIR"/aionui_*.db 2>/dev/null | tail -n +8 | xargs rm -f 2>/dev/null && \
    echo "[OK] Backups antigos removidos (mantidos: 7)"

# Verificar integridade do backup
sqlite3 "$BACKUP_FILE" "PRAGMA integrity_check;" 2>/dev/null | grep -q "^ok$" && \
    echo "[OK] Integridade verificada: ok" || \
    echo "[AVISO] Verificação de integridade falhou"

echo "[DONE] Backup concluído em: $(date)"
