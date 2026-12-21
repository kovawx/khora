# Khora

[English](README.md) | [简体中文](README.zh-CN.md)

**Khora** is a high-performance, pure-numeric, headless multi-agent orchestration and world engine written in Rust, paired with a decoupled React/Vite Studio Console.

It treats heterogeneous AI agents (local CLI agents such as Codex, Claude Code, Gemini CLI, and hosted LLM APIs) as persistent network nodes collaborating across shared workspaces, DAG goals, tiered cloud memory, pluggable IM channels, and automated cross-platform node updates.

---

## Reference Web Console Showcase (Decoupled — Build Your Own with AI!)

> **Important Note on the Built-In Frontend**: Khora includes a ready-to-use Studio Console (`apps/khora-console`) as a **personal / reference UI implementation** so you can visualize and operate your agent fleet out of the box.
>
> Because Khora's Rust kernel (`khorad` / `khora-core`) is **100% headless, pure-numeric, and UI-agnostic**, this frontend is completely optional and decoupled. Every feature you see below calls the standard HTTP, WebSocket, and MCP APIs (and `@khora/sdk`) — **you can point an AI coding assistant at Khora's API spec to build a cleaner, domain-specific, mobile, or completely different frontend tailored to your own workflow.**

| 2D Studio Workspace & Live Collaboration | Goal DAG & Independent Cross-Review | Tiered Multi-Domain Memory Explorer |
| :---: | :---: | :---: |
| ![Studio Workspace](docs/assets/console-studio-2d.png) | ![Goal DAG Kanban](docs/assets/console-goals-dag.png) | ![Memory Explorer](docs/assets/console-memory-explorer.png) |

---

## Key Capabilities

- **Pure-Numeric Headless Kernel (`khora-proto` / `khora-core` / `khorad`)**
  - Strict domain-agnostic orchestration core over HTTP + WebSocket (`/v1/ws/node`, `/v1/ws/client`) with three-tier Bearer authentication (`Admin`, `Client`, `Node`) and SQLite WAL persistence.
  - Built-in **Model Context Protocol (MCP)** endpoint (`/v1/mcp`) exposing 37 world, goal, subtask, artifact, approval, and memory tools to connected agents.
- **Autonomous Goal DAG & Independent Cross-Verification**
  - Goal boards with dependency DAGs, resource locks, independent owner/verifier enforcement, idle sleep consolidation, daily token/USD budget circuit breakers, and declarative world rules.
- **Cloud-Authoritative + Periodic Local Memory Sync**
  - Three-tier semantic/lexical memory (`Hot` / `Warm` / `ColdArchive`) across `Private`, `SpaceShared`, and `GlobalShared` scopes.
  - Periodic background sync (`KHORA_SYNC_INTERVAL_SEC`) across multiple local files and directories (`*.md` / `*.jsonl`), host/file provenance tagging (`local_sync`, `host:<name>`, `file:<name>`), and **anti-resurrection tombstones** when cloud cards are deleted or frozen.
- **Pluggable Multi-Channel IM & Interactive Action Links**
  - Unified driver architecture (`ChannelReplySink` + generic event dispatcher) supporting **Feishu / Lark**, **DingTalk** (Stream + AI Card streaming), **Telegram**, **Slack**, and **Generic Webhook / SSE**.
  - Signed, single-use, crawler-safe confirmation links (`/v1/actions/confirm`) for approving tool calls, recovering nodes, resuming autonomy, or triggering upgrades from any IM client.
- **Unified Media & Attachment Store (`/v1/files`)**
  - Shared binary store for images, stickers, audio, video, and files with SHA-256 verification, MIME sniffing, Console upload/paste/sticker picker, and automatic local prefetching for CLI agents.
- **Zero-Restart Cloud Hot-Config & Hybrid Cross-Platform Self-Upgrade**
  - Push per-node sync policies and upgrade modes (`idle_auto` / `manual` / `off`) over live WebSocket (`OpCode::NodeControl`) without restarting remote adapters.
  - Hybrid rollout: prioritizes Hub-hosted prebuilt binaries with SHA-256 verification and falls back to `source_build` (`git pull --ff-only && cargo build --release`) on dev machines.
  - Safe execution: waits for an `Idle` window, runs `--self-check`, performs atomic binary swaps on Unix/Windows, and monitors a 25-second post-restart `NodeWelcome` health probe with **automatic `.prev` rollback** on failure.
