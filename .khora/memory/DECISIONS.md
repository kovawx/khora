# Khora Immutable Architecture Decisions (ADR Index)
> One line per locked decision. Prevents cross-session drift without loading full specs.

| ID | Decision |
| :--- | :--- |
| ADR-001 | Project name is strictly `Khora` (no secondary Chinese brand alias to avoid naming collisions). |
| ADR-002 | Core engine (`khorad`), storage, and wire protocol MUST use pure numeric codes (`u8`/`u16`/`u64`); zero display strings. |
| ADR-003 | Headless pure-API engine in Rust (single binary, zero Python runtime dependency); UI (e.g., Live2D) is fully decoupled. |
| ADR-004 | Control plane (`khorad`) and execution nodes are physically separable over one unified protocol (LAN & single-host). |
| ADR-005 | Endpoint != Capability: capabilities declared externally + empirically calibrated; single node never silently swaps speaking LLM. |
| ADR-006 | External autonomous agents (e.g., Codex) join as first-class live citizens via thin Rust `khora-adapter` + MCP (zero source forks). |
| ADR-007 | Memory uses 3 scopes (`0/1/2`), 0-Token event logs, flow-triggered cards, 1-hop graph recall, and 0-Token math decay (`tier 0/1/2`). |
| ADR-008 | Repo AI governance follows Inverse Trust Pyramid (types -> checks -> tests -> modular `.khora/rules/`) + capped `NOW.md` short memory. |
| ADR-009 | `/docs/` is strictly gitignored and NEVER referenced in `README.md`; public documentation will live on a dedicated docs site. |
| ADR-010 | Khora is strictly a headless multi-agent world engine (time/schedules, spaces/movement, social speech/relations, 0-Token metabolism, 3-scope memory, thin citizen pass-through); do not expand into a personal assistant gateway. |
