# Rule 02: Rust Engineering Standards

Load this rule ONLY when writing or refactoring Rust crates under `crates/`.

## Hard Constraints
1. **Strict Crate Boundaries (No Dependency Bleed)**:
   - `khora-proto`: ZERO runtime/IO/DB/HTTP dependencies (only `serde`, `bitflags` or minimal core crates).
   - `khora-memory`: Depends on `khora-proto` + storage/indexing only; MUST NOT depend on `khorad` or HTTP servers.
   - `khora-core`: Depends on `khora-proto` + `khora-memory`; headless pure logic, ZERO UI/TUI dependencies.
   - `khora-adapter`: Ultra-thin bridge; MUST NOT contain LLM reasoning loops or custom agent orchestration.
2. **Compiler & Lint Discipline**:
   - Zero warnings allowed under `cargo clippy --workspace --all-targets -- -D warnings`.
   - No `.unwrap()` or `.expect()` in non-test production paths; propagate typed errors mapping cleanly to `err_code: u16`.
3. **Lightweight Footprint**:
   - Prefer single-binary-friendly embedded dependencies (`rusqlite` WAL, `tokio`, `axum`, `rmcp`, `clap`).
   - Reject heavy external runtime dependencies (no Python runtime required by any core crate).
4. **Make Illegal States Unrepresentable**:
   - Encode lifecycle transitions, permission gates, and scope isolation in Rust's type system first, before writing runtime checks or prose rules.
