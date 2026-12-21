# Khora Release & Tagging Policy

[English](RELEASE.md) | [简体中文](RELEASE.zh-CN.md)

This document defines Khora's branching model, SemVer tag conventions, and automated GitHub Actions multi-platform release pipeline.

---

## 1. Branching Model

| Branch | Purpose | Release Channel |
| :--- | :--- | :--- |
| `develop` | Active integration, feature work, and internal verification | Dev / RC Pre-releases |
| `main` | Stable, verified release baseline | Stable Releases |

---

## 2. Tag Naming Convention (SemVer 2.0)

| Stage | Format | Example | GitHub Release Type |
| :--- | :--- | :--- | :--- |
| **Development snapshot** | `vX.Y.Z-dev.{YYYYMMDDHHmm}` | `v0.0.1-dev.202612211456` | Pre-release (`prerelease: true`) |
| **Release Candidate** | `vX.Y.Z-rc.{N}` | `v0.1.0-rc.1` | Pre-release (`prerelease: true`) |
| **Stable Release** | `vX.Y.Z` | `v0.1.0` | Latest Stable (`prerelease: false`) |

> **Why `{YYYYMMDDHHmm}` for dev tags?**
> Timestamped dev tags are strictly monotonic, avoid collision across multiple daily builds, and map cleanly into `khora-adapter`'s version comparator (`KHORA_ADAPTER_VERSION_OVERRIDE`).

---

## 3. Creating & Pushing a Release Tag

```bash
# Example: Dev pre-release from develop
TS=$(date -u +%Y%m%d%H%M)
git tag -a "v0.0.1-dev.${TS}" -m "Dev snapshot v0.0.1-dev.${TS}"
git push origin "v0.0.1-dev.${TS}"

# Example: Stable release from main
git checkout main
git tag -a v0.1.0 -m "Release v0.1.0"
git push origin v0.1.0
```

---

## 4. Automated Multi-Platform Build Pipeline

Pushing any `v*` tag triggers [`.github/workflows/release.yml`](../.github/workflows/release.yml):

1. **Cross-Platform Matrix Compilation**:
   - `x86_64-unknown-linux-gnu` (`ubuntu-latest`)
   - `aarch64-apple-darwin` (`macos-latest`)
   - `x86_64-pc-windows-msvc` (`windows-latest`)
2. **Version Injection & Self-Check**:
   - Injects `KHORA_ADAPTER_VERSION_OVERRIDE` (tag without leading `v`) into `khora-adapter`.
   - Executes `khora-adapter --self-check` on every platform to verify protocol and version integrity before publishing.
3. **Docker Images (GitHub Container Registry — GHCR)**:
   - `ghcr.io/<owner>/khora-hub:<version>` (`linux/amd64`, plus `:dev` for dev snapshots or `:latest` for stable releases)
   - `ghcr.io/<owner>/khora-console:<version>` (`linux/amd64`, `linux/arm64`, plus `:dev` / `:latest`)
4. **Published GitHub Release Assets**:
   - Standalone `khora-adapter-<target>[.exe]` binaries
   - Full platform archives `khora-<version>-<target>.tar.gz` / `.zip` (`khorad`, `khora-adapter`, `khora-cli`, `khora-node`)
   - Ready-to-run `docker-compose.release.yml`
   - `SHA256SUMS.txt` and `adapter-manifest.json`
