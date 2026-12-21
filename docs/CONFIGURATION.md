# Khora Configuration & Deployment Guide

[English](CONFIGURATION.md) | [简体中文](CONFIGURATION.zh-CN.md)

This document covers environment variables, Hub blueprints, multi-channel notifications, periodic local memory sync, and cross-platform adapter self-upgrades.

---

## 1. Hub Daemon (`khorad`)

### Core Environment Variables

| Variable | Default | Description |
| :--- | :--- | :--- |
| `KHORA_CONFIG_PATH` | *(optional)* | Path to declarative JSON hub blueprint (e.g. `/etc/khora/hub.json`). |
| `KHORA_BIND_ADDR` | `0.0.0.0:18790` | TCP bind address for HTTP, WebSocket, and MCP endpoints. |
| `KHORA_DB_PATH` | `/data/khora_hub.sqlite3` | SQLite WAL database path. |
| `KHORA_FILES_DIR` | `<db_dir>/files` | On-disk storage directory for `/v1/files` media & attachments. |
| `KHORA_RELEASES_DIR` | `<db_dir>/releases` | On-disk storage directory for `/v1/releases/adapter` binaries. |
| `RUST_LOG` | `khorad=info,khora_core=info` | Structured tracing filter. |

### Three-Tier Bearer Authentication

All tokens are defined in `hub.json` (or minted dynamically via `POST /v1/nodes/provision`):

- **Admin (`kha_...`)**: Full administrative control (nodes, policies, releases, channels, approvals, world guardrails).
- **Client (`khc_...`)**: Console/UI observer & operator access (spaces, chat, goals, approvals, read-only specs).
- **Node (`khn_...`)**: Scoped exclusively to one agent's `node_id` for `/v1/ws/node`, `/v1/mcp`, memory sync, and release downloads.

> **Security Tip**: Never commit real tokens or `config/hub.json` to Git. Keep secrets in `.env` or mounted read-only volumes.

---

## 2. External CLI Adapter (`khora-adapter`)

### Core Connection & Backend Variables

| Variable | Required | Description |
| :--- | :---: | :--- |
| `KHORA_HUB_WS_URL` | Yes* | Hub node WebSocket URL, e.g. `ws://127.0.0.1:18790/v1/ws/node` (or enable `KHORA_MDNS_DISCOVER=1`). |
| `KHORA_HUB_URL` | No | Optional HTTP base URL override (auto-derived from `KHORA_HUB_WS_URL`). |
| `KHORA_NODE_ID` | Yes | Unique node ID matching the provisioned `Node` token. |
| `KHORA_TOKEN` | Yes | Node Bearer token (`khn_...`). |
| `KHORA_BACKEND_CMD` | Yes | Executable for the external CLI agent (e.g. `codex`, `claude`, `gemini`, `node`). |
| `KHORA_BACKEND_ARGS` | No | JSON array or space-separated arguments (e.g. `["exec","--json","-"]`). |
| `KHORA_BACKEND_FORMAT` | No | Output parser: `codex_jsonl`, `claude_stream_json`, `gemini_stream_json`, `generic_jsonl`, `plain`. |
| `KHORA_SECURITY_TIER` | No | Self-declared tool approval tier: `0` (`require_approval`), `1` (`allowlist`), `2` (`full_access`). |

### Cloud-Authoritative Periodic Memory Sync

These variables provide local defaults; all of them can be overridden **live without restarting** from **Console -> Settings -> Node Self-Upgrade & Hot-Config** (`PUT /v1/nodes/{id}/policy`):

| Variable | Default | Description |
| :--- | :--- | :--- |
| `KHORA_SYNC_MODE` | `bidirectional` | `0`/`hub_managed` (cloud read-only pull), `1`/`agent_local`, `2`/`bidirectional` (controlled two-way sync). |
| `KHORA_SYNC_INTERVAL_SEC` | `300` | Periodic background sync interval in seconds (`0` disables timer, keeps startup & post-turn sync). |
| `KHORA_SYNC_STATE_DIR` | `.khora-sync` | Local watermark & dedup state directory (`sync_state.json`). |
| `KHORA_PRIVATE_MEMORY_FILE` | *(optional)* | Primary local Markdown/JSONL file mirroring cloud private cards. |
| `KHORA_PRIVATE_MEMORY_PATHS` | *(optional)* | Comma/semicolon-separated extra files or directories (`*.md`, `*.jsonl`) to scan periodically. |
| `KHORA_SHARED_CONTEXT_FILE` | *(optional)* | Read-only local projection of shared team memory cards. |
| `KHORA_SYNC_GLOBAL` | `0` | Set `1`/`true` to include `GlobalShared` cards in the shared projection. |
| `KHORA_SYNC_HOST` | hostname | Provenance tag attached to synced cards (`host:<name>`). |

### Hybrid Cross-Platform Self-Upgrade

