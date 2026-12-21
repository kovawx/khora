# Rule 01: Protocol & Pure-Numeric Invariants

Load this rule ONLY when modifying `khora-proto`, wire frames, REST/WS handlers, or MCP tools.

## Hard Constraints
1. **Pure Numeric Enums**: All states, reasons, scopes, tiers, policies, op codes, and error codes MUST be represented as `#[repr(u8)]` / `#[repr(u16)]` / `u64` bitflags and serialized as integers (`serde_repr` or explicit numeric conversion).
2. **Zero Presentation Strings**: Never include human display strings (e.g., `"online"`, `"offline"`, `"busy"`, `"余额不足"`, `"工位"`) in protocol structs, error payloads, or DB enum columns. Errors return `{ "err_code": <u16> }` only.
3. **Envelope Discipline**: Every WS frame MUST use the compact envelope `{ v, op, seq, ref?, ts, p }` defined in `crates/khora-proto/src/envelope.rs`.
4. **Delta-Only Dispatch**: `op=202` (`TurnDispatch`) MUST NEVER resend full `NodeMeta` when `meta_version` matches.
5. **Single Source of Truth**: `crates/khora-proto` IS the canonical protocol source of truth. Any new `op`, `err_code`, `reason_code`, or `feature_flags` bit MUST include unit tests verifying integer-only serialization.
