# Khora 配置与部署参考指南

[English](CONFIGURATION.md) | [简体中文](CONFIGURATION.zh-CN.md)

本文档说明 Khora Hub、外部 CLI 适配器、多渠道通知与双向交互、定期本地记忆同步以及跨平台自主升级的完整配置项。

---

## 1. Hub 守护进程（`khorad`）

### 核心环境变量

| 环境变量 | 默认值 | 说明 |
| :--- | :--- | :--- |
| `KHORA_CONFIG_PATH` | *(可选)* | 声明式 JSON 蓝图路径（例如 `/etc/khora/hub.json`）。 |
| `KHORA_BIND_ADDR` | `0.0.0.0:18790` | HTTP、WebSocket 与 MCP 服务监听地址。 |
| `KHORA_DB_PATH` | `/data/khora_hub.sqlite3` | SQLite WAL 数据库文件路径。 |
| `KHORA_FILES_DIR` | `<db_dir>/files` | `/v1/files` 媒体与附件磁盘存储目录。 |
| `KHORA_RELEASES_DIR` | `<db_dir>/releases` | `/v1/releases/adapter` 节点升级制品磁盘存储目录。 |
| `RUST_LOG` | `khorad=info,khora_core=info` | 结构化日志过滤级别。 |

### 三层 Bearer 鉴权体系

令牌可在 `hub.json` 中预设，或通过 `POST /v1/nodes/provision` 动态签发：

- **Admin（`kha_...`）**：完全管理权限（节点配置、热策略、制品发布、通知渠道、审批、世界护栏）。
- **Client（`khc_...`）**：控制台观测与常规协作权限（空间对话、目标管理、审批确认、只读查询）。
- **Node（`khn_...`）**：严格绑定单一 `node_id`，仅用于该节点的 `/v1/ws/node`、`/v1/mcp`、记忆同步与升级制品拉取。

> **安全提示**：切勿将真实令牌或 `config/hub.json` 提交到 Git 仓库，请通过 `.env` 或只读卷挂载管理密钥。

---

## 2. 外部 CLI 适配器（`khora-adapter`）

### 基础连接与后端环境变量

| 环境变量 | 必填 | 说明 |
| :--- | :---: | :--- |
| `KHORA_HUB_WS_URL` | 是* | Hub 节点 WebSocket 地址，例如 `ws://127.0.0.1:18790/v1/ws/node`（或开启 `KHORA_MDNS_DISCOVER=1`）。 |
| `KHORA_HUB_URL` | 否 | 可选 HTTP 基地址覆盖（默认从 `KHORA_HUB_WS_URL` 自动推导）。 |
| `KHORA_NODE_ID` | 是 | 与签发令牌绑定的唯一节点 ID。 |
| `KHORA_TOKEN` | 是 | 节点专用 Bearer 令牌（`khn_...`）。 |
| `KHORA_BACKEND_CMD` | 是 | 外部 CLI Agent 可执行程序（如 `codex`、`claude`、`gemini`、`node`）。 |
| `KHORA_BACKEND_ARGS` | 否 | JSON 数组或空格分隔的启动参数（如 `["exec","--json","-"]`）。 |
| `KHORA_BACKEND_FORMAT` | 否 | 流式解析格式：`codex_jsonl`、`claude_stream_json`、`gemini_stream_json`、`generic_jsonl`、`plain`。 |
| `KHORA_SECURITY_TIER` | 否 | 节点自声明审批层级：`0`（`require_approval`）、`1`（`allowlist`）、`2`（`full_access`）。 |

### 云端权威定期本地记忆同步

下列环境变量作为节点启动默认值；上线后均可在 **控制台 → 设置 → 🚀 节点自主升级与云端热配置** 中**零重启实时覆盖**（`PUT /v1/nodes/{id}/policy`）：

| 环境变量 | 默认值 | 说明 |
| :--- | :--- | :--- |
| `KHORA_SYNC_MODE` | `bidirectional` | `0`/`hub_managed`（云端只读下发）、`1`/`agent_local`、`2`/`bidirectional`（受控双向同步）。 |
| `KHORA_SYNC_INTERVAL_SEC` | `300` | 后台定时同步周期（秒；`0` 关闭定时，仅保留启动与回合后同步）。 |
| `KHORA_SYNC_STATE_DIR` | `.khora-sync` | 本地水位线与去重状态目录（`sync_state.json`）。 |
| `KHORA_PRIVATE_MEMORY_FILE` | *(可选)* | 云端私有记忆镜像的主本地文件（Markdown/JSONL）。 |
| `KHORA_PRIVATE_MEMORY_PATHS` | *(可选)* | 逗号或分号分隔的附加本地记忆文件/目录（扫描 `*.md`、`*.jsonl`，支持 `~/`）。 |
| `KHORA_SHARED_CONTEXT_FILE` | *(可选)* | 团队共享记忆的本地只读投影文件。 |
| `KHORA_SYNC_GLOBAL` | `0` | 设为 `1`/`true` 时将 `GlobalShared` 卡片纳入共享投影。 |
| `KHORA_SYNC_HOST` | 主机名 | 写入记忆卡的来源主机标签（`host:<name>`）。 |

### 跨平台混合自主升级

