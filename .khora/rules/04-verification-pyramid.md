# Rule 04: Inverse Trust Pyramid & Anti-Slop Loop

Inspired by SpaceXSI Principal Engineer Lauren Tan's *"All Code Is Slop (Except Mine)"* principle.

## Where Every Agent Mistake Must Land (Strongest -> Weakest)
When an AI coding agent makes a mistake or drifts from project conventions, **DO NOT immediately append a warning sentence to `AGENTS.md`**. Walk this pyramid from bottom to top:

1. **Level 1 — Type & API Design (Strongest)**: Redesign the Rust type/module boundary so the mistake fails to compile.
2. **Level 2 — Automated Static Checks**: Add a deterministic rule to `clippy` config or `.khora/checks/verify.ps1` (e.g., forbidden imports, forbidden display strings, file size caps).
3. **Level 3 — Automated Verification Tests**: Add a regression unit/integration test that proves the invariant mechanically.
4. **Level 4 — Modular `.khora/rules/` Prose (Weakest)**: ONLY if a judgment call cannot be checked mechanically, add a concise bullet to the relevant modular rule file—never to root `AGENTS.md`.

## Context Hygiene (Short Memory Discipline)
- Keep `AGENTS.md` <= 100 lines (enforced mechanically by `.khora/checks/verify.ps1`).
- Keep `.khora/memory/NOW.md` <= 45 lines (enforced mechanically by `.khora/checks/verify.ps1`).
- Treat `NOW.md` as transient working memory: overwrite with current reality; move durable architecture choices as 1-line rows into `DECISIONS.md`.
