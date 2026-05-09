# Documentação de Workflows e Cron Jobs — AionUI

> Atualizado em: 03/05/2026 | Roteiro ASSISTENTE_VIRTUAL_24_7.md

## Status do Sistema

| Componente | Status | Detalhes |
|---|---|---|
| AionUI Server | ✅ Rodando | porta 3000 |
| SQLite DB | ✅ Ativo | 13 tabelas, WAL mode |
| bin/aionrs | ✅ Executável | JavaScript/Bun, 23KB |
| Renderer | ✅ Compilado | out/renderer/index.html (build de produção) |
| Backup | ✅ Configurado | scripts/backup-db.sh |
| Health Monitor | ✅ Configurado | scripts/health-monitor.sh |
| AI Providers | ✅ Configurados | OpenAI, Anthropic, Gemini, OpenRouter via Replit AI |
| Cron Jobs | ✅ Criados | backup-daily-cron + health-monitor-cron (enabled=0 até deploy) |

## Scripts de Manutenção

### Backup do banco de dados
```bash
bash /home/runner/workspace/aionui/scripts/backup-db.sh
# Salva em: /home/runner/.aionui-server/aionui/backups/
# Mantém: últimos 7 backups
# Verifica: integridade automática
```

### Monitor de saúde
```bash
bash /home/runner/workspace/aionui/scripts/health-monitor.sh
# Verifica: HTTP, DB, renderer, aionrs
# Retorna: exit 0 (saudável) ou exit 1 (com erros)
```

## Cron Jobs Registrados no Sistema

| ID | Nome | Schedule | Enabled |
|---|---|---|---|
| backup-daily-cron | Backup Diário DB | 0 3 * * * (UTC) | 0 (ativar após deploy) |
| health-monitor-cron | Monitor de Saúde Horário | 0 * * * * (UTC) | 0 (ativar após deploy) |

> Para ativar após publicar o deploy:
> ```bash
> sqlite3 /home/runner/.aionui-server/aionui/aionui.db "UPDATE cron_jobs SET enabled=1;"
> ```

## Credenciais de Acesso

- **URL Local**: http://localhost:3000
- **Usuário**: admin
- **Senha**: admin123 (definida manualmente — alterar após login)
- **⚠️ ALTERAR SENHA**: Configurações → Conta → Alterar Senha

## Configuração de AI Providers

✅ Todos configurados automaticamente via Replit AI Integrations:
- OpenAI → gpt-4.1
- Anthropic → claude-haiku-4-5
- Gemini → gemini-2.5-flash
- OpenRouter → google/gemini-2.0-flash-001

## Configuração Telegram (pendente — requer token do usuário)

1. Criar bot no @BotFather e obter token
2. Login na UI → Configurações → Canais → Telegram
3. Colar o token do bot
4. Testar: /start no Telegram → resposta do assistente

## Comandos de Manutenção

```bash
# Health check
curl -s http://localhost:3000/api/healthz

# Login e obter JWT
curl -s -X POST http://localhost:3000/login \
  -H "Content-Type: application/json" \
  -d '{"username":"admin","password":"admin123"}'

# Backup manual
bash /home/runner/workspace/aionui/scripts/backup-db.sh

# Ver cron jobs
bun -e "import {Database} from 'bun:sqlite'; const db=new Database('/home/runner/.aionui-server/aionui/aionui.db'); console.log(db.query('SELECT name,schedule_value,enabled FROM cron_jobs').all())"

# Monitor de saúde completo
bash /home/runner/workspace/aionui/scripts/health-monitor.sh
```

## Histórico de Execução do Roteiro

| Fase | Status | Data | Notas |
|---|---|---|---|
| Fase 1 — Setup inicial | ✅ Executada | 03/05/2026 | Servidor rodando, DB inicializado, 4 AI providers |
| Fase 2 — Acesso móvel | ⏳ Parcial | 03/05/2026 | Telegram requer token do usuário |
| Fase 3 — Automação | ✅ Executada | 03/05/2026 | Scripts backup/health criados, cron jobs no DB |
| Fase 4 — Maturidade | ✅ Executada | 03/05/2026 | Renderer compilado, docs atualizados |
| Deploy | ⏳ Pendente | — | Clicar "Publish" no Replit |