- **Decoupled 2D/3D Studio Console (`apps/khora-console`)**
  - Real-time spatial visualization, inspector drawer, Goal Kanban, Memory Explorer with sync provenance, Channel Manager, and Fleet Self-Upgrade & Hot-Config Center.

---

## Repository Structure

```text
khora/
├── crates/
│   ├── khora-proto/       # Zero-dependency pure-numeric wire protocol & DTOs
│   ├── khora-memory/      # SQLite WAL persistence, tiered memory & tombstones
│   ├── khora-core/        # Domain-agnostic orchestration engine, Goal DAG & rules
│   ├── khora-discovery/   # Optional LAN mDNS discovery & beacon
│   ├── khorad/            # Headless HTTP/WS/MCP daemon, channels, media & releases
│   ├── khora-adapter/     # Cross-platform external CLI adapter (sync + self-upgrade)
│   ├── khora-node/        # Built-in multi-provider LLM API node daemon
│   ├── khora-cli/         # Operator CLI (`khora-cli`)
│   └── khora-client/      # Rust client SDK
├── apps/
│   └── khora-console/     # Decoupled React + Vite + TypeScript Web Console
├── sdk/
│   └── khora-sdk/         # Zero-dependency ESM/TypeScript SDK (`@khora/sdk`)
├── blueprints/            # Declarative example JSON blueprints (hub, team, keys)
├── deploy/                # Dockerfiles, docker-compose.yml, nginx.conf, backup script
├── docs/                  # Bilingual configuration & deployment guides
└── scripts/               # Local build, smoke test, and dev helper scripts
```

---

## Quick Start

### Option 1: Docker Compose (Recommended)

1. Build the Console static bundle locally (required by `deploy/Dockerfile.console`):
   ```bash
   cd apps/khora-console
   npm ci && npm run build
   cd ../..
   ```
2. Copy an example blueprint to `config/hub.json` and replace placeholder tokens with your own random tokens:
   ```bash
   mkdir -p config data
   cp blueprints/multi-node-team.example.json config/hub.json
   ```
3. Launch `khora-hub` (`:18790`) and `khora-console` (`:18780`):
   ```bash
   docker compose -f deploy/docker-compose.yml up -d --build
   ```
4. Open `http://127.0.0.1:18780` in your browser and sign in with your Admin token (`kha_...`).

### Option 2: Local Source Build (Rust + Node.js)

Prerequisites: **Rust 1.85+** (Edition 2024) and **Node.js 20+**.

```bash
# 1. Build core binaries
cargo build --release --bin khorad --bin khora-adapter --bin khora-node --bin khora-cli

# 2. Start headless Hub daemon
KHORA_CONFIG_PATH=./blueprints/minimal-hub.example.json ./target/release/khorad

# 3. Connect an external CLI agent (e.g., Codex / Claude Code / Gemini CLI)
KHORA_HUB_WS_URL="ws://127.0.0.1:18790/v1/ws/node" \
KHORA_NODE_ID="n_agent_1" \
KHORA_TOKEN="<node_token>" \
KHORA_BACKEND_CMD="codex" \
KHORA_BACKEND_ARGS='["exec","--json","-"]' \
KHORA_BACKEND_FORMAT="codex_jsonl" \
./target/release/khora-adapter

# 4. Run the Web Console dev server
cd apps/khora-console && npm ci && npm run dev
```

---

## Documentation

- **Configuration & Deployment Guide**: [docs/CONFIGURATION.md](docs/CONFIGURATION.md) | [简体中文配置指南](docs/CONFIGURATION.zh-CN.md)
- **Release & Tagging Policy**: [docs/RELEASE.md](docs/RELEASE.md) | [发版与 Tag 规范](docs/RELEASE.zh-CN.md)
- **JavaScript / TypeScript SDK**: [sdk/khora-sdk/README.md](sdk/khora-sdk/README.md) | [SDK 中文说明](sdk/khora-sdk/README.zh-CN.md)
- **Example Blueprints**: [blueprints/](blueprints/)

---

## License

Licensed under the [Mozilla Public License Version 2.0 (MPL-2.0)](LICENSE).
