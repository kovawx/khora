# Khora

[English](README.md) | [简体中文](README.zh-CN.md)

**Khora** 是一个基于 Rust 编写的高性能、纯数值协议、无头（Headless）多 Agent 编排与世界状态引擎，搭配完全解耦的 React/Vite 可视化控制台。

Khora 将异构 AI Agent（本地 CLI Agent 如 Codex、Claude Code、Gemini CLI，以及云端 LLM API）统一抽象为持久在线的网络节点，支持共享协作空间、DAG 目标自动推进、分级云端记忆同步、可插拔多平台 IM 双向通道，以及跨平台节点零停机自主升级。

---

## 自带参考前端示例（完全解耦，欢迎用 AI 打造更好的前端）

> **关于自带前端的定位说明**：Khora 仓库内置了一套开箱即用的可视化控制台（`apps/khora-console`），但请注意——**它只是作者基于个人偏好与业务视角做的一套参考前端实现，并非强绑定组件。**
>
> Khora 的 Rust 引擎内核（`khorad` / `khora-core`）是 **100% 无头、纯数值协议、零 UI 耦合**的：下方截图中的所有能力均通过标准 HTTP / WebSocket / MCP 接口（及 `@khora/sdk`）驱动。**你完全可以直接用 AI 编程助手对接 Khora 引擎，自由定制更简洁、更契合你自身业务场景或交互审美的前端、移动端面板甚至 CLI 驾驶舱。**

| 2D 多层工作室与实时协作流 | 目标 DAG 与独立交叉验收 | 分级多域记忆与本地同步溯源 |
| :---: | :---: | :---: |
| ![2D 工作室与实时协作](docs/assets/console-studio-2d.png) | ![目标 DAG 与交叉验收](docs/assets/console-goals-dag.png) | ![分级多域记忆视图](docs/assets/console-memory-explorer.png) |

---

## 核心特性

- **纯数值无头内核（`khora-proto` / `khora-core` / `khorad`）**
  - 严格的领域无关编排内核，基于 HTTP + WebSocket（`/v1/ws/node`、`/v1/ws/client`）通信，内置三层 Bearer 鉴权（`Admin` / `Client` / `Node`）与 SQLite WAL 持久化。
  - 原生内置 **Model Context Protocol (MCP)** 服务（`/v1/mcp`），向接入的 Agent 暴露 37 个世界感知、目标任务、产物、审批与记忆工具。
- **自主目标 DAG 与独立交叉验收**
  - 支持依赖有向无环图（DAG）、资源锁、所有者与验收者独立交叉校验、空闲休眠巩固、每日 Token / USD 预算硬软熔断与声明式世界法则巡检。
- **云端权威 + 定期本地记忆同步**
  - 支持 `Private` / `SpaceShared` / `GlobalShared` 作用域与 `Hot` / `Warm` / `ColdArchive` 三级记忆热度管理。
  - 支持后台定时多文件/目录扫描同步（`*.md` / `*.jsonl`）、来源主机与文件溯源标签（`local_sync`、`host:<name>`、`file:<name>`），以及**防诈尸墓碑机制**（云端删除或冻结后自动阻止本地旧镜像再次推回）。
- **可插拔多渠道 IM 通知与双向交互**
  - 基于统一驱动抽象（`ChannelReplySink` 与通用事件分发器），原生支持 **飞书 / Lark**、**钉钉**（Stream 双向 + AI 卡片流式输出）、**Telegram**、**Slack** 及 **Generic Webhook / SSE**。
  - 内置防爬虫、单次有效 HMAC 签名动作确认链接（`/v1/actions/confirm`），可在任意 IM 渠道内一键完成工具审批、节点恢复、自治暂停/恢复或触发节点升级。
- **统一媒体与附件中心（`/v1/files`）**
  - 统一托管图片、表情包、音频、视频及文件，支持魔数 MIME 识别、SHA-256 校验、控制台上传/粘贴/表情包面板，以及 CLI Agent 本地自动预取注入。
- **云端零重启热配置 + 跨平台混合自主升级**
  - 通过 WebSocket（`OpCode::NodeControl`）实时下发单节点记忆同步策略与升级模式（`idle_auto` / `manual` / `off`），远端机器免改脚本、免重启生效。
  - 混合发布机制：优先下载 Hub 托管的预编译二进制（校验 SHA-256），无对应架构包时可在开发机回退 `source_build`（`git pull --ff-only && cargo build --release`）。
  - 防变砖安全保障：仅在 `Idle` 空闲窗口执行，先跑 `--self-check` 协议自检，Unix/Windows 原子替换，重启后由旧进程监督 **25 秒 `NodeWelcome` 健康握手探针**，异常或超时自动回滚至 `.prev` 并上报全渠道告警。