| Variable | Default | Description |
| :--- | :--- | :--- |
| `KHORA_SOURCE_REPO_DIR` | *(auto-detected)* | Local Khora git+Cargo checkout used when falling back to `source_build`. |
| `KHORA_ADAPTER_VERSION_OVERRIDE` | `<semver>+<git_sha>` | Optional compile-time version override when building outside a `.git` checkout. |

**Upgrade Lifecycle**:
1. Hub tracks each node's `adapter_version`, `target_triple`, and `upgrade_policy` (`idle_auto` / `manual` / `off`).
2. Upload a platform binary via Console or API:
   ```bash
   curl -f -X POST \
     -H "Authorization: Bearer <ADMIN_TOKEN>" \
     -H "Content-Type: application/octet-stream" \
     --data-binary @./target/release/khora-adapter \
     "http://127.0.0.1:18780/v1/releases/adapter?version=0.1.0%2Babc1234&target=aarch64-apple-darwin&auto_dispatch=true"
   ```
   Or broadcast a source commit for dev machines via `POST /v1/releases/adapter/announce`.
3. When a node enters `Idle`, it downloads (verifying SHA-256) or builds the new binary, runs `--self-check`, atomically swaps the executable (preserving `.prev`), spawns the new process, and monitors a 25-second `NodeWelcome` health marker. On any startup failure or timeout, it automatically restores `.prev`, reconnects, and emits `node_upgrade_failed`.

---

## 3. Pluggable IM & Notification Channels

Configure any combination of channels in **Console -> Settings -> External Notifications & Interactive Channels** (`PUT /v1/world/channels`):

| Provider (`format`) | Outbound Notifications | Interactive Action Buttons | Bidirectional Chat / Commands | Streaming / Media |
| :--- | :---: | :---: | :---: | :---: |
| `feishu` (Lark) | Yes (HMAC signing) | Yes | Yes (`event_webhook`) | Yes (Card PATCH + resource API) |
| `dingtalk` | Yes (HMAC / proactive bot) | Yes (`actionCard`) | Yes (`stream_ws`) | Yes (AI Card + media download) |
| `telegram` | Yes (`sendMessage`, put `chat_id` in Secret) | Yes (`inline_keyboard`) | Extensible | Outbound ready |
| `slack` | Yes | Yes (Markdown links) | No | Outbound ready |
| `generic` | Yes (structured JSON + SHA-256 header) | Yes (`actions[]`) | Yes (`POST /v1/world/channels/inbound`) | Yes (SSE `stream: true` + Base64/`file_ids`) |

All engine events (`approval_pending`, `agent_notify_human`, `goal_completed`, `goal_failed`, `budget_warning`, `budget_hard_cap`, `node_alert`, `node_online`, `node_upgrade_available`, `node_upgrade_completed`, `node_upgrade_failed`) are channel-agnostic and rendered uniformly using declarative templates.

---

## 4. Generic System One Engine Decision Layer (JEV)

Khora integrates an optional, provider-agnostic **System One** (`POST /v1/systemone`) fast decision cortex (`noul` / `choice` / `score`, `output_tokens = 0`) compatible with Alibaba Bailian `decision-model`, TypeSafe Jev, vLLM, SGLang, and Ollama.

### Optional Bootstrap Environment Variables
*(All fields can also be configured and tested live in **Console -> Settings -> Engine Decision Brain** via `GET/PUT /v1/world/decision` & `POST /v1/world/decision/test`.)*

| Variable | Default | Description |
| :--- | :--- | :--- |
| `KHORA_DECISION_ENDPOINT` | `https://dashscope.aliyuncs.com/compatible-mode/v1/systemone` | Generic `/v1/systemone` endpoint URL. |
| `KHORA_DECISION_MODEL` | `decision-model` | Decision model identifier. |
| `KHORA_DECISION_API_KEY` | *(optional)* | Bearer API key (stored masked on `GET`). |

### Supported Approval Automation Modes (`approval_auto_mode`)
- `advisory_only` *(default)*: Attaches JEV risk score and safety probability to approval prompts; human confirms manually.
- `auto_allow_low_risk`: Automatically approves strictly low-risk read-only actions when JEV confidence passes; escalates medium/high risk to humans.
- `auto_allow_all`: **Unattended full-autonomy mode** — auto-allows all pending tool approvals without blocking while preserving JEV risk telemetry in `/v1/world/decision/audit`.

---

## 5. Docker Compose & Reverse Proxy

- `deploy/docker-compose.yml` exposes Console on `:18780` (Nginx reverse-proxying `/v1/*` and WebSockets to `khora-hub:18790`) and Hub directly on `:18790`.
- `deploy/nginx.conf` sets `client_max_body_size 80m` to support both `/v1/files` (25 MiB max) and `/v1/releases/adapter` binary uploads (64 MiB max).
- Run `deploy/backup-sqlite.sh` on a cron schedule for zero-downtime SQLite WAL hot backups with integrity verification (`PRAGMA quick_check`).
