# Khora 发版与 Tag 规范

[English](RELEASE.md) | [简体中文](RELEASE.zh-CN.md)

本文档约定 Khora 的分支模型、SemVer 标签命名规范，以及基于 GitHub Actions 的多平台自动构建与发版流程。

---

## 1. 分支模型

| 分支 | 定位 | 对应发版渠道 |
| :--- | :--- | :--- |
| `develop` | 日常开发、功能集成与内部验证 | Dev / RC 预发布版本 |
| `main` | 稳定验收基线 | 正式稳定版本 |

---

## 2. Tag 命名规范（SemVer 2.0）

| 阶段 | 标签格式 | 示例 | GitHub Release 属性 |
| :--- | :--- | :--- | :--- |
| **开发快照（Dev）** | `vX.Y.Z-dev.{YYYYMMDDHHmm}` | `v0.0.1-dev.202612211456` | Pre-release（预发布） |
| **候选版本（RC）** | `vX.Y.Z-rc.{N}` | `v0.1.0-rc.1` | Pre-release（预发布） |
| **正式版本（Stable）** | `vX.Y.Z` | `v0.1.0` | Latest Stable（正式版） |

> **为什么 Dev 版本采用 `{YYYYMMDDHHmm}`？**
> 时间戳后缀严格单调递增，同一天多次发版不会冲突，且能直接作为 `khora-adapter` 的版本标识（`KHORA_ADAPTER_VERSION_OVERRIDE`）与 Hub 自主升级系统无缝衔接。

---

## 3. 打 Tag 与触发发版

```bash
# 示例：基于 develop 发布开发快照
TS=$(date -u +%Y%m%d%H%M)
git tag -a "v0.0.1-dev.${TS}" -m "Dev snapshot v0.0.1-dev.${TS}"
git push origin "v0.0.1-dev.${TS}"

# 示例：基于 main 发布正式版
git checkout main
git tag -a v0.1.0 -m "Release v0.1.0"
git push origin v0.1.0
```

---

## 4. 自动化多平台构建流水线

推送任意 `v*` 标签会自动触发 [`.github/workflows/release.yml`](../.github/workflows/release.yml)：

1. **三端原生矩阵编译**：
   - `x86_64-unknown-linux-gnu`（`ubuntu-latest`）
   - `aarch64-apple-darwin`（`macos-latest`）
   - `x86_64-pc-windows-msvc`（`windows-latest`）
2. **版本注入与 CI 自检**：
   - 自动将 Tag 版本号（去除前缀 `v`）通过 `KHORA_ADAPTER_VERSION_OVERRIDE` 注入 `khora-adapter`。
   - 在每个平台 Runner 上直接执行 `khora-adapter --self-check` 验证协议版本与产物完整性。
3. **Docker 容器镜像（自动发布至 GHCR）**：
   - `ghcr.io/<owner>/khora-hub:<version>`（`linux/amd64`，同时附带 `:dev` 或正式版 `:latest` 标签）
   - `ghcr.io/<owner>/khora-console:<version>`（`linux/amd64` / `linux/arm64`，同时附带 `:dev` 或正式版 `:latest` 标签）
4. **自动归档至 GitHub Release**：
   - 独立 `khora-adapter-<target>[.exe]`
   - 完整平台套件包 `khora-<version>-<target>.tar.gz` / `.zip`（含 `khorad`、`khora-adapter`、`khora-cli`、`khora-node`）
   - 开箱即用的 `docker-compose.release.yml`
   - `SHA256SUMS.txt` 与 `adapter-manifest.json`