- **解耦式 2D/3D Studio 控制台（`apps/khora-console`）**
  - 提供空间实况、员工检查抽屉、目标看板、带来源溯源的记忆管理器、多渠道管理以及节点固件自主升级与热配置中心。

---

## 目录结构

```text
khora/
├── crates/
│   ├── khora-proto/       # 零运行时依赖的纯数值线协议与数据模型
│   ├── khora-memory/      # SQLite WAL 持久化、分级记忆与墓碑存储
│   ├── khora-core/        # 领域无关编排内核、目标 DAG 与世界规则
│   ├── khora-discovery/   # 可选局域网 mDNS 服务发现与信标
│   ├── khorad/            # 无头 HTTP/WS/MCP 守护进程、渠道驱动、媒体与制品分发
│   ├── khora-adapter/     # 跨平台外部 CLI Agent 适配器（记忆同步 + 原子自升级）
│   ├── khora-node/        # 内置多厂商大模型 API 节点进程
│   ├── khora-cli/         # 运维命令行工具（`khora-cli`）
│   └── khora-client/      # Rust 客户端 SDK
├── apps/
│   └── khora-console/     # 完全解耦的 React + Vite + TypeScript Web 控制台
├── sdk/
│   └── khora-sdk/         # 零依赖 ESM/TypeScript SDK（`@khora/sdk`）
├── blueprints/            # 声明式 JSON 配置蓝图示例（单机、多节点团队、密钥模板）
├── deploy/                # Dockerfile、docker-compose.yml、nginx.conf 与热备份脚本
├── docs/                  # 中英文配置与部署说明文档
└── scripts/               # 本地构建、冒烟测试与开发辅助脚本
```

---

## 快速开始

### 方式一：Docker Compose 部署（推荐）

1. 先在本地构建前端静态产物（`deploy/Dockerfile.console` 会直接打包 `dist` 目录）：
   ```bash
   cd apps/khora-console
   npm ci && npm run build
   cd ../..
   ```
2. 复制示例蓝图到 `config/hub.json`，并将占位令牌替换为你自己的随机密钥：
   ```bash
   mkdir -p config data
   cp blueprints/multi-node-team.example.json config/hub.json
   ```
3. 启动 `khora-hub`（`:18790`）与 `khora-console`（`:18780`）：
   ```bash
   docker compose -f deploy/docker-compose.yml up -d --build
   ```
4. 浏览器访问 `http://127.0.0.1:18780`，输入管理员令牌（`kha_...`）登录。

### 方式二：本地源码编译运行（Rust + Node.js）

前置依赖：**Rust 1.85+**（Edition 2024）与 **Node.js 20+**。

```bash
# 1. 编译核心二进制
cargo build --release --bin khorad --bin khora-adapter --bin khora-node --bin khora-cli

# 2. 启动无头 Hub 引擎
KHORA_CONFIG_PATH=./blueprints/minimal-hub.example.json ./target/release/khorad

# 3. 接入外部 CLI Agent（例如 Codex / Claude Code / Gemini CLI）
KHORA_HUB_WS_URL="ws://127.0.0.1:18790/v1/ws/node" \
KHORA_NODE_ID="n_agent_1" \
KHORA_TOKEN="<node_token>" \
KHORA_BACKEND_CMD="codex" \
KHORA_BACKEND_ARGS='["exec","--json","-"]' \
KHORA_BACKEND_FORMAT="codex_jsonl" \
./target/release/khora-adapter

# 4. 启动 Web 控制台开发服务器
cd apps/khora-console && npm ci && npm run dev
```

---

## 文档导航

- **配置与部署参考指南**：[docs/CONFIGURATION.zh-CN.md](docs/CONFIGURATION.zh-CN.md) | [English Configuration Guide](docs/CONFIGURATION.md)
- **发版与 Tag 规范**：[docs/RELEASE.zh-CN.md](docs/RELEASE.zh-CN.md) | [English Release Policy](docs/RELEASE.md)
- **JavaScript / TypeScript SDK**：[sdk/khora-sdk/README.zh-CN.md](sdk/khora-sdk/README.zh-CN.md) | [English SDK Guide](sdk/khora-sdk/README.md)
- **配置蓝图示例**：[blueprints/](blueprints/)

---

## 开源协议

本项目基于 [Mozilla Public License Version 2.0 (MPL-2.0)](LICENSE) 开源。
