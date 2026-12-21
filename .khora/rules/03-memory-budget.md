# Rule 03: Memory & Token-Budget Engineering

Load this rule ONLY when working on `khora-memory`, Context Compiler, or node prompt assembly.

## Hard Constraints
1. **Zero-Token Pathways**:
   - Event logging (`event_log`) MUST execute in pure Rust with 0 LLM calls.
   - Memory decay (`heat_score`) and tier demotion (`mem_tier: 0 -> 1 -> 2`) MUST execute via pure math with 0 LLM calls.
   - Never run silent per-message LLM eavesdropping on casual turns.
2. **Strict Recall & Context Caps**:
   - Every recall query MUST enforce `mem_scope` isolation (`0=self ∪ 1=active_space ∪ 2=global`), exclude `mem_tier == 2` by default, and hard-truncate output to `recall_token_budget`.
   - Keep `core_payload` strictly immutable at the prefix to maximize provider Prefix Caching hits.
3. **Tool JIT Mount & Evict**:
   - Resident context holds compact tool stubs only.
   - Full tool JSON schema mounts via `op=205/206` for the active turn only and MUST be evicted from history immediately after tool completion.
4. **Offboard Asset Safety**:
   - Node offboard (`state=6`) MUST NEVER delete `scope=1` or `scope=2` shared cards; apply `offboard_mem_policy (0|1|2)` strictly to `scope=0`.