| 环境变量 | 默认值 | 说明 |
| :--- | :--- | :--- |
| `KHORA_SOURCE_REPO_DIR` | *(自动探测)* | 本地 Khora git + Cargo 仓库路径，供无预编译包时回退 `source_build` 使用。 |
| `KHORA_ADAPTER_VERSION_OVERRIDE` | `<semver>+<git_sha>` | 非 `.git` 目录编译时可显式指定版本号。 |

**升级流程**：
1. Hub 持续记录各节点的 `adapter_version`、`target_triple` 与 `upgrade_policy`（`idle_auto` / `manual` / `off`）。
2. 通过控制台或 API 上传预编译二进制：
   ```bash
   curl -f -X POST \
     -H "Authorization: Bearer <ADMIN_TOKEN>" \
     -H "Content-Type: application/octet-stream" \
     --data-binary @./target/release/khora-adapter \
     "http://127.0.0.1:18780/v1/releases/adapter?version=0.1.0%2Babc1234&target=aarch64-apple-darwin&auto_dispatch=true"
   ```
   或通过 `POST /v1/releases/adapter/announce` 广播源码版本供开发机自动拉取编译。
3. 节点进入 `Idle` 空闲窗口后执行下载（校验 SHA-256）或源码构建 -> 运行 `--self-check` 校验协议 -> 原子替换二进制（保留 `.prev`）-> 启动新进程并等待 **25 秒 `NodeWelcome` 握手健康标记**；若崩溃或超时，旧进程自动还原 `.prev` 重连，并向全渠道发出 `node_upgrade_failed` 告警。

---

## 3. 可插拔 IM 通知与双向交互渠道

在 **控制台 → 设置 → 人类感知与外部通知**（`PUT /v1/world/channels`）可自由组合多个渠道：

| 渠道格式 (`format`) | 出站通知 | 一键签名交互按钮 | 双向对话与指令 | 流式输出 / 媒体附件 |
| :--- | :---: | :---: | :---: | :---: |
| `feishu`（飞书） | 支持（HMAC 加签） | 支持 | 支持（`event_webhook`） | 支持（卡片 PATCH + 资源下载） |
| `dingtalk`（钉钉） | 支持（加签 / 机器人直推） | 支持（`actionCard`） | 支持（`stream_ws`） | 支持（AI 卡片 + 媒体下载） |
| `telegram` | 支持（`sendMessage`，Secret 填 `chat_id`） | 支持（`inline_keyboard`） | 可扩展 | 已支持出站与按钮 |
| `slack` | 支持 | 支持（Markdown 链接） | 否 | 已支持出站 |
| `generic` | 支持（标准 JSON + SHA-256 头） | 支持（`actions[]`） | 支持（`POST /v1/world/channels/inbound`） | 支持（SSE `stream: true` + Base64/`file_ids`） |

所有引擎事件（`approval_pending`、`agent_notify_human`、`goal_completed`、`goal_failed`、`budget_warning`、`budget_hard_cap`、`node_alert`、`node_online`、`node_upgrade_available`、`node_upgrade_completed`、`node_upgrade_failed`）均为渠道无关抽象，所有已启用渠道平等接收。

---

## 4. 通用 System One 引擎决策层（JEV）

Khora 内置可选且厂商无关的 **System One**（`POST /v1/systemone`）快速决策层（支持 `noul` / `choice` / `score` 结构化判断，`output_tokens = 0`），兼容阿里云百炼 `decision-model`、TypeSafe Jev、vLLM、SGLang 与 Ollama。

### 可选启动环境变量
*（所有配置均可在 **控制台 → 设置 → 🧠 引擎决策大脑** 中实时修改、一键实测与查看审计日志，接口为 `GET/PUT /v1/world/decision`、`POST /v1/world/decision/test`、`GET /v1/world/decision/audit`。）*

| 环境变量 | 默认值 | 说明 |
| :--- | :--- | :--- |
| `KHORA_DECISION_ENDPOINT` | `https://dashscope.aliyuncs.com/compatible-mode/v1/systemone` | 通用 `/v1/systemone` 端点地址。 |
| `KHORA_DECISION_MODEL` | `decision-model` | 决策模型 ID。 |
| `KHORA_DECISION_API_KEY` | *(可选)* | Bearer API Key（查询接口自动脱敏）。 |

### 工具审批自动化模式（`approval_auto_mode`）
- `advisory_only`（默认）：仅在审批卡片标注 JEV 风险等级与安全概率，仍需人工确认。
- `auto_allow_low_risk`：极低风险只读操作自动放行，中高风险转人工审批。
- `auto_allow_all`：**全放行 · 无人值守模式** —— 自动放行全部待审批工具调用不阻塞任务推进，同时在 `/v1/world/decision/audit` 中保留完整风险评估审计日志。

---

## 5. Docker Compose 与反向代理

- `deploy/docker-compose.yml` 默认将控制台暴露在 `:18780`（Nginx 反向代理 `/v1/*` 与 WebSocket 到 `khora-hub:18790`），Hub 直连端口为 `:18790`。
- `deploy/nginx.conf` 已设置 `client_max_body_size 80m`，同时满足 `/v1/files`（上限 25 MiB）与 `/v1/releases/adapter` 二进制上传（上限 64 MiB）。
- 可通过定时任务运行 `deploy/backup-sqlite.sh` 执行零停机 SQLite WAL 热备份，内置 `PRAGMA quick_check` 完整性校验与按天自动清理。
