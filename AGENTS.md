# AGENTS.md — Khora Repository Operating Guide

> **Hard Limit**: Keep this file **<= 100 lines**. Do NOT append detailed rules or bug workarounds here.
> Follow the **Inverse Trust Pyramid**: enforce constraints via Rust types -> automated checks (`.khora/checks/verify.ps1`) -> tests -> modular `.khora/rules/` docs (weakest, load on demand only).

## 1. Mission & Non-Negotiable Invariants
Khora is a lightweight, headless, distributed Rust multi-agent world engine.
1. **Zero Presentation Strings**: Core crates, storage, and wire frames MUST use pure numeric codes (`u8`/`u16`/`u64`). Never embed UI/display text or domain metaphors.
2. **Headless & Distributed**: Control plane (`khorad`) and execution nodes (`khora-node`, `khora-adapter`) are physically decoupled over the same wire protocol.
3. **Endpoint != Capability**: Never infer capabilities from model names; enforce external contracts + empirical stats. Never swap a node's speaking model silently.
4. **Minimal Token Engineering**: Enforce permissions, budgets, and flows in Rust code—not giant prompts. Load tools JIT and evict after use.
5. **Open External Access**: External agents (e.g., Codex) integrate via thin `khora-adapter` + MCP without modifying their own source code.

## 2. Session Startup Protocol (Short Memory First — Anti-Context-Bloat)
At the start of ANY session, read ONLY these two lightweight files first (do NOT bulk-read `docs/`):
1. `.khora/memory/NOW.md` — current phase, active atomic tasks, blockers (capped <= 45 lines).
2. `.khora/memory/DECISIONS.md` — 1-line-per-ADR immutable architecture decisions.

Before ending a session or finishing a milestone:
- Overwrite (do NOT append indefinitely) `.khora/memory/NOW.md` so it stays <= 45 lines.
- If a new architectural rule or recurring mistake is discovered, turn it into a Rust type/lint/check in `.khora/checks/verify.ps1` FIRST; only add prose to `.khora/rules/` if it cannot be mechanically checked.

## 3. Progressive Disclosure Routing (Load ONLY What Your Task Touches)
| When your task touches... | Read ONLY this file |
| :--- | :--- |
| Protocol codes, wire frames, `khora-proto`, MCP | `.khora/rules/01-protocol-invariants.md` |
| Writing or refactoring any Rust crate | `.khora/rules/02-rust-standards.md` |
| `khora-memory`, context compiler, token budgets | `.khora/rules/03-memory-budget.md` |
| Adding guardrails, fixing recurring AI mistakes | `.khora/rules/04-verification-pyramid.md` |
| Canonical numeric enums, op codes & wire structs | `crates/khora-proto/src/` |

## 4. Mandatory Verification Gate
Before claiming any task done, run the mechanical verification script and confirm exit code `0`:
```powershell
pwsh -NoProfile -File .khora/checks/verify.ps1
# Or on Windows PowerShell 5.1:
powershell -NoProfile -ExecutionPolicy Bypass -File .khora/checks/verify.ps1
```
