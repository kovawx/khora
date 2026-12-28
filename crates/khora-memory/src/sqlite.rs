//! Persistent SQLite WAL-mode cognitive memory store (`event_log`, `memory_cards`,
//! `memory_card_entities`, 0-Token decay sweep, and 1-hop associative recall).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use khora_proto::{
    ErrCode, EventLogRecord, EvolutionProposal, ExtDocument, FlowEdge, GoalRecord, GoalStatus,
    MemScope, MemTier, MemoryCard, NodeMeta, NodePricing, NodeRecordItem, NodeRecordsResponse,
    OffboardMemPolicy, OpCode, ProposalStatus, ReasoningEffort, RelationImpression, ScheduledTask,
    SecurityPolicy, Space, SubtaskRecord, SubtaskStatus, UsageStats, compute_stable_hash_hex,
};
use rusqlite::{
    Connection, OptionalExtension, Row, params, params_from_iter, types::Value as SqlVal,
};
use serde::{Deserialize, Serialize};

use crate::embeddings::{
    EmbeddingProvider, decode_f32_le, encode_f32_le, format_card_embedding_text,
};
use crate::{DecayConfig, MemoryStore, classify_tier, compute_heat_score};

const SCHEMA_SQL: &str = "
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;
PRAGMA busy_timeout = 5000;

CREATE TABLE IF NOT EXISTS event_log (
    seq_id INTEGER PRIMARY KEY AUTOINCREMENT,
    event_id TEXT NOT NULL UNIQUE,
    space_id TEXT,
    actor_id TEXT NOT NULL,
    op INTEGER NOT NULL,
    payload_json TEXT NOT NULL,
    ts INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_event_log_space_seq
    ON event_log (space_id, seq_id);

CREATE INDEX IF NOT EXISTS idx_event_log_actor_seq
    ON event_log (actor_id, seq_id DESC);

CREATE INDEX IF NOT EXISTS idx_event_log_op_ts
    ON event_log (op, ts);

CREATE TABLE IF NOT EXISTS memory_cards (
    card_id TEXT PRIMARY KEY,
    mem_scope INTEGER NOT NULL,
    owner_id TEXT NOT NULL,
    mem_tier INTEGER NOT NULL,
    pinned INTEGER NOT NULL DEFAULT 0,
    summary TEXT NOT NULL,
    source_event_ids_json TEXT NOT NULL,
    importance REAL NOT NULL,
    heat_score REAL NOT NULL,
    recall_count INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    last_recalled_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_memory_cards_scope_owner_tier
    ON memory_cards (mem_scope, owner_id, mem_tier);

CREATE TABLE IF NOT EXISTS memory_card_entities (
    card_id TEXT NOT NULL,
    entity_id TEXT NOT NULL,
    PRIMARY KEY (card_id, entity_id),
    FOREIGN KEY (card_id) REFERENCES memory_cards(card_id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_memory_card_entities_entity
    ON memory_card_entities (entity_id, card_id);

CREATE TABLE IF NOT EXISTS memory_card_embeddings (
    card_id TEXT PRIMARY KEY,
    model TEXT NOT NULL,
    dims INTEGER NOT NULL,
    vector_blob BLOB NOT NULL,
    updated_at INTEGER NOT NULL,
    FOREIGN KEY (card_id) REFERENCES memory_cards(card_id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS memory_synapses (
    owner_node_id TEXT NOT NULL,
    src_card_id TEXT NOT NULL,
    dst_card_id TEXT NOT NULL,
    weight REAL NOT NULL,
    kind TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (owner_node_id, src_card_id, dst_card_id)
);

CREATE INDEX IF NOT EXISTS idx_memory_synapses_owner_src
    ON memory_synapses (owner_node_id, src_card_id);

CREATE TABLE IF NOT EXISTS node_relations (
    source_node_id TEXT NOT NULL,
    target_node_id TEXT NOT NULL,
    affinity REAL NOT NULL,
    note TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (source_node_id, target_node_id)
);

CREATE TABLE IF NOT EXISTS evolution_proposals (
    proposal_id TEXT PRIMARY KEY,
    node_id TEXT NOT NULL,
    proposed_essence TEXT NOT NULL,
    previous_essence TEXT,
    source_card_ids_json TEXT NOT NULL,
    status_code INTEGER NOT NULL,
    created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_evolution_proposals_node_status
    ON evolution_proposals (node_id, status_code);

CREATE TABLE IF NOT EXISTS consolidation_cursors (
    node_id TEXT PRIMARY KEY,
    last_event_seq INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS nodes_state (
    node_id TEXT PRIMARY KEY,
    meta_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS spaces_state (
    space_id TEXT PRIMARY KEY,
    space_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS flow_edges (
    flow_id TEXT PRIMARY KEY,
    edge_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS ext_documents (
    namespace TEXT NOT NULL,
    doc_key TEXT NOT NULL,
    version INTEGER NOT NULL,
    data_json TEXT NOT NULL,
    updated_at INTEGER NOT NULL,
    PRIMARY KEY (namespace, doc_key)
);

CREATE TABLE IF NOT EXISTS scheduled_tasks (
    task_id TEXT PRIMARY KEY,
    space_id TEXT NOT NULL,
    owner_node_id TEXT NOT NULL,
    created_by TEXT NOT NULL,
    content TEXT NOT NULL,
    start_at_ts INTEGER NOT NULL,
    repeat_interval_sec INTEGER NOT NULL DEFAULT 0,
    enabled INTEGER NOT NULL DEFAULT 1,
    last_run_ts INTEGER,
    created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_scheduled_tasks_due
    ON scheduled_tasks(enabled, start_at_ts ASC);

CREATE TABLE IF NOT EXISTS node_policies (
    node_id TEXT PRIMARY KEY,
    security_json TEXT,
    pricing_json TEXT,
    updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS private_sync_hashes (
    node_id TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    card_id TEXT NOT NULL,
    synced_at INTEGER NOT NULL,
    PRIMARY KEY (node_id, content_hash)
);

CREATE TABLE IF NOT EXISTS goals (
    goal_id TEXT PRIMARY KEY,
    space_id TEXT NOT NULL,
    created_by TEXT NOT NULL,
    objective TEXT NOT NULL,
    acceptance_criteria TEXT,
    status_code INTEGER NOT NULL DEFAULT 0,
    max_retries INTEGER NOT NULL DEFAULT 2,
    distilled_card_id TEXT,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_goals_space_status
    ON goals (space_id, status_code, created_at ASC);

CREATE TABLE IF NOT EXISTS goal_subtasks (
    subtask_id TEXT PRIMARY KEY,
    goal_id TEXT NOT NULL,
    space_id TEXT NOT NULL,
    owner_node_id TEXT,
    verifier_node_id TEXT,
    depends_on_json TEXT NOT NULL,
    required_caps_json TEXT NOT NULL DEFAULT '[]',
    resource_locks_json TEXT NOT NULL DEFAULT '[]',
    reasoning_effort INTEGER,
    content TEXT NOT NULL,
    status_code INTEGER NOT NULL DEFAULT 0,
    retries INTEGER NOT NULL DEFAULT 0,
    max_retries INTEGER NOT NULL DEFAULT 2,
    active_turn_id TEXT,
    last_feedback TEXT,
    result_summary TEXT,
    wait_until_ts INTEGER,
    wait_reason TEXT,
    checkpoint TEXT,
    wait_hold_locks INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    FOREIGN KEY (goal_id) REFERENCES goals(goal_id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_goal_subtasks_goal
    ON goal_subtasks (goal_id, created_at ASC);
";

/// Payload size threshold (64 KiB) above which `ext_documents` JSON values are transparently
/// offloaded into content-addressed files under `blob_dir` so the transactional SQLite WAL stays lean.
const EXT_BLOB_OFFLOAD_THRESHOLD_BYTES: usize = 65_536;

/// Persistent Rust-native SQLite WAL store for 0-Token event logs and multi-scope memory cards.
#[derive(Debug)]
pub struct SqliteMemoryStore {
    conn: Connection,
    card_seq: AtomicU64,
    proposal_seq: AtomicU64,
    embedder: Option<Arc<dyn EmbeddingProvider>>,
    blob_dir: Option<PathBuf>,
}

/// Structured per-turn usage record hydrated from persisted `TurnDone (204)` events in `event_log`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnUsageRecord {
    pub actor_id: String,
    pub ts: i64,
    pub space_id: Option<String>,
    pub turn_id: String,
    pub status_code: u16,
    pub model: Option<String>,
    pub reasoning_effort: Option<u8>,
    pub usage: UsageStats,
}

/// Persisted Hebbian co-recall synapse connecting two memory cards in a node's hippocampus.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemorySynapseRecord {
    pub owner_node_id: String,
    pub src_card_id: String,
    pub dst_card_id: String,
    pub weight: f32,
    pub kind: String,
    pub updated_at: i64,
}

/// Configurable 0-Token engine storage retention & pruning policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageRetentionPolicy {
    /// Maximum age in days for `event_log` rows (`0` disables age pruning).
    #[serde(default = "default_event_log_retention_days")]
    pub event_log_retention_days: u32,
    /// Hard ceiling on `event_log` row count (`0` disables row cap; never drops below 2,000 rows).
    #[serde(default = "default_event_log_max_rows")]
    pub event_log_max_rows: u64,
    /// Maximum age in days for `world.artifacts` and `world.subtask_progress` ext docs (`0` disables).
    #[serde(default = "default_artifact_retention_days")]
    pub artifact_retention_days: u32,
    /// Maximum age in days for terminal `goals` (`Completed`/`Failed`/`Cancelled`), their
    /// `goal_subtasks`, and auxiliary goal/subtask ext docs (`0` disables).
    #[serde(default = "default_completed_goal_retention_days")]
    pub completed_goal_retention_days: u32,
    /// Maximum age in days for resolved `evolution_proposals` (`0` disables).
    #[serde(default = "default_resolved_proposal_retention_days")]
    pub resolved_proposal_retention_days: u32,
    /// Maximum age in days for unpinned ColdArchive `memory_cards` (`0` disables; pinned cards are NEVER pruned).
    #[serde(default)]
    pub cold_memory_retention_days: u32,
    /// Maximum age in days for revoked/expired access passes & resolved renewals (`0` disables auto-purge).
    #[serde(default = "default_inactive_pass_retention_days")]
    pub inactive_pass_retention_days: u32,
    /// Age in days after which bulky `op=204` (`TurnDone`) `output` payloads are compacted to 512-char summaries while keeping all usage/billing metadata intact (`0` disables).
    #[serde(default = "default_event_payload_compact_days")]
    pub event_payload_compact_days: u32,
    /// Automatically offload oversized (`>= 64 KiB`) `ext_documents` payloads to content-addressed disk blobs and GC orphaned blob files.
    #[serde(default = "default_offload_large_ext_docs")]
    pub offload_large_ext_docs: bool,
    /// Run `PRAGMA wal_checkpoint(TRUNCATE)` and `PRAGMA optimize` after pruning.
    #[serde(default = "default_compact_wal")]
    pub compact_wal: bool,
}

fn default_event_log_retention_days() -> u32 {
    30
}
fn default_event_log_max_rows() -> u64 {
    50_000
}
fn default_artifact_retention_days() -> u32 {
    30
}
fn default_completed_goal_retention_days() -> u32 {
    30
}
fn default_resolved_proposal_retention_days() -> u32 {
    30
}
fn default_inactive_pass_retention_days() -> u32 {
    7
}
fn default_event_payload_compact_days() -> u32 {
    7
}
fn default_offload_large_ext_docs() -> bool {
    true
}
fn default_compact_wal() -> bool {
    true
}

impl Default for StorageRetentionPolicy {
    fn default() -> Self {
        Self {
            event_log_retention_days: default_event_log_retention_days(),
            event_log_max_rows: default_event_log_max_rows(),
            artifact_retention_days: default_artifact_retention_days(),
            completed_goal_retention_days: default_completed_goal_retention_days(),
            resolved_proposal_retention_days: default_resolved_proposal_retention_days(),
            cold_memory_retention_days: 0,
            inactive_pass_retention_days: default_inactive_pass_retention_days(),
            event_payload_compact_days: default_event_payload_compact_days(),
            offload_large_ext_docs: default_offload_large_ext_docs(),
            compact_wal: default_compact_wal(),
        }
    }
}

/// Per-namespace byte usage breakdown for `ext_documents`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NamespaceStorageStat {
    pub namespace: String,
    pub doc_count: u64,
    pub total_bytes: u64,
}

/// Live SQLite storage telemetry returned by `GET /v1/world/storage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageStats {
    pub page_size: u64,
    pub page_count: u64,
    pub freelist_count: u64,
    pub db_bytes: u64,
    pub reclaimable_bytes: u64,
    pub event_log_rows: u64,
    pub event_log_bytes: u64,
    pub memory_cards_rows: u64,
    pub memory_synapses_rows: u64,
    pub goals_rows: u64,
    pub goal_subtasks_rows: u64,
    pub ext_documents_rows: u64,
    pub ext_documents_bytes: u64,
    pub nodes_state_rows: u64,
    pub evolution_proposals_rows: u64,
    pub scheduled_tasks_rows: u64,
    #[serde(default)]
    pub blob_files_count: u64,
    #[serde(default)]
    pub blob_disk_bytes: u64,
    pub top_ext_namespaces: Vec<NamespaceStorageStat>,
}

/// Result summary of a storage retention / pruning pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoragePruneReport {
    pub ran_at: i64,
    pub pruned_events: u64,
    pub compacted_event_payloads: u64,
    pub pruned_artifacts: u64,
    #[serde(default)]
    pub pruned_goals: u64,
    #[serde(default)]
    pub pruned_subtasks: u64,
    pub pruned_proposals: u64,
    pub pruned_cold_cards: u64,
    pub pruned_orphan_synapses: u64,
    pub pruned_orphan_sync_hashes: u64,
    pub pruned_passes: u64,
    pub pruned_renewals: u64,
    pub purged_guest_nodes: u64,
    pub offloaded_ext_docs: u64,
    pub offloaded_ext_bytes: u64,
    pub gc_orphan_blobs: u64,
    pub vacuumed: bool,
    pub db_bytes_before: u64,
    pub db_bytes_after: u64,
}

impl SqliteMemoryStore {
    /// Opens an in-memory SQLite store (suitable for unit and integration tests).
    pub fn open_in_memory() -> Result<Self, ErrCode> {
        let conn = Connection::open_in_memory().map_err(|_| ErrCode::InternalError)?;
        Self::init(conn, None)
    }

    /// Opens or creates a persistent SQLite WAL database at `path` and configures a sibling
    /// content-addressed `blobs/` directory for oversized external documents.
    pub fn open_file(path: impl AsRef<Path>) -> Result<Self, ErrCode> {
        let p = path.as_ref();
        let conn = Connection::open(p).map_err(|_| ErrCode::InternalError)?;
        let blob_dir = p.parent().map(|dir| dir.join("blobs"));
        Self::init(conn, blob_dir)
    }

    /// Overrides the external blob offload directory (useful in tests or custom layouts).
    #[must_use]
    pub fn with_blob_dir(mut self, blob_dir: Option<PathBuf>) -> Self {
        self.blob_dir = blob_dir;
        self
    }

    fn init(conn: Connection, blob_dir: Option<PathBuf>) -> Result<Self, ErrCode> {
        conn.execute_batch(SCHEMA_SQL)
            .map_err(|_| ErrCode::InternalError)?;
        // Safe backwards-compatible migration for existing SQLite databases created before `previous_essence`.
        if let Err(err) = conn.execute(
            "ALTER TABLE evolution_proposals ADD COLUMN previous_essence TEXT",
            [],
        ) {
            let msg = err.to_string().to_ascii_lowercase();
            if !msg.contains("duplicate column") {
                return Err(ErrCode::InternalError);
            }
        }
        // Safe backwards-compatible migration for existing SQLite databases created before `required_caps_json`.
        if let Err(err) = conn.execute(
            "ALTER TABLE goal_subtasks ADD COLUMN required_caps_json TEXT NOT NULL DEFAULT '[]'",
            [],
        ) {
            let msg = err.to_string().to_ascii_lowercase();
            if !msg.contains("duplicate column") {
                return Err(ErrCode::InternalError);
            }
        }
        // Safe backwards-compatible migration for `resource_locks_json`, `reasoning_effort`,
        // and cooperative async yield columns (`wait_until_ts`, `wait_reason`, `checkpoint`, `wait_hold_locks`).
        for ddl in [
            "ALTER TABLE goal_subtasks ADD COLUMN resource_locks_json TEXT NOT NULL DEFAULT '[]'",
            "ALTER TABLE goal_subtasks ADD COLUMN reasoning_effort INTEGER",
            "ALTER TABLE goal_subtasks ADD COLUMN wait_until_ts INTEGER",
            "ALTER TABLE goal_subtasks ADD COLUMN wait_reason TEXT",
            "ALTER TABLE goal_subtasks ADD COLUMN checkpoint TEXT",
            "ALTER TABLE goal_subtasks ADD COLUMN wait_hold_locks INTEGER NOT NULL DEFAULT 0",
        ] {
            if let Err(err) = conn.execute(ddl, []) {
                let msg = err.to_string().to_ascii_lowercase();
                if !msg.contains("duplicate column") {
                    return Err(ErrCode::InternalError);
                }
            }
        }
        let existing_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM memory_cards", [], |row| row.get(0))
            .map_err(|_| ErrCode::InternalError)?;
        let start_seq = u64::try_from(existing_count.max(0))
            .unwrap_or(0)
            .saturating_add(1);
        let existing_proposals: i64 = conn
            .query_row("SELECT COUNT(*) FROM evolution_proposals", [], |row| {
                row.get(0)
            })
            .map_err(|_| ErrCode::InternalError)?;
        let start_proposal_seq = u64::try_from(existing_proposals.max(0))
            .unwrap_or(0)
            .saturating_add(1);
        Ok(Self {
            conn,
            card_seq: AtomicU64::new(start_seq),
            proposal_seq: AtomicU64::new(start_proposal_seq),
            embedder: None,
            blob_dir,
        })
    }

    /// Attaches an optional semantic embedding provider (defaults to `None` / 0-Token).
    #[must_use]
    pub fn with_embedder(mut self, embedder: Arc<dyn EmbeddingProvider>) -> Self {
        self.embedder = Some(embedder);
        self
    }

    /// Replaces or clears the optional semantic embedding provider at runtime.
    pub fn set_embedder(&mut self, embedder: Option<Arc<dyn EmbeddingProvider>>) {
        self.embedder = embedder;
    }

    /// Persists or updates the semantic embedding vector for `card_id` in SQLite.
    pub fn upsert_card_embedding(
        &mut self,
        card_id: &str,
        model: &str,
        vector: &[f32],
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        if card_id.trim().is_empty()
            || model.trim().is_empty()
            || vector.is_empty()
            || !vector.iter().all(|v| v.is_finite())
        {
            return Err(ErrCode::InvalidPayload);
        }
        let dims = i64::try_from(vector.len()).map_err(|_| ErrCode::InvalidPayload)?;
        let blob = encode_f32_le(vector);
        self.conn
            .execute(
                "INSERT INTO memory_card_embeddings (card_id, model, dims, vector_blob, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(card_id) DO UPDATE SET
                    model = excluded.model,
                    dims = excluded.dims,
                    vector_blob = excluded.vector_blob,
                    updated_at = excluded.updated_at",
                params![card_id, model, dims, blob, now_ts],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(())
    }

    /// Fetches the persisted semantic embedding vector for `card_id`, if present.
    pub fn get_card_embedding(&self, card_id: &str) -> Result<Option<Vec<f32>>, ErrCode> {
        let blob_opt: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT vector_blob FROM memory_card_embeddings WHERE card_id = ?1",
                params![card_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| ErrCode::InternalError)?;
        match blob_opt {
            Some(blob) => Ok(Some(decode_f32_le(&blob)?)),
            None => Ok(None),
        }
    }

    fn load_embeddings_bulk(
        &self,
        cards: &[MemoryCard],
    ) -> Result<HashMap<String, Vec<f32>>, ErrCode> {
        if cards.is_empty() {
            return Ok(HashMap::new());
        }
        let placeholders = vec!["?"; cards.len()].join(", ");
        let sql = format!(
            "SELECT card_id, vector_blob
             FROM memory_card_embeddings
             WHERE card_id IN ({placeholders})"
        );
        let bind_vals: Vec<SqlVal> = cards
            .iter()
            .map(|c| SqlVal::Text(c.card_id.clone()))
            .collect();

        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map(params_from_iter(bind_vals), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
            })
            .map_err(|_| ErrCode::InternalError)?;

        let mut map = HashMap::new();
        for item in rows {
            let (card_id, blob) = item.map_err(|_| ErrCode::InternalError)?;
            if let Ok(vec) = decode_f32_le(&blob) {
                map.insert(card_id, vec);
            }
        }
        Ok(map)
    }

    /// Returns the active SQLite `journal_mode` pragma (e.g. `"wal"` for file-backed stores).
    pub fn journal_mode(&self) -> Result<String, ErrCode> {
        self.conn
            .query_row("PRAGMA journal_mode;", [], |row| row.get::<_, String>(0))
            .map_err(|_| ErrCode::InternalError)
    }

    /// Returns the highest persisted `event_log.seq_id` (0 if empty), useful for seeding monotonic IDs on restart.
    pub fn max_event_seq(&self) -> Result<u64, ErrCode> {
        let max_seq: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(seq_id), 0) FROM event_log",
                [],
                |row| row.get(0),
            )
            .map_err(|_| ErrCode::InternalError)?;
        let max_event_id_num: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(CAST(substr(event_id, 3) AS INTEGER)), 0)
                 FROM event_log
                 WHERE event_id LIKE 'e_%'
                   AND length(event_id) > 2
                   AND substr(event_id, 3) NOT GLOB '*[^0-9]*'",
                [],
                |row| row.get(0),
            )
            .map_err(|_| ErrCode::InternalError)?;
        let row_max = u64::try_from(max_seq.max(0)).unwrap_or(0);
        let id_max = u64::try_from(max_event_id_num.max(0)).unwrap_or(0);
        Ok(row_max.max(id_max))
    }

    /// Appends an immutable 0-Token event log record into `event_log`.
    pub fn append_event(&mut self, record: &EventLogRecord) -> Result<(), ErrCode> {
        if record.event_id.trim().is_empty() || record.actor_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let payload_json =
            serde_json::to_string(&record.payload).map_err(|_| ErrCode::InvalidPayload)?;
        self.conn
            .execute(
                "INSERT INTO event_log (event_id, space_id, actor_id, op, payload_json, ts)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    record.event_id,
                    record.space_id,
                    record.actor_id,
                    i64::from(record.op as u16),
                    payload_json,
                    record.ts,
                ],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(())
    }

    /// Polls immutable events in append order, optionally scoped to `space_id` and `after_event_id`.
    pub fn poll_events(
        &self,
        space_id: Option<&str>,
        after_event_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<EventLogRecord>, ErrCode> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        let after_seq: i64 = if let Some(after_id) = after_event_id {
            let found: Option<i64> = self
                .conn
                .query_row(
                    "SELECT seq_id FROM event_log WHERE event_id = ?1",
                    params![after_id],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|_| ErrCode::InternalError)?;
            match found {
                Some(seq) => seq,
                None => return Ok(Vec::new()),
            }
        } else {
            0
        };

        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut records = Vec::new();
        if let Some(sid) = space_id {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT event_id, space_id, actor_id, op, payload_json, ts
                     FROM event_log
                     WHERE space_id = ?1 AND seq_id > ?2
                     ORDER BY seq_id ASC
                     LIMIT ?3",
                )
                .map_err(|_| ErrCode::InternalError)?;
            let rows = stmt
                .query_map(params![sid, after_seq, limit_i64], parse_event_row)
                .map_err(|_| ErrCode::InternalError)?;
            for item in rows {
                let parsed = item.map_err(|_| ErrCode::InternalError)??;
                records.push(parsed);
            }
        } else {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT event_id, space_id, actor_id, op, payload_json, ts
                     FROM event_log
                     WHERE seq_id > ?1
                     ORDER BY seq_id ASC
                     LIMIT ?2",
                )
                .map_err(|_| ErrCode::InternalError)?;
            let rows = stmt
                .query_map(params![after_seq, limit_i64], parse_event_row)
                .map_err(|_| ErrCode::InternalError)?;
            for item in rows {
                let parsed = item.map_err(|_| ErrCode::InternalError)??;
                records.push(parsed);
            }
        }

        Ok(records)
    }

    /// Loads the latest dialogue events (`ClientInput = 201` and `TurnDone = 204`) in
    /// chronological order (`oldest -> newest`), optionally scoped to `space_id`.
    /// Skips system service telemetry (`space_id IS NULL` or `actor_id LIKE 'sys_%'`).
    pub fn load_recent_dialogue_events(
        &self,
        space_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<EventLogRecord>, ErrCode> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let limit_i64 = i64::try_from(limit.min(100)).unwrap_or(100);
        let op_in = OpCode::ClientInput as i64;
        let op_done = OpCode::TurnDone as i64;
        let mut records = Vec::new();
        if let Some(sid) = space_id.map(str::trim).filter(|s| !s.is_empty()) {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT event_id, space_id, actor_id, op, payload_json, ts
                     FROM event_log
                     WHERE space_id = ?1
                       AND op IN (?2, ?3)
                       AND actor_id NOT LIKE 'sys_%'
                     ORDER BY seq_id DESC
                     LIMIT ?4",
                )
                .map_err(|_| ErrCode::InternalError)?;
            let rows = stmt
                .query_map(params![sid, op_in, op_done, limit_i64], parse_event_row)
                .map_err(|_| ErrCode::InternalError)?;
            for item in rows {
                let parsed = item.map_err(|_| ErrCode::InternalError)??;
                records.push(parsed);
            }
        } else {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT event_id, space_id, actor_id, op, payload_json, ts
                     FROM event_log
                     WHERE op IN (?1, ?2)
                       AND space_id IS NOT NULL
                       AND actor_id NOT LIKE 'sys_%'
                     ORDER BY seq_id DESC
                     LIMIT ?3",
                )
                .map_err(|_| ErrCode::InternalError)?;
            let rows = stmt
                .query_map(params![op_in, op_done, limit_i64], parse_event_row)
                .map_err(|_| ErrCode::InternalError)?;
            for item in rows {
                let parsed = item.map_err(|_| ErrCode::InternalError)??;
                records.push(parsed);
            }
        }
        records.reverse();
        Ok(records)
    }

    /// Loads up to `limit` newest events with `ts >= since_ts`, returned in chronological order
    /// (`oldest -> newest`), so time-windowed World Digests always aggregate recent activity even
    /// when `event_log` has tens of thousands of historical rows.
    pub fn load_events_since(
        &self,
        since_ts: i64,
        limit: usize,
    ) -> Result<Vec<EventLogRecord>, ErrCode> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let limit_i64 = i64::try_from(limit.min(10_000)).unwrap_or(10_000);
        let mut stmt = self
            .conn
            .prepare(
                "SELECT event_id, space_id, actor_id, op, payload_json, ts
                 FROM event_log
                 WHERE ts >= ?1
                 ORDER BY seq_id DESC
                 LIMIT ?2",
            )
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map(params![since_ts, limit_i64], parse_event_row)
            .map_err(|_| ErrCode::InternalError)?;
        let mut records = Vec::new();
        for item in rows {
            let parsed = item.map_err(|_| ErrCode::InternalError)??;
            records.push(parsed);
        }
        records.reverse();
        Ok(records)
    }

    /// Queries node-scoped `event_log` records in reverse chronological (`seq_id DESC`) order
    /// with optional `space_id`, `ops`, and cursor (`before_seq`) filters.
    pub fn query_node_records(
        &self,
        node_id: &str,
        space_id: Option<&str>,
        ops: Option<&[u16]>,
        before_seq: Option<i64>,
        limit: usize,
    ) -> Result<NodeRecordsResponse, ErrCode> {
        if node_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        if limit == 0 {
            return Ok(NodeRecordsResponse {
                node_id: node_id.to_string(),
                records: Vec::new(),
                has_more: false,
                next_before_seq: None,
            });
        }

        let effective_limit = limit.clamp(1, 200);
        let fetch_limit = i64::try_from(effective_limit.saturating_add(1)).unwrap_or(201);

        let mut clauses: Vec<String> = vec![
            "(actor_id = ? OR (op = 201 AND json_extract(payload_json, '$.target_node_id') = ?) OR (op = 209 AND json_extract(payload_json, '$.node_id') = ?) OR (op = 404 AND json_extract(payload_json, '$.node_id') = ?))".to_string(),
        ];
        let mut bind_vals: Vec<SqlVal> = vec![
            SqlVal::Text(node_id.to_string()),
            SqlVal::Text(node_id.to_string()),
            SqlVal::Text(node_id.to_string()),
            SqlVal::Text(node_id.to_string()),
        ];

        if let Some(sid) = space_id {
            clauses.push("space_id = ?".to_string());
            bind_vals.push(SqlVal::Text(sid.to_string()));
        }

        if let Some(op_codes) = ops
            && !op_codes.is_empty()
        {
            let placeholders = vec!["?"; op_codes.len()].join(", ");
            clauses.push(format!("op IN ({placeholders})"));
            for &op in op_codes {
                bind_vals.push(SqlVal::Integer(i64::from(op)));
            }
        }

        if let Some(cursor) = before_seq {
            clauses.push("seq_id < ?".to_string());
            bind_vals.push(SqlVal::Integer(cursor));
        }

        bind_vals.push(SqlVal::Integer(fetch_limit));

        let sql = format!(
            "SELECT seq_id, event_id, space_id, actor_id, op, payload_json, ts
             FROM event_log
             WHERE {}
             ORDER BY seq_id DESC
             LIMIT ?",
            clauses.join(" AND ")
        );

        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map(params_from_iter(bind_vals), parse_node_record_row)
            .map_err(|_| ErrCode::InternalError)?;

        let mut records = Vec::with_capacity(effective_limit.saturating_add(1));
        for item in rows {
            let parsed = item.map_err(|_| ErrCode::InternalError)??;
            records.push(parsed);
        }

        let has_more = records.len() > effective_limit;
        if has_more {
            records.truncate(effective_limit);
        }
        let next_before_seq = if has_more {
            records.last().map(|r| r.seq_id)
        } else {
            None
        };

        Ok(NodeRecordsResponse {
            node_id: node_id.to_string(),
            records,
            has_more,
            next_before_seq,
        })
    }

    /// Fetches a single memory card by `card_id` along with its linked `entity_ids`.
    pub fn get_card(&self, card_id: &str) -> Result<Option<MemoryCard>, ErrCode> {
        let row_opt = self
            .conn
            .query_row(
                "SELECT card_id, mem_scope, owner_id, mem_tier, pinned, summary,
                        source_event_ids_json, importance, heat_score, recall_count,
                        created_at, last_recalled_at
                 FROM memory_cards
                 WHERE card_id = ?1",
                params![card_id],
                parse_card_row,
            )
            .optional()
            .map_err(|_| ErrCode::InternalError)?;

        let Some(card_res) = row_opt else {
            return Ok(None);
        };
        let mut card = card_res?;
        card.entity_ids = self.load_entities_for_card(&card.card_id)?;
        Ok(Some(card))
    }

    /// Deletes a memory card by `card_id` (cascade-deleting `memory_card_entities`).
    pub fn delete_card(&mut self, card_id: &str) -> Result<(), ErrCode> {
        let affected = self
            .conn
            .execute(
                "DELETE FROM memory_cards WHERE card_id = ?1",
                params![card_id],
            )
            .map_err(|_| ErrCode::InternalError)?;
        if affected == 0 {
            return Err(ErrCode::MemCardNotFound);
        }
        Ok(())
    }

    /// Updates `mem_tier` and/or `pinned` on a card and returns the updated record.
    ///
    /// When unfreezing a `ColdArchive (2)` card back to `Hot (0)` or `Warm (1)`, lifts `heat_score`
    /// to at least the target tier's threshold so recalled relevance is restored immediately.
    pub fn update_card_tier_and_pin(
        &mut self,
        card_id: &str,
        mem_tier: Option<MemTier>,
        pinned: Option<bool>,
    ) -> Result<MemoryCard, ErrCode> {
        let mut card = self.get_card(card_id)?.ok_or(ErrCode::MemCardNotFound)?;
        let prev_tier = card.mem_tier;
        let next_tier = mem_tier.unwrap_or(prev_tier);
        let next_pinned = pinned.unwrap_or(card.pinned);

        let default_cfg = DecayConfig::default();
        let next_heat = if prev_tier == MemTier::ColdArchive && next_tier != MemTier::ColdArchive {
            match next_tier {
                MemTier::Hot => card.heat_score.max(default_cfg.hot_threshold),
                MemTier::Warm => card.heat_score.max(default_cfg.cold_threshold),
                MemTier::ColdArchive => card.heat_score,
            }
        } else {
            card.heat_score
        };

        self.conn
            .execute(
                "UPDATE memory_cards
                 SET mem_tier = ?1, pinned = ?2, heat_score = ?3
                 WHERE card_id = ?4",
                params![
                    i64::from(next_tier as u8),
                    i64::from(u8::from(next_pinned)),
                    f64::from(next_heat),
                    card_id,
                ],
            )
            .map_err(|_| ErrCode::InternalError)?;

        card.mem_tier = next_tier;
        card.pinned = next_pinned;
        card.heat_score = next_heat;
        Ok(card)
    }

    fn strip_leading_bracket_tag(summary: &str) -> &str {
        let mut s = summary.trim();
        for _ in 0..2 {
            if let Some(rest) = s.strip_prefix('[')
                && let Some(idx) = rest.find(']')
                && idx > 0
                && rest[..idx].chars().count() <= 24
            {
                s = rest[idx + 1..].trim();
            } else {
                break;
            }
        }
        s
    }

    fn normalized_card_fingerprint(summary: &str) -> String {
        Self::strip_leading_bracket_tag(summary)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
            .chars()
            .take(120)
            .collect()
    }

    fn summary_shingles(summary: &str) -> HashSet<String> {
        let cleaned = Self::strip_leading_bracket_tag(summary).to_lowercase();
        let mut shingles: HashSet<String> = HashSet::new();
        for tok in cleaned.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-')) {
            if tok.len() >= 2 {
                shingles.insert(tok.to_string());
            }
        }
        let mut cjk_run: Vec<char> = Vec::new();
        for ch in cleaned.chars().chain(std::iter::once(' ')) {
            if ('\u{4E00}'..='\u{9FFF}').contains(&ch) {
                cjk_run.push(ch);
            } else {
                if cjk_run.len() >= 2 {
                    for win in cjk_run.windows(2) {
                        let mut gram = String::with_capacity(6);
                        gram.push(win[0]);
                        gram.push(win[1]);
                        shingles.insert(gram);
                    }
                }
                cjk_run.clear();
            }
        }
        shingles
    }

    fn summary_similarity(a: &str, b: &str) -> f64 {
        let sa = Self::summary_shingles(a);
        let sb = Self::summary_shingles(b);
        if sa.is_empty() || sb.is_empty() {
            return 0.0;
        }
        let inter = sa.intersection(&sb).count();
        if inter == 0 {
            return 0.0;
        }
        let union = sa.len() + sb.len() - inter;
        let min_len = sa.len().min(sb.len());
        let jaccard = inter as f64 / union as f64;
        let containment = if min_len >= 6 {
            (inter as f64 / min_len as f64) * 0.85
        } else {
            0.0
        };
        jaccard.max(containment)
    }

    /// Writes `card`, or if an active card in the same `(mem_scope, owner_id)` already has the
    /// same normalized summary fingerprint or high semantic/lexical shingle overlap (`>= 0.55`),
    /// reinforces that existing card (`recall_count += 1`, heat/timestamp refresh, entity merge)
    /// instead of inserting a near-duplicate.
    /// Returns `(card_id, was_created)`.
    pub fn write_or_reinforce_card(&mut self, card: MemoryCard) -> Result<(String, bool), ErrCode> {
        const NEAR_DUP_SIMILARITY_THRESHOLD: f64 = 0.55;
        let target_fp = Self::normalized_card_fingerprint(&card.summary);
        if !target_fp.is_empty() {
            let existing =
                self.list_cards_admin(Some(card.mem_scope), Some(&card.owner_id), false)?;
            let matched = existing
                .iter()
                .find(|c| Self::normalized_card_fingerprint(&c.summary) == target_fp)
                .cloned()
                .or_else(|| {
                    existing
                        .into_iter()
                        .map(|c| {
                            let sim = Self::summary_similarity(&c.summary, &card.summary);
                            (sim, c)
                        })
                        .filter(|(sim, _)| *sim >= NEAR_DUP_SIMILARITY_THRESHOLD)
                        .max_by(|a, b| a.0.total_cmp(&b.0))
                        .map(|(_, c)| c)
                });
            if let Some(matched) = matched {
                let next_recall = matched.recall_count.saturating_add(1);
                let next_heat = matched
                    .heat_score
                    .max(card.importance.clamp(0.0, 1.0))
                    .clamp(0.65, 1.0);
                let now_ts = card.created_at.max(matched.last_recalled_at);
                let _ = self.conn.execute(
                    "UPDATE memory_cards
                     SET recall_count = ?1,
                         heat_score = ?2,
                         last_recalled_at = ?3,
                         mem_tier = CASE WHEN mem_tier = 2 THEN 1 ELSE mem_tier END
                     WHERE card_id = ?4",
                    params![
                        i64::from(next_recall),
                        f64::from(next_heat),
                        now_ts,
                        matched.card_id
                    ],
                );
                for ent in &card.entity_ids {
                    let trimmed = ent.trim();
                    if !trimmed.is_empty() {
                        let _ = self.conn.execute(
                            "INSERT OR IGNORE INTO memory_card_entities (card_id, entity_id) VALUES (?1, ?2)",
                            params![matched.card_id, trimmed],
                        );
                    }
                }
                return Ok((matched.card_id, false));
            }
        }
        let id = self.write_card(card)?;
        Ok((id, true))
    }

    /// Lists memory cards for Admin/Client audit queries with optional scope/owner/cold filters.
    pub fn list_cards_admin(
        &self,
        scope: Option<MemScope>,
        owner_id: Option<&str>,
        include_cold: bool,
    ) -> Result<Vec<MemoryCard>, ErrCode> {
        let mut clauses: Vec<String> = Vec::new();
        let mut bind_vals: Vec<SqlVal> = Vec::new();

        if let Some(sc) = scope {
            clauses.push("mem_scope = ?".to_string());
            bind_vals.push(SqlVal::Integer(i64::from(sc as u8)));
        }
        if let Some(owner) = owner_id {
            clauses.push("owner_id = ?".to_string());
            bind_vals.push(SqlVal::Text(owner.to_string()));
        }
        if !include_cold {
            clauses.push("mem_tier != 2".to_string());
        }

        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };

        let sql = format!(
            "SELECT card_id, mem_scope, owner_id, mem_tier, pinned, summary,
                    source_event_ids_json, importance, heat_score, recall_count,
                    created_at, last_recalled_at
             FROM memory_cards
             {where_sql}
             ORDER BY heat_score DESC, last_recalled_at DESC, card_id ASC"
        );

        self.query_cards_with_entities(&sql, bind_vals)
    }

    /// Runs a pure 0-Token mathematical decay sweep updating `heat_score` and `mem_tier (0->1->2)`
    /// for all non-pinned cards.
    pub fn run_decay_sweep(&mut self, now_ts: i64, cfg: DecayConfig) -> Result<u32, ErrCode> {
        let candidates: Vec<(String, f32, u32, i64, i64)> = {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT card_id, importance, recall_count, created_at, last_recalled_at
                     FROM memory_cards
                     WHERE pinned = 0",
                )
                .map_err(|_| ErrCode::InternalError)?;
            let rows = stmt
                .query_map([], |row| {
                    let card_id: String = row.get(0)?;
                    let importance: f64 = row.get(1)?;
                    let recall_count: i64 = row.get(2)?;
                    let created_at: i64 = row.get(3)?;
                    let last_recalled_at: i64 = row.get(4)?;
                    Ok((
                        card_id,
                        importance as f32,
                        u32::try_from(recall_count.max(0)).unwrap_or(u32::MAX),
                        created_at,
                        last_recalled_at,
                    ))
                })
                .map_err(|_| ErrCode::InternalError)?;
            let mut list = Vec::new();
            for item in rows {
                list.push(item.map_err(|_| ErrCode::InternalError)?);
            }
            list
        };

        let tx = self
            .conn
            .transaction()
            .map_err(|_| ErrCode::InternalError)?;
        let mut updated: u32 = 0;
        {
            let mut update_stmt = tx
                .prepare(
                    "UPDATE memory_cards
                     SET heat_score = ?1, mem_tier = ?2
                     WHERE card_id = ?3",
                )
                .map_err(|_| ErrCode::InternalError)?;

            for (card_id, importance, recall_count, created_at, last_recalled_at) in candidates {
                let ref_ts = last_recalled_at.max(created_at);
                let elapsed_secs = now_ts.saturating_sub(ref_ts).max(0);
                let new_heat = compute_heat_score(importance, elapsed_secs, recall_count, cfg);
                let new_tier = classify_tier(new_heat, false, cfg);
                update_stmt
                    .execute(params![
                        f64::from(new_heat),
                        i64::from(new_tier as u8),
                        card_id,
                    ])
                    .map_err(|_| ErrCode::InternalError)?;
                updated = updated.saturating_add(1);
            }
        }
        tx.commit().map_err(|_| ErrCode::InternalError)?;

        // Gently decay stale weak synapses (untouched > 7 days) and prune near-zero links.
        let stale_cutoff = now_ts.saturating_sub(7 * 86_400);
        let _ = self.conn.execute(
            "UPDATE memory_synapses
             SET weight = weight * 0.94
             WHERE updated_at < ?1",
            params![stale_cutoff],
        );
        let _ = self
            .conn
            .execute("DELETE FROM memory_synapses WHERE weight < 0.08", []);

        Ok(updated)
    }

    /// Strengthens a bidirectional Hebbian synapse between two cards owned by `owner_node_id`.
    pub fn upsert_synapse(
        &mut self,
        owner_node_id: &str,
        src_card_id: &str,
        dst_card_id: &str,
        delta: f32,
        kind: &str,
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        let owner = owner_node_id.trim();
        let src = src_card_id.trim();
        let dst = dst_card_id.trim();
        if owner.is_empty() || src.is_empty() || dst.is_empty() || src == dst {
            return Ok(());
        }
        let clamped_delta = f64::from(delta.clamp(0.05, 1.0));
        let tx = self
            .conn
            .transaction()
            .map_err(|_| ErrCode::InternalError)?;
        for (a, b) in [(src, dst), (dst, src)] {
            tx.execute(
                "INSERT INTO memory_synapses (owner_node_id, src_card_id, dst_card_id, weight, kind, updated_at)
                 VALUES (?1, ?2, ?3, MIN(1.0, ?4), ?5, ?6)
                 ON CONFLICT(owner_node_id, src_card_id, dst_card_id) DO UPDATE SET
                     weight = MIN(1.0, memory_synapses.weight + ?4 * (1.0 - memory_synapses.weight)),
                     kind = excluded.kind,
                     updated_at = excluded.updated_at",
                params![owner, a, b, clamped_delta, kind, now_ts],
            )
            .map_err(|_| ErrCode::InternalError)?;
        }
        tx.commit().map_err(|_| ErrCode::InternalError)?;
        Ok(())
    }

    /// Lists undirected Hebbian synapses (canonicalized so `src_card_id < dst_card_id`) for
    /// audit / visualization endpoints, ordered by descending weight and recency.
    pub fn list_synapses(
        &self,
        owner_node_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<MemorySynapseRecord>, ErrCode> {
        let capped = i64::try_from(limit.clamp(1, 2_000)).unwrap_or(800);
        let mut out = Vec::new();
        if let Some(owner) = owner_node_id.map(str::trim).filter(|s| !s.is_empty()) {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT owner_node_id, src_card_id, dst_card_id, weight, kind, updated_at
                     FROM memory_synapses
                     WHERE owner_node_id = ?1
                       AND weight >= 0.08
                       AND src_card_id < dst_card_id
                     ORDER BY weight DESC, updated_at DESC
                     LIMIT ?2",
                )
                .map_err(|_| ErrCode::InternalError)?;
            let rows = stmt
                .query_map(params![owner, capped], |row| {
                    Ok(MemorySynapseRecord {
                        owner_node_id: row.get(0)?,
                        src_card_id: row.get(1)?,
                        dst_card_id: row.get(2)?,
                        weight: row.get::<_, f64>(3)? as f32,
                        kind: row.get(4)?,
                        updated_at: row.get(5)?,
                    })
                })
                .map_err(|_| ErrCode::InternalError)?;
            for item in rows {
                out.push(item.map_err(|_| ErrCode::InternalError)?);
            }
        } else {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT owner_node_id, src_card_id, dst_card_id, weight, kind, updated_at
                     FROM memory_synapses
                     WHERE weight >= 0.08
                       AND src_card_id < dst_card_id
                     ORDER BY weight DESC, updated_at DESC
                     LIMIT ?1",
                )
                .map_err(|_| ErrCode::InternalError)?;
            let rows = stmt
                .query_map(params![capped], |row| {
                    Ok(MemorySynapseRecord {
                        owner_node_id: row.get(0)?,
                        src_card_id: row.get(1)?,
                        dst_card_id: row.get(2)?,
                        weight: row.get::<_, f64>(3)? as f32,
                        kind: row.get(4)?,
                        updated_at: row.get(5)?,
                    })
                })
                .map_err(|_| ErrCode::InternalError)?;
            for item in rows {
                out.push(item.map_err(|_| ErrCode::InternalError)?);
            }
        }
        Ok(out)
    }

    /// Loads the weighted Hebbian synaptic adjacency list for a single agent's hippocampus.
    pub fn load_synapses_for_node(
        &self,
        owner_node_id: &str,
    ) -> Result<HashMap<String, Vec<(String, f32)>>, ErrCode> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT src_card_id, dst_card_id, weight
                 FROM memory_synapses
                 WHERE owner_node_id = ?1 AND weight >= 0.08",
            )
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map(params![owner_node_id], |row| {
                let src: String = row.get(0)?;
                let dst: String = row.get(1)?;
                let weight: f64 = row.get(2)?;
                Ok((src, dst, weight as f32))
            })
            .map_err(|_| ErrCode::InternalError)?;
        let mut graph: HashMap<String, Vec<(String, f32)>> = HashMap::new();
        for item in rows {
            let (src, dst, w) = item.map_err(|_| ErrCode::InternalError)?;
            graph.entry(src).or_default().push((dst, w));
        }
        Ok(graph)
    }

    /// Executes bounded 0-Token associative recall (backward-compatible wrapper around
    /// [`SqliteMemoryStore::recall_hippocampal`]).
    #[allow(clippy::too_many_arguments)]
    pub fn recall_associative(
        &mut self,
        node_id: &str,
        active_space_id: Option<&str>,
        query: &str,
        scopes: &[MemScope],
        max_tokens: u32,
        include_cold: bool,
        now_ts: i64,
    ) -> Result<Vec<MemoryCard>, ErrCode> {
        self.recall_hippocampal(
            node_id,
            active_space_id,
            &[],
            query,
            scopes,
            max_tokens,
            include_cold,
            now_ts,
        )
    }

    /// Full hippocampal associative recall:
    /// 1. Enforces strict scope isolation and cold exclusion.
    /// 2. Computes CJK/EN BM25 + optional cosine relevance + place/social context weighting.
    /// 3. Spreads activation 2 hops across the agent's Hebbian `memory_synapses` & shared entities.
    /// 4. Applies strict noise gating + hard `max_tokens` truncation.
    /// 5. Reconsolidates recalled cards (bumping `recall_count`, `last_recalled_at`, reinforced
    ///    `heat_score`) and strengthens Hebbian co-recall synapses between them.
    #[allow(clippy::too_many_arguments)]
    pub fn recall_hippocampal(
        &mut self,
        node_id: &str,
        active_space_id: Option<&str>,
        participant_ids: &[String],
        query: &str,
        scopes: &[MemScope],
        max_tokens: u32,
        include_cold: bool,
        now_ts: i64,
    ) -> Result<Vec<MemoryCard>, ErrCode> {
        self.recall_hippocampal_with_limits(
            node_id,
            active_space_id,
            participant_ids,
            query,
            scopes,
            max_tokens,
            usize::MAX,
            include_cold,
            now_ts,
        )
    }

    /// Full hippocampal associative recall enforcing both `max_tokens` and `max_cards` caps.
    #[allow(clippy::too_many_arguments)]
    pub fn recall_hippocampal_with_limits(
        &mut self,
        node_id: &str,
        active_space_id: Option<&str>,
        participant_ids: &[String],
        query: &str,
        scopes: &[MemScope],
        max_tokens: u32,
        max_cards: usize,
        include_cold: bool,
        now_ts: i64,
    ) -> Result<Vec<MemoryCard>, ErrCode> {
        if max_tokens == 0 || max_cards == 0 {
            return Ok(Vec::new());
        }

        let candidates = self.list_accessible(node_id, active_space_id, scopes, include_cold)?;
        let synapses = self.load_synapses_for_node(node_id).unwrap_or_default();
        let ctx = crate::recall::RecallContext {
            active_space_id,
            participant_ids,
            synapses: if synapses.is_empty() {
                None
            } else {
                Some(&synapses)
            },
        };
        let mut recalled = if let Some(ref embedder) = self.embedder
            && !query.trim().is_empty()
        {
            let query_vec = embedder.embed(query).ok();
            let card_vecs = if query_vec.is_some() {
                self.load_embeddings_bulk(&candidates)?
            } else {
                HashMap::new()
            };
            crate::recall::rank_and_truncate_hippocampal_with_limits(
                candidates,
                query,
                query_vec.as_deref(),
                &card_vecs,
                &ctx,
                max_tokens,
                max_cards,
            )
        } else {
            let empty_vecs = HashMap::new();
            crate::recall::rank_and_truncate_hippocampal_with_limits(
                candidates,
                query,
                None,
                &empty_vecs,
                &ctx,
                max_tokens,
                max_cards,
            )
        };
        if recalled.is_empty() {
            return Ok(recalled);
        }

        let decay_cfg = DecayConfig::default();
        let tx = self
            .conn
            .transaction()
            .map_err(|_| ErrCode::InternalError)?;
        {
            let mut bump_stmt = tx
                .prepare(
                    "UPDATE memory_cards
                     SET recall_count = recall_count + 1,
                         last_recalled_at = ?1,
                         heat_score = ?2,
                         mem_tier = ?3
                     WHERE card_id = ?4",
                )
                .map_err(|_| ErrCode::InternalError)?;
            for card in &mut recalled {
                let next_count = card.recall_count.saturating_add(1);
                let reinforced_heat = (card.heat_score.max(card.importance) + 0.06).min(1.0);
                let next_tier = classify_tier(reinforced_heat, card.pinned, decay_cfg);
                bump_stmt
                    .execute(params![
                        now_ts,
                        f64::from(reinforced_heat),
                        i64::from(next_tier as u8),
                        card.card_id,
                    ])
                    .map_err(|_| ErrCode::InternalError)?;
                card.recall_count = next_count;
                card.last_recalled_at = now_ts;
                card.heat_score = reinforced_heat;
                card.mem_tier = next_tier;
            }
        }
        tx.commit().map_err(|_| ErrCode::InternalError)?;

        // Hebbian co-recall strengthening between co-activated private cards.
        let private_ids: Vec<String> = recalled
            .iter()
            .filter(|c| c.mem_scope == MemScope::Private && c.owner_id == node_id)
            .map(|c| c.card_id.clone())
            .collect();
        for i in 0..private_ids.len() {
            for j in (i + 1)..private_ids.len() {
                let _ = self.upsert_synapse(
                    node_id,
                    &private_ids[i],
                    &private_ids[j],
                    0.12,
                    "co_recall",
                    now_ts,
                );
            }
        }

        Ok(recalled)
    }

    fn query_cards_with_entities(
        &self,
        sql: &str,
        bind_vals: Vec<SqlVal>,
    ) -> Result<Vec<MemoryCard>, ErrCode> {
        let mut stmt = self.conn.prepare(sql).map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map(params_from_iter(bind_vals), parse_card_row)
            .map_err(|_| ErrCode::InternalError)?;

        let mut cards = Vec::new();
        for item in rows {
            cards.push(item.map_err(|_| ErrCode::InternalError)??);
        }

        if cards.is_empty() {
            return Ok(cards);
        }

        let entities_map = self.load_entities_bulk(&cards)?;
        for card in &mut cards {
            if let Some(ents) = entities_map.get(&card.card_id) {
                card.entity_ids = ents.clone();
            }
        }
        Ok(cards)
    }

    fn load_entities_for_card(&self, card_id: &str) -> Result<Vec<String>, ErrCode> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT entity_id
                 FROM memory_card_entities
                 WHERE card_id = ?1
                 ORDER BY entity_id ASC",
            )
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map(params![card_id], |row| row.get::<_, String>(0))
            .map_err(|_| ErrCode::InternalError)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|_| ErrCode::InternalError)?);
        }
        Ok(out)
    }

    fn load_entities_bulk(
        &self,
        cards: &[MemoryCard],
    ) -> Result<HashMap<String, Vec<String>>, ErrCode> {
        let placeholders = vec!["?"; cards.len()].join(", ");
        let sql = format!(
            "SELECT card_id, entity_id
             FROM memory_card_entities
             WHERE card_id IN ({placeholders})
             ORDER BY card_id ASC, entity_id ASC"
        );
        let bind_vals: Vec<SqlVal> = cards
            .iter()
            .map(|c| SqlVal::Text(c.card_id.clone()))
            .collect();

        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map(params_from_iter(bind_vals), |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|_| ErrCode::InternalError)?;

        let mut map: HashMap<String, Vec<String>> = HashMap::new();
        for item in rows {
            let (card_id, entity_id) = item.map_err(|_| ErrCode::InternalError)?;
            map.entry(card_id).or_default().push(entity_id);
        }
        Ok(map)
    }

    /// Upserts a directional peer relation impression (`source_node_id -> target_node_id`).
    pub fn upsert_relation(&mut self, rel: &RelationImpression) -> Result<(), ErrCode> {
        if rel.source_node_id.trim().is_empty()
            || rel.target_node_id.trim().is_empty()
            || !rel.affinity.is_finite()
        {
            return Err(ErrCode::InvalidPayload);
        }
        self.conn
            .execute(
                "INSERT INTO node_relations (
                    source_node_id, target_node_id, affinity, note, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(source_node_id, target_node_id) DO UPDATE SET
                    affinity = excluded.affinity,
                    note = excluded.note,
                    updated_at = excluded.updated_at",
                params![
                    rel.source_node_id,
                    rel.target_node_id,
                    f64::from(rel.affinity),
                    rel.note,
                    rel.updated_at,
                ],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(())
    }

    /// Inserts or updates a persistent [`ScheduledTask`] (explicit start time + owner agent).
    pub fn upsert_scheduled_task(&mut self, task: &ScheduledTask) -> Result<(), ErrCode> {
        if task.task_id.trim().is_empty()
            || task.space_id.trim().is_empty()
            || task.owner_node_id.trim().is_empty()
            || task.created_by.trim().is_empty()
            || task.content.trim().is_empty()
        {
            return Err(ErrCode::InvalidPayload);
        }
        let repeat_i64 = i64::try_from(task.repeat_interval_sec).unwrap_or(i64::MAX);
        self.conn
            .execute(
                "INSERT INTO scheduled_tasks (
                    task_id, space_id, owner_node_id, created_by, content,
                    start_at_ts, repeat_interval_sec, enabled, last_run_ts, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(task_id) DO UPDATE SET
                    space_id = excluded.space_id,
                    owner_node_id = excluded.owner_node_id,
                    content = excluded.content,
                    start_at_ts = excluded.start_at_ts,
                    repeat_interval_sec = excluded.repeat_interval_sec,
                    enabled = excluded.enabled,
                    last_run_ts = excluded.last_run_ts",
                params![
                    task.task_id,
                    task.space_id,
                    task.owner_node_id,
                    task.created_by,
                    task.content,
                    task.start_at_ts,
                    repeat_i64,
                    i64::from(u8::from(task.enabled)),
                    task.last_run_ts,
                    task.created_at,
                ],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(())
    }

    /// Lists all persisted [`ScheduledTask`] entries ordered by `start_at_ts ASC, task_id ASC`.
    pub fn list_scheduled_tasks(&self) -> Result<Vec<ScheduledTask>, ErrCode> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT task_id, space_id, owner_node_id, created_by, content,
                        start_at_ts, repeat_interval_sec, enabled, last_run_ts, created_at
                 FROM scheduled_tasks
                 ORDER BY start_at_ts ASC, task_id ASC",
            )
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map([], |row| {
                let repeat_raw: i64 = row.get(6)?;
                let enabled_raw: i64 = row.get(7)?;
                Ok(ScheduledTask {
                    task_id: row.get(0)?,
                    space_id: row.get(1)?,
                    owner_node_id: row.get(2)?,
                    created_by: row.get(3)?,
                    content: row.get(4)?,
                    start_at_ts: row.get(5)?,
                    repeat_interval_sec: u64::try_from(repeat_raw.max(0)).unwrap_or(0),
                    enabled: enabled_raw != 0,
                    last_run_ts: row.get(8)?,
                    created_at: row.get(9)?,
                })
            })
            .map_err(|_| ErrCode::InternalError)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|_| ErrCode::InternalError)?);
        }
        Ok(out)
    }

    /// Deletes a scheduled task by `task_id`, returning `true` if a row was removed.
    pub fn delete_scheduled_task(&mut self, task_id: &str) -> Result<bool, ErrCode> {
        let affected = self
            .conn
            .execute(
                "DELETE FROM scheduled_tasks WHERE task_id = ?1",
                params![task_id],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(affected > 0)
    }

    /// Persists a node's [`SecurityPolicy`] in SQLite WAL.
    pub fn upsert_node_security_policy(
        &mut self,
        node_id: &str,
        policy: &SecurityPolicy,
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        if node_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let json_str = serde_json::to_string(policy).map_err(|_| ErrCode::InvalidPayload)?;
        self.conn
            .execute(
                "INSERT INTO node_policies (node_id, security_json, pricing_json, updated_at)
                 VALUES (?1, ?2, NULL, ?3)
                 ON CONFLICT(node_id) DO UPDATE SET
                    security_json = excluded.security_json,
                    updated_at = excluded.updated_at",
                params![node_id, json_str, now_ts],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(())
    }

    /// Persists a node's [`NodePricing`] rate card in SQLite WAL.
    pub fn upsert_node_pricing(
        &mut self,
        node_id: &str,
        pricing: &NodePricing,
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        if node_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let json_str = serde_json::to_string(pricing).map_err(|_| ErrCode::InvalidPayload)?;
        self.conn
            .execute(
                "INSERT INTO node_policies (node_id, security_json, pricing_json, updated_at)
                 VALUES (?1, NULL, ?2, ?3)
                 ON CONFLICT(node_id) DO UPDATE SET
                    pricing_json = excluded.pricing_json,
                    updated_at = excluded.updated_at",
                params![node_id, json_str, now_ts],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(())
    }

    /// Loads all persisted per-node security policies and pricing tables for hydration on Hub restart.
    #[allow(clippy::type_complexity)]
    pub fn load_all_node_policies(
        &self,
    ) -> Result<Vec<(String, Option<SecurityPolicy>, Option<NodePricing>)>, ErrCode> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT node_id, security_json, pricing_json
                 FROM node_policies
                 ORDER BY node_id ASC",
            )
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(|_| ErrCode::InternalError)?;

        let mut out = Vec::new();
        for item in rows {
            let (node_id, sec_raw, price_raw) = item.map_err(|_| ErrCode::InternalError)?;
            let security = match sec_raw {
                Some(s) => Some(serde_json::from_str(&s).map_err(|_| ErrCode::InternalError)?),
                None => None,
            };
            let pricing = match price_raw {
                Some(s) => Some(serde_json::from_str(&s).map_err(|_| ErrCode::InternalError)?),
                None => None,
            };
            out.push((node_id, security, pricing));
        }
        Ok(out)
    }

    /// Returns `true` if `content_hash` has already been synced for `node_id` (idempotent push dedup).
    pub fn has_private_sync_hash(
        &self,
        node_id: &str,
        content_hash: &str,
    ) -> Result<bool, ErrCode> {
        let exists: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM private_sync_hashes WHERE node_id = ?1 AND content_hash = ?2",
                params![node_id, content_hash],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| ErrCode::InternalError)?;
        Ok(exists.is_some())
    }

    /// Records a synced `(node_id, content_hash) -> card_id` mapping for idempotent private sync.
    pub fn record_private_sync_hash(
        &mut self,
        node_id: &str,
        content_hash: &str,
        card_id: &str,
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO private_sync_hashes (node_id, content_hash, card_id, synced_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![node_id, content_hash, card_id, now_ts],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(())
    }

    /// Lists content hashes of previously synced private cards for `node_id` that have since been
    /// deleted or frozen (`ColdArchive`) in cloud Hub, enabling anti-resurrection and local mirror pruning.
    pub fn list_revoked_private_sync_hashes(&self, node_id: &str) -> Result<Vec<String>, ErrCode> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT h.content_hash
                 FROM private_sync_hashes h
                 LEFT JOIN memory_cards c ON c.card_id = h.card_id
                 WHERE h.node_id = ?1
                   AND (c.card_id IS NULL OR c.mem_tier = 2)
                 ORDER BY h.synced_at DESC
                 LIMIT 500",
            )
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map(params![node_id], |row| row.get::<_, String>(0))
            .map_err(|_| ErrCode::InternalError)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|_| ErrCode::InternalError)?);
        }
        Ok(out)
    }

    /// Lists active (`Hot`/`Warm`) private memory cards for `node_id` strictly newer than `since_ts`,
    /// ordered deterministically by `(created_at ASC, card_id ASC)`.
    pub fn list_private_cards_since(
        &self,
        node_id: &str,
        since_ts: i64,
    ) -> Result<Vec<MemoryCard>, ErrCode> {
        let mut cards = self.list_accessible(node_id, None, &[MemScope::Private], false)?;
        cards.retain(|c| c.created_at > since_ts);
        cards.sort_by(|a, b| {
            a.created_at
                .cmp(&b.created_at)
                .then_with(|| a.card_id.cmp(&b.card_id))
        });
        Ok(cards)
    }

    /// Inserts or updates a persistent [`GoalRecord`] in SQLite WAL.
    pub fn upsert_goal(&mut self, goal: &GoalRecord) -> Result<(), ErrCode> {
        if goal.goal_id.trim().is_empty()
            || goal.space_id.trim().is_empty()
            || goal.objective.trim().is_empty()
        {
            return Err(ErrCode::InvalidPayload);
        }
        self.conn
            .execute(
                "INSERT INTO goals (
                    goal_id, space_id, created_by, objective, acceptance_criteria,
                    status_code, max_retries, distilled_card_id, created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(goal_id) DO UPDATE SET
                    objective = excluded.objective,
                    acceptance_criteria = excluded.acceptance_criteria,
                    status_code = excluded.status_code,
                    max_retries = excluded.max_retries,
                    distilled_card_id = excluded.distilled_card_id,
                    updated_at = excluded.updated_at",
                params![
                    goal.goal_id,
                    goal.space_id,
                    goal.created_by,
                    goal.objective,
                    goal.acceptance_criteria,
                    i64::from(goal.status as u8),
                    i64::from(goal.max_retries),
                    goal.distilled_card_id,
                    goal.created_at,
                    goal.updated_at,
                ],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(())
    }

    /// Loads a single [`GoalRecord`] by `goal_id`.
    pub fn get_goal(&self, goal_id: &str) -> Result<Option<GoalRecord>, ErrCode> {
        let row = self
            .conn
            .query_row(
                "SELECT goal_id, space_id, created_by, objective, acceptance_criteria,
                        status_code, max_retries, distilled_card_id, created_at, updated_at
                 FROM goals
                 WHERE goal_id = ?1",
                params![goal_id],
                parse_goal_row,
            )
            .optional()
            .map_err(|_| ErrCode::InternalError)?;
        row.transpose()
    }

    /// Lists persistent [`GoalRecord`] entries, optionally filtered by `space_id`.
    pub fn list_goals(&self, space_id: Option<&str>) -> Result<Vec<GoalRecord>, ErrCode> {
        let mut out = Vec::new();
        if let Some(sid) = space_id {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT goal_id, space_id, created_by, objective, acceptance_criteria,
                            status_code, max_retries, distilled_card_id, created_at, updated_at
                     FROM goals
                     WHERE space_id = ?1
                     ORDER BY created_at ASC, goal_id ASC",
                )
                .map_err(|_| ErrCode::InternalError)?;
            let rows = stmt
                .query_map(params![sid], parse_goal_row)
                .map_err(|_| ErrCode::InternalError)?;
            for item in rows {
                out.push(item.map_err(|_| ErrCode::InternalError)??);
            }
        } else {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT goal_id, space_id, created_by, objective, acceptance_criteria,
                            status_code, max_retries, distilled_card_id, created_at, updated_at
                     FROM goals
                     ORDER BY created_at ASC, goal_id ASC",
                )
                .map_err(|_| ErrCode::InternalError)?;
            let rows = stmt
                .query_map([], parse_goal_row)
                .map_err(|_| ErrCode::InternalError)?;
            for item in rows {
                out.push(item.map_err(|_| ErrCode::InternalError)??);
            }
        }
        Ok(out)
    }

    /// Inserts or updates a persistent [`SubtaskRecord`] in SQLite WAL.
    pub fn upsert_subtask(&mut self, subtask: &SubtaskRecord) -> Result<(), ErrCode> {
        if subtask.subtask_id.trim().is_empty()
            || subtask.goal_id.trim().is_empty()
            || subtask.content.trim().is_empty()
        {
            return Err(ErrCode::InvalidPayload);
        }
        // Never allow an upsert to silently overwrite a subtask owned by a different goal.
        let existing_goal: Option<String> = self
            .conn
            .query_row(
                "SELECT goal_id FROM goal_subtasks WHERE subtask_id = ?1",
                params![subtask.subtask_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| ErrCode::InternalError)?;
        if let Some(ref prev_goal) = existing_goal
            && prev_goal != &subtask.goal_id
        {
            return Err(ErrCode::InvalidPayload);
        }
        let depends_json =
            serde_json::to_string(&subtask.depends_on).map_err(|_| ErrCode::InvalidPayload)?;
        let required_caps_json =
            serde_json::to_string(&subtask.required_caps).map_err(|_| ErrCode::InvalidPayload)?;
        let resource_locks_json =
            serde_json::to_string(&subtask.resource_locks).map_err(|_| ErrCode::InvalidPayload)?;
        let reasoning_effort_raw: Option<i64> =
            subtask.reasoning_effort.map(|e| i64::from(e as u8));
        self.conn
            .execute(
                "INSERT INTO goal_subtasks (
                    subtask_id, goal_id, space_id, owner_node_id, verifier_node_id,
                    depends_on_json, required_caps_json, resource_locks_json, reasoning_effort,
                    content, status_code, retries, max_retries,
                    active_turn_id, last_feedback, result_summary,
                    wait_until_ts, wait_reason, checkpoint, wait_hold_locks,
                    created_at, updated_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)
                 ON CONFLICT(subtask_id) DO UPDATE SET
                    owner_node_id = excluded.owner_node_id,
                    verifier_node_id = excluded.verifier_node_id,
                    depends_on_json = excluded.depends_on_json,
                    required_caps_json = excluded.required_caps_json,
                    resource_locks_json = excluded.resource_locks_json,
                    reasoning_effort = excluded.reasoning_effort,
                    content = excluded.content,
                    status_code = excluded.status_code,
                    retries = excluded.retries,
                    max_retries = excluded.max_retries,
                    active_turn_id = excluded.active_turn_id,
                    last_feedback = excluded.last_feedback,
                    result_summary = excluded.result_summary,
                    wait_until_ts = excluded.wait_until_ts,
                    wait_reason = excluded.wait_reason,
                    checkpoint = excluded.checkpoint,
                    wait_hold_locks = excluded.wait_hold_locks,
                    updated_at = excluded.updated_at",
                params![
                    subtask.subtask_id,
                    subtask.goal_id,
                    subtask.space_id,
                    subtask.owner_node_id,
                    subtask.verifier_node_id,
                    depends_json,
                    required_caps_json,
                    resource_locks_json,
                    reasoning_effort_raw,
                    subtask.content,
                    i64::from(subtask.status as u8),
                    i64::from(subtask.retries),
                    i64::from(subtask.max_retries),
                    subtask.active_turn_id,
                    subtask.last_feedback,
                    subtask.result_summary,
                    subtask.wait_until_ts,
                    subtask.wait_reason,
                    subtask.checkpoint,
                    i64::from(subtask.wait_hold_locks),
                    subtask.created_at,
                    subtask.updated_at,
                ],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(())
    }

    /// Loads a single [`SubtaskRecord`] by `subtask_id`.
    pub fn get_subtask(&self, subtask_id: &str) -> Result<Option<SubtaskRecord>, ErrCode> {
        let row = self
            .conn
            .query_row(
                "SELECT subtask_id, goal_id, space_id, owner_node_id, verifier_node_id,
                        depends_on_json, content, status_code, retries, max_retries,
                        active_turn_id, last_feedback, result_summary, created_at, updated_at,
                        required_caps_json, resource_locks_json, reasoning_effort,
                        wait_until_ts, wait_reason, checkpoint, wait_hold_locks
                 FROM goal_subtasks
                 WHERE subtask_id = ?1",
                params![subtask_id],
                parse_subtask_row,
            )
            .optional()
            .map_err(|_| ErrCode::InternalError)?;
        row.transpose()
    }

    /// Lists all subtasks belonging to `goal_id` in deterministic creation order.
    pub fn list_subtasks_for_goal(&self, goal_id: &str) -> Result<Vec<SubtaskRecord>, ErrCode> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT subtask_id, goal_id, space_id, owner_node_id, verifier_node_id,
                        depends_on_json, content, status_code, retries, max_retries,
                        active_turn_id, last_feedback, result_summary, created_at, updated_at,
                        required_caps_json, resource_locks_json, reasoning_effort,
                        wait_until_ts, wait_reason, checkpoint, wait_hold_locks
                 FROM goal_subtasks
                 WHERE goal_id = ?1
                 ORDER BY created_at ASC, subtask_id ASC",
            )
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map(params![goal_id], parse_subtask_row)
            .map_err(|_| ErrCode::InternalError)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|_| ErrCode::InternalError)??);
        }
        Ok(out)
    }

    /// Lists all subtasks across all goals in deterministic order.
    pub fn list_all_subtasks(&self) -> Result<Vec<SubtaskRecord>, ErrCode> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT subtask_id, goal_id, space_id, owner_node_id, verifier_node_id,
                        depends_on_json, content, status_code, retries, max_retries,
                        active_turn_id, last_feedback, result_summary, created_at, updated_at,
                        required_caps_json, resource_locks_json, reasoning_effort,
                        wait_until_ts, wait_reason, checkpoint, wait_hold_locks
                 FROM goal_subtasks
                 ORDER BY created_at ASC, subtask_id ASC",
            )
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map([], parse_subtask_row)
            .map_err(|_| ErrCode::InternalError)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|_| ErrCode::InternalError)??);
        }
        Ok(out)
    }

    /// Lists all peer relation impressions authored by `source_node_id` in deterministic order.
    pub fn list_relations(&self, source_node_id: &str) -> Result<Vec<RelationImpression>, ErrCode> {
        if source_node_id.trim().is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = self
            .conn
            .prepare(
                "SELECT source_node_id, target_node_id, affinity, note, updated_at
                 FROM node_relations
                 WHERE source_node_id = ?1
                 ORDER BY target_node_id ASC",
            )
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map(params![source_node_id], parse_relation_row)
            .map_err(|_| ErrCode::InternalError)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|_| ErrCode::InternalError)?);
        }
        Ok(out)
    }

    /// Lists relation impressions from `source_node_id` strictly filtered to `target_ids`
    /// (0-Token co-located space peer lookup).
    pub fn list_relations_for_targets(
        &self,
        source_node_id: &str,
        target_ids: &[String],
    ) -> Result<Vec<RelationImpression>, ErrCode> {
        if source_node_id.trim().is_empty() || target_ids.is_empty() {
            return Ok(Vec::new());
        }
        let filtered: Vec<&str> = target_ids
            .iter()
            .map(String::as_str)
            .filter(|id| !id.trim().is_empty())
            .collect();
        if filtered.is_empty() {
            return Ok(Vec::new());
        }

        let placeholders = vec!["?"; filtered.len()].join(", ");
        let sql = format!(
            "SELECT source_node_id, target_node_id, affinity, note, updated_at
             FROM node_relations
             WHERE source_node_id = ? AND target_node_id IN ({placeholders})
             ORDER BY target_node_id ASC"
        );
        let mut bind_vals = Vec::with_capacity(1 + filtered.len());
        bind_vals.push(SqlVal::Text(source_node_id.to_string()));
        for target in filtered {
            bind_vals.push(SqlVal::Text(target.to_string()));
        }

        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map(params_from_iter(bind_vals), parse_relation_row)
            .map_err(|_| ErrCode::InternalError)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|_| ErrCode::InternalError)?);
        }
        Ok(out)
    }

    /// Persists a new `EvolutionProposal` (generating a deterministic `proposal_id` if empty).
    pub fn create_proposal(
        &mut self,
        mut proposal: EvolutionProposal,
    ) -> Result<EvolutionProposal, ErrCode> {
        if proposal.node_id.trim().is_empty() || proposal.proposed_essence.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        if proposal.proposal_id.trim().is_empty() {
            let seq = self.proposal_seq.fetch_add(1, Ordering::Relaxed);
            proposal.proposal_id = format!("ep_{}_{}", proposal.created_at.max(0), seq);
        }
        let source_cards_json = serde_json::to_string(&proposal.source_card_ids)
            .map_err(|_| ErrCode::InvalidPayload)?;
        self.conn
            .execute(
                "INSERT INTO evolution_proposals (
                    proposal_id, node_id, proposed_essence, previous_essence,
                    source_card_ids_json, status_code, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    proposal.proposal_id,
                    proposal.node_id,
                    proposal.proposed_essence,
                    proposal.previous_essence,
                    source_cards_json,
                    i64::from(proposal.status_code as u8),
                    proposal.created_at,
                ],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(proposal)
    }

    /// Fetches a single `EvolutionProposal` by `proposal_id`.
    pub fn get_proposal(&self, proposal_id: &str) -> Result<Option<EvolutionProposal>, ErrCode> {
        let row_opt = self
            .conn
            .query_row(
                "SELECT proposal_id, node_id, proposed_essence, previous_essence,
                        source_card_ids_json, status_code, created_at
                 FROM evolution_proposals
                 WHERE proposal_id = ?1",
                params![proposal_id],
                parse_proposal_row,
            )
            .optional()
            .map_err(|_| ErrCode::InternalError)?;
        match row_opt {
            Some(parsed) => Ok(Some(parsed?)),
            None => Ok(None),
        }
    }

    /// Lists `EvolutionProposal` records with optional `node_id` and `status_code` filters.
    pub fn list_proposals(
        &self,
        node_id: Option<&str>,
        status_code: Option<ProposalStatus>,
    ) -> Result<Vec<EvolutionProposal>, ErrCode> {
        let mut clauses: Vec<String> = Vec::new();
        let mut bind_vals: Vec<SqlVal> = Vec::new();

        if let Some(nid) = node_id {
            clauses.push("node_id = ?".to_string());
            bind_vals.push(SqlVal::Text(nid.to_string()));
        }
        if let Some(status) = status_code {
            clauses.push("status_code = ?".to_string());
            bind_vals.push(SqlVal::Integer(i64::from(status as u8)));
        }

        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };
        let sql = format!(
            "SELECT proposal_id, node_id, proposed_essence, previous_essence,
                    source_card_ids_json, status_code, created_at
             FROM evolution_proposals
             {where_sql}
             ORDER BY created_at DESC, proposal_id ASC"
        );

        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map(params_from_iter(bind_vals), parse_proposal_row)
            .map_err(|_| ErrCode::InternalError)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|_| ErrCode::InternalError)??);
        }
        Ok(out)
    }

    /// Updates the numeric `ProposalStatus` of an existing proposal and returns the updated record.
    pub fn update_proposal_status(
        &mut self,
        proposal_id: &str,
        status_code: ProposalStatus,
    ) -> Result<EvolutionProposal, ErrCode> {
        let affected = self
            .conn
            .execute(
                "UPDATE evolution_proposals
                 SET status_code = ?1
                 WHERE proposal_id = ?2",
                params![i64::from(status_code as u8), proposal_id],
            )
            .map_err(|_| ErrCode::InternalError)?;
        if affected == 0 {
            return Err(ErrCode::InvalidPayload);
        }
        self.get_proposal(proposal_id)?
            .ok_or(ErrCode::InvalidPayload)
    }

    /// Updates both `status_code` and `previous_essence` on an existing proposal (used when
    /// accepting a legacy proposal so 1-click rollback restores the exact pre-apply essence).
    pub fn update_proposal_status_and_previous(
        &mut self,
        proposal_id: &str,
        status_code: ProposalStatus,
        previous_essence: Option<&str>,
    ) -> Result<EvolutionProposal, ErrCode> {
        let affected = self
            .conn
            .execute(
                "UPDATE evolution_proposals
                 SET status_code = ?1, previous_essence = ?2
                 WHERE proposal_id = ?3",
                params![i64::from(status_code as u8), previous_essence, proposal_id],
            )
            .map_err(|_| ErrCode::InternalError)?;
        if affected == 0 {
            return Err(ErrCode::InvalidPayload);
        }
        self.get_proposal(proposal_id)?
            .ok_or(ErrCode::InvalidPayload)
    }

    /// Permanently deletes a persona evolution proposal record by `proposal_id`.
    /// Returns `Ok(true)` if a row was deleted, `Ok(false)` if not found.
    pub fn delete_proposal(&mut self, proposal_id: &str) -> Result<bool, ErrCode> {
        let affected = self
            .conn
            .execute(
                "DELETE FROM evolution_proposals WHERE proposal_id = ?1",
                params![proposal_id],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(affected > 0)
    }

    /// Returns the last consolidated `event_log.seq_id` for `node_id` (0 if never consolidated).
    pub fn get_consolidation_cursor(&self, node_id: &str) -> Result<i64, ErrCode> {
        let found: Option<i64> = self
            .conn
            .query_row(
                "SELECT last_event_seq FROM consolidation_cursors WHERE node_id = ?1",
                params![node_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|_| ErrCode::InternalError)?;
        Ok(found.unwrap_or(0))
    }

    /// Persists the updated sleep consolidation event cursor (`last_event_seq`) for `node_id`.
    pub fn set_consolidation_cursor(&mut self, node_id: &str, seq: i64) -> Result<(), ErrCode> {
        if node_id.trim().is_empty() || seq < 0 {
            return Err(ErrCode::InvalidPayload);
        }
        self.conn
            .execute(
                "INSERT INTO consolidation_cursors (node_id, last_event_seq)
                 VALUES (?1, ?2)
                 ON CONFLICT(node_id) DO UPDATE SET
                    last_event_seq = excluded.last_event_seq",
                params![node_id, seq],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(())
    }

    /// Polls `event_log` rows for `node_id` strictly after `after_seq`, returning `(seq_id, EventLogRecord)`.
    ///
    /// Matches events emitted by `node_id` (`actor_id = node_id`) as well as `ClientInput (201)`
    /// events dispatched to `node_id` (`payload.target_node_id = node_id`).
    pub fn poll_node_events_after_seq(
        &self,
        node_id: &str,
        after_seq: i64,
        limit: usize,
    ) -> Result<Vec<(i64, EventLogRecord)>, ErrCode> {
        if limit == 0 || node_id.trim().is_empty() {
            return Ok(Vec::new());
        }
        let limit_i64 = i64::try_from(limit).unwrap_or(i64::MAX);
        let mut stmt = self
            .conn
            .prepare(
                "SELECT seq_id, event_id, space_id, actor_id, op, payload_json, ts
                 FROM event_log
                 WHERE seq_id > ?1
                   AND (
                       actor_id = ?2
                       OR (op = 201 AND json_extract(payload_json, '$.target_node_id') = ?2)
                   )
                 ORDER BY seq_id ASC
                 LIMIT ?3",
            )
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map(params![after_seq, node_id, limit_i64], parse_seq_event_row)
            .map_err(|_| ErrCode::InternalError)?;
        let mut out = Vec::new();
        for item in rows {
            out.push(item.map_err(|_| ErrCode::InternalError)??);
        }
        Ok(out)
    }

    /// Queries persisted `TurnDone (204)` usage telemetry within `[since_ts, until_ts]` in
    /// ascending timestamp order for hourly/daily multi-agent consumption analytics and
    /// restart-safe daily budget hydration.
    pub fn load_turn_usage_events(
        &self,
        since_ts: i64,
        until_ts: i64,
    ) -> Result<Vec<(String, i64, UsageStats)>, ErrCode> {
        let records = self.load_turn_usage_records(since_ts, until_ts)?;
        Ok(records
            .into_iter()
            .map(|r| (r.actor_id, r.ts, r.usage))
            .collect())
    }

    /// Queries persisted `TurnDone (204)` usage records including turn-level `model`,
    /// `reasoning_effort`, `turn_id`, `space_id`, and `status_code` for per-turn analytics.
    pub fn load_turn_usage_records(
        &self,
        since_ts: i64,
        until_ts: i64,
    ) -> Result<Vec<TurnUsageRecord>, ErrCode> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT actor_id, ts, space_id, payload_json
                 FROM event_log
                 WHERE op = ?1 AND ts >= ?2 AND ts <= ?3
                 ORDER BY ts ASC, seq_id ASC",
            )
            .map_err(|_| ErrCode::InternalError)?;
        let op_code = OpCode::TurnDone as i64;
        let rows = stmt
            .query_map(params![op_code, since_ts, until_ts], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })
            .map_err(|_| ErrCode::InternalError)?;
        let mut out = Vec::new();
        for item in rows {
            let (actor_id, ts, space_id, raw_payload) = item.map_err(|_| ErrCode::InternalError)?;
            if let Ok(payload) = serde_json::from_str::<serde_json::Value>(&raw_payload)
                && let Some(usage_val) = payload.get("usage")
                && let Ok(usage) = serde_json::from_value::<UsageStats>(usage_val.clone())
            {
                let turn_id = payload
                    .get("turn_id")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let status_code = payload
                    .get("status_code")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|v| u16::try_from(v).ok())
                    .unwrap_or(0);
                let model = payload
                    .get("model")
                    .and_then(serde_json::Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);
                let reasoning_effort = payload
                    .get("reasoning_effort")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|v| u8::try_from(v).ok());
                out.push(TurnUsageRecord {
                    actor_id,
                    ts,
                    space_id,
                    turn_id,
                    status_code,
                    model,
                    reasoning_effort,
                    usage,
                });
            }
        }
        Ok(out)
    }

    /// Persists a `NodeMeta` snapshot into `nodes_state` (upsert by `node_id`).
    pub fn save_node_meta(&self, meta: &NodeMeta, now_ts: i64) -> Result<(), ErrCode> {
        if meta.node_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let meta_json = serde_json::to_string(meta).map_err(|_| ErrCode::InvalidPayload)?;
        self.conn
            .execute(
                "INSERT INTO nodes_state (node_id, meta_json, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(node_id) DO UPDATE SET
                    meta_json = excluded.meta_json,
                    updated_at = excluded.updated_at",
                params![meta.node_id, meta_json, now_ts],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(())
    }

    /// Loads all persisted `NodeMeta` records in deterministic `node_id` order.
    pub fn load_all_node_metas(&self) -> Result<Vec<NodeMeta>, ErrCode> {
        let mut stmt = self
            .conn
            .prepare("SELECT meta_json FROM nodes_state ORDER BY node_id ASC")
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|_| ErrCode::InternalError)?;
        let mut out = Vec::new();
        for item in rows {
            let raw = item.map_err(|_| ErrCode::InternalError)?;
            let meta: NodeMeta = serde_json::from_str(&raw).map_err(|_| ErrCode::InternalError)?;
            out.push(meta);
        }
        Ok(out)
    }

    /// Persists a `Space` snapshot into `spaces_state` (upsert by `space_id`).
    pub fn save_space(&self, space: &Space, now_ts: i64) -> Result<(), ErrCode> {
        if space.space_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let space_json = serde_json::to_string(space).map_err(|_| ErrCode::InvalidPayload)?;
        self.conn
            .execute(
                "INSERT INTO spaces_state (space_id, space_json, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(space_id) DO UPDATE SET
                    space_json = excluded.space_json,
                    updated_at = excluded.updated_at",
                params![space.space_id, space_json, now_ts],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(())
    }

    /// Loads all persisted `Space` records in deterministic `space_id` order.
    pub fn load_all_spaces(&self) -> Result<Vec<Space>, ErrCode> {
        let mut stmt = self
            .conn
            .prepare("SELECT space_json FROM spaces_state ORDER BY space_id ASC")
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|_| ErrCode::InternalError)?;
        let mut out = Vec::new();
        for item in rows {
            let raw = item.map_err(|_| ErrCode::InternalError)?;
            let space: Space = serde_json::from_str(&raw).map_err(|_| ErrCode::InternalError)?;
            out.push(space);
        }
        Ok(out)
    }

    /// Persists a `FlowEdge` into `flow_edges` (upsert by `flow_id`).
    pub fn save_flow_edge(&self, edge: &FlowEdge, now_ts: i64) -> Result<(), ErrCode> {
        if edge.flow_id.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let edge_json = serde_json::to_string(edge).map_err(|_| ErrCode::InvalidPayload)?;
        self.conn
            .execute(
                "INSERT INTO flow_edges (flow_id, edge_json, updated_at)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(flow_id) DO UPDATE SET
                    edge_json = excluded.edge_json,
                    updated_at = excluded.updated_at",
                params![edge.flow_id, edge_json, now_ts],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(())
    }

    /// Deletes a persisted `FlowEdge` by `flow_id`, returning `true` if a row was removed.
    pub fn delete_flow_edge(&self, flow_id: &str) -> Result<bool, ErrCode> {
        let affected = self
            .conn
            .execute(
                "DELETE FROM flow_edges WHERE flow_id = ?1",
                params![flow_id],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(affected > 0)
    }

    /// Loads all persisted `FlowEdge` records in deterministic `flow_id` order.
    pub fn load_all_flow_edges(&self) -> Result<Vec<FlowEdge>, ErrCode> {
        let mut stmt = self
            .conn
            .prepare("SELECT edge_json FROM flow_edges ORDER BY flow_id ASC")
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|_| ErrCode::InternalError)?;
        let mut out = Vec::new();
        for item in rows {
            let raw = item.map_err(|_| ErrCode::InternalError)?;
            let edge: FlowEdge = serde_json::from_str(&raw).map_err(|_| ErrCode::InternalError)?;
            out.push(edge);
        }
        Ok(out)
    }

    fn write_blob_pointer(&self, raw_json: &str) -> Result<Option<String>, ErrCode> {
        let Some(ref dir) = self.blob_dir else {
            return Ok(None);
        };
        if raw_json.len() < EXT_BLOB_OFFLOAD_THRESHOLD_BYTES {
            return Ok(None);
        }
        fs::create_dir_all(dir).map_err(|_| ErrCode::InternalError)?;
        let hash = compute_stable_hash_hex(raw_json);
        let target = dir.join(format!("{hash}.blob"));
        if !target.exists() {
            let tmp = dir.join(format!("{hash}.{}.tmp", std::process::id()));
            fs::write(&tmp, raw_json.as_bytes()).map_err(|_| ErrCode::InternalError)?;
            if fs::rename(&tmp, &target).is_err() {
                let _ = fs::remove_file(&tmp);
                if !target.exists() {
                    fs::write(&target, raw_json.as_bytes()).map_err(|_| ErrCode::InternalError)?;
                }
            }
        }
        let ptr = serde_json::json!({
            "__khora_blob_v1": {
                "sha256": hash,
                "raw_bytes": raw_json.len(),
            }
        });
        Ok(Some(ptr.to_string()))
    }

    fn hydrate_ext_doc(&self, mut doc: ExtDocument) -> Result<ExtDocument, ErrCode> {
        let maybe_sha = doc
            .data
            .get("__khora_blob_v1")
            .and_then(|v| v.get("sha256"))
            .and_then(serde_json::Value::as_str)
            .map(ToString::to_string);
        if let Some(sha) = maybe_sha
            && sha.chars().all(|c| c.is_ascii_hexdigit())
            && !sha.is_empty()
            && let Some(ref dir) = self.blob_dir
        {
            let path = dir.join(format!("{sha}.blob"));
            if let Ok(raw) = fs::read_to_string(&path)
                && let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw)
            {
                doc.data = parsed;
            }
        }
        Ok(doc)
    }

    /// Upserts an opaque external JSON document under `(namespace, key)`, incrementing `version`
    /// starting at `1` on insert and `prev + 1` on update. Oversized documents (`>= 64 KiB`) are
    /// transparently offloaded to content-addressed files under `blob_dir`.
    pub fn put_ext_doc(
        &self,
        namespace: &str,
        key: &str,
        data: &serde_json::Value,
        now_ts: i64,
    ) -> Result<ExtDocument, ErrCode> {
        if namespace.trim().is_empty() || key.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        let raw_json = serde_json::to_string(data).map_err(|_| ErrCode::InvalidPayload)?;
        let stored_json = match self.write_blob_pointer(&raw_json)? {
            Some(ptr) => ptr,
            None => raw_json,
        };
        let version_raw: i64 = self
            .conn
            .query_row(
                "INSERT INTO ext_documents (namespace, doc_key, version, data_json, updated_at)
                 VALUES (?1, ?2, 1, ?3, ?4)
                 ON CONFLICT(namespace, doc_key) DO UPDATE SET
                    version = ext_documents.version + 1,
                    data_json = excluded.data_json,
                    updated_at = excluded.updated_at
                 RETURNING version",
                params![namespace, key, stored_json, now_ts],
                |row| row.get(0),
            )
            .map_err(|_| ErrCode::InternalError)?;
        let version = u64::try_from(version_raw).map_err(|_| ErrCode::InternalError)?;
        Ok(ExtDocument {
            namespace: namespace.to_string(),
            key: key.to_string(),
            version,
            data: data.clone(),
            updated_at: now_ts,
        })
    }

    /// Atomically upserts multiple `(namespace, key, data)` external documents in a single
    /// SQLite transaction so multi-key state updates never partially commit.
    pub fn put_ext_docs_batch(
        &mut self,
        docs: &[(&str, &str, &serde_json::Value)],
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        let mut encoded = Vec::with_capacity(docs.len());
        for (namespace, key, data) in docs {
            if namespace.trim().is_empty() || key.trim().is_empty() {
                return Err(ErrCode::InvalidPayload);
            }
            let data_json = serde_json::to_string(data).map_err(|_| ErrCode::InvalidPayload)?;
            encoded.push((*namespace, *key, data_json));
        }
        let tx = self
            .conn
            .transaction()
            .map_err(|_| ErrCode::InternalError)?;
        for (namespace, key, data_json) in &encoded {
            tx.execute(
                "INSERT INTO ext_documents (namespace, doc_key, version, data_json, updated_at)
                 VALUES (?1, ?2, 1, ?3, ?4)
                 ON CONFLICT(namespace, doc_key) DO UPDATE SET
                    version = ext_documents.version + 1,
                    data_json = excluded.data_json,
                    updated_at = excluded.updated_at",
                params![namespace, key, data_json, now_ts],
            )
            .map_err(|_| ErrCode::InternalError)?;
        }
        tx.commit().map_err(|_| ErrCode::InternalError)?;
        Ok(())
    }

    /// Atomically appends an immutable `event_log` record and upserts one or more
    /// `(namespace, key, data)` external documents within a single SQLite transaction so a
    /// business event and its idempotency receipt either commit together or roll back together.
    pub fn append_event_and_put_ext_docs(
        &mut self,
        record: &EventLogRecord,
        docs: &[(&str, &str, &serde_json::Value)],
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        self.append_events_and_put_ext_docs(std::slice::from_ref(record), docs, now_ts)
    }

    /// Atomically appends zero or more immutable `event_log` records and upserts zero or more
    /// `(namespace, key, data)` external documents within a single SQLite transaction so
    /// multi-event flows (such as `khora_speak` + peer reply dispatch + side-effect receipt)
    /// either commit completely together or roll back completely together.
    pub fn append_events_and_put_ext_docs(
        &mut self,
        records: &[EventLogRecord],
        docs: &[(&str, &str, &serde_json::Value)],
        now_ts: i64,
    ) -> Result<(), ErrCode> {
        let mut encoded_events = Vec::with_capacity(records.len());
        for record in records {
            if record.event_id.trim().is_empty() || record.actor_id.trim().is_empty() {
                return Err(ErrCode::InvalidPayload);
            }
            let payload_json =
                serde_json::to_string(&record.payload).map_err(|_| ErrCode::InvalidPayload)?;
            encoded_events.push((record, payload_json));
        }
        let mut encoded_docs = Vec::with_capacity(docs.len());
        for (namespace, key, data) in docs {
            if namespace.trim().is_empty() || key.trim().is_empty() {
                return Err(ErrCode::InvalidPayload);
            }
            let data_json = serde_json::to_string(data).map_err(|_| ErrCode::InvalidPayload)?;
            encoded_docs.push((*namespace, *key, data_json));
        }
        let tx = self
            .conn
            .transaction()
            .map_err(|_| ErrCode::InternalError)?;
        for (record, payload_json) in &encoded_events {
            tx.execute(
                "INSERT INTO event_log (event_id, space_id, actor_id, op, payload_json, ts)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    record.event_id,
                    record.space_id,
                    record.actor_id,
                    i64::from(record.op as u16),
                    payload_json,
                    record.ts,
                ],
            )
            .map_err(|_| ErrCode::InternalError)?;
        }
        for (namespace, key, data_json) in &encoded_docs {
            tx.execute(
                "INSERT INTO ext_documents (namespace, doc_key, version, data_json, updated_at)
                 VALUES (?1, ?2, 1, ?3, ?4)
                 ON CONFLICT(namespace, doc_key) DO UPDATE SET
                    version = ext_documents.version + 1,
                    data_json = excluded.data_json,
                    updated_at = excluded.updated_at",
                params![namespace, key, data_json, now_ts],
            )
            .map_err(|_| ErrCode::InternalError)?;
        }
        tx.commit().map_err(|_| ErrCode::InternalError)?;
        Ok(())
    }

    /// Fetches a single opaque external JSON document by `(namespace, key)`.
    pub fn get_ext_doc(&self, namespace: &str, key: &str) -> Result<Option<ExtDocument>, ErrCode> {
        let row_opt = self
            .conn
            .query_row(
                "SELECT namespace, doc_key, version, data_json, updated_at
                 FROM ext_documents
                 WHERE namespace = ?1 AND doc_key = ?2",
                params![namespace, key],
                parse_ext_doc_row,
            )
            .optional()
            .map_err(|_| ErrCode::InternalError)?;
        match row_opt {
            Some(parsed) => Ok(Some(self.hydrate_ext_doc(parsed?)?)),
            None => Ok(None),
        }
    }

    /// Lists all opaque external JSON documents within `namespace` in deterministic `doc_key` order.
    pub fn list_ext_docs(&self, namespace: &str) -> Result<Vec<ExtDocument>, ErrCode> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT namespace, doc_key, version, data_json, updated_at
                 FROM ext_documents
                 WHERE namespace = ?1
                 ORDER BY doc_key ASC",
            )
            .map_err(|_| ErrCode::InternalError)?;
        let rows = stmt
            .query_map(params![namespace], parse_ext_doc_row)
            .map_err(|_| ErrCode::InternalError)?;
        let mut out = Vec::new();
        for item in rows {
            let doc = item.map_err(|_| ErrCode::InternalError)??;
            out.push(self.hydrate_ext_doc(doc)?);
        }
        Ok(out)
    }

    /// Deletes an opaque external JSON document by `(namespace, key)`, returning `true` if removed.
    pub fn delete_ext_doc(&self, namespace: &str, key: &str) -> Result<bool, ErrCode> {
        let affected = self
            .conn
            .execute(
                "DELETE FROM ext_documents WHERE namespace = ?1 AND doc_key = ?2",
                params![namespace, key],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok(affected > 0)
    }

    /// Permanently deletes a goal and all its cascaded `goal_subtasks`, returning `true` if removed.
    pub fn delete_goal(&self, goal_id: &str) -> Result<bool, ErrCode> {
        let subtask_ids: Vec<String> = {
            let mut stmt = self
                .conn
                .prepare("SELECT subtask_id FROM goal_subtasks WHERE goal_id = ?1")
                .map_err(|_| ErrCode::InternalError)?;
            stmt.query_map(params![goal_id], |row| row.get::<_, String>(0))
                .map_err(|_| ErrCode::InternalError)?
                .filter_map(Result::ok)
                .collect()
        };
        for sid in &subtask_ids {
            for ns in ["world.subtask_progress", "world.subtask_reviews"] {
                let _ = self.conn.execute(
                    "DELETE FROM ext_documents WHERE namespace = ?1 AND doc_key = ?2",
                    params![ns, sid],
                );
            }
        }
        for ns in ["world.goal_budgets", "world.followups"] {
            let _ = self.conn.execute(
                "DELETE FROM ext_documents WHERE namespace = ?1 AND doc_key = ?2",
                params![ns, goal_id],
            );
        }
        let _ = self.conn.execute(
            "DELETE FROM goal_subtasks WHERE goal_id = ?1",
            params![goal_id],
        );
        let affected = self
            .conn
            .execute("DELETE FROM goals WHERE goal_id = ?1", params![goal_id])
            .map_err(|_| ErrCode::InternalError)?;
        Ok(affected > 0)
    }

    /// Permanently deletes persisted state for a purged/offboarded node (metadata, policies,
    /// consolidation cursor, and relation edges), returning `true` if any state was removed.
    pub fn delete_node_state(&self, node_id: &str) -> Result<bool, ErrCode> {
        let n1 = self
            .conn
            .execute(
                "DELETE FROM nodes_state WHERE node_id = ?1",
                params![node_id],
            )
            .map_err(|_| ErrCode::InternalError)?;
        let n2 = self
            .conn
            .execute(
                "DELETE FROM node_policies WHERE node_id = ?1",
                params![node_id],
            )
            .map_err(|_| ErrCode::InternalError)?;
        let n3 = self
            .conn
            .execute(
                "DELETE FROM consolidation_cursors WHERE node_id = ?1",
                params![node_id],
            )
            .map_err(|_| ErrCode::InternalError)?;
        let n4 = self
            .conn
            .execute(
                "DELETE FROM node_relations WHERE source_node_id = ?1 OR target_node_id = ?1",
                params![node_id],
            )
            .map_err(|_| ErrCode::InternalError)?;
        Ok((n1 + n2 + n3 + n4) > 0)
    }

    /// Collects live SQLite file size, page freelist, table row counts, and top `ext_documents`
    /// namespace usage for `GET /v1/world/storage`.
    pub fn storage_stats(&self) -> Result<StorageStats, ErrCode> {
        let query_u64 = |sql: &str| -> Result<u64, ErrCode> {
            let v: i64 = self
                .conn
                .query_row(sql, [], |row| row.get(0))
                .map_err(|_| ErrCode::InternalError)?;
            Ok(u64::try_from(v.max(0)).unwrap_or(0))
        };
        let page_size = query_u64("PRAGMA page_size")?;
        let page_count = query_u64("PRAGMA page_count")?;
        let freelist_count = query_u64("PRAGMA freelist_count")?;
        let event_log_rows = query_u64("SELECT COUNT(*) FROM event_log")?;
        let event_log_bytes =
            query_u64("SELECT COALESCE(SUM(LENGTH(payload_json)), 0) FROM event_log")?;
        let memory_cards_rows = query_u64("SELECT COUNT(*) FROM memory_cards")?;
        let memory_synapses_rows = query_u64("SELECT COUNT(*) FROM memory_synapses")?;
        let goals_rows = query_u64("SELECT COUNT(*) FROM goals")?;
        let goal_subtasks_rows = query_u64("SELECT COUNT(*) FROM goal_subtasks")?;
        let ext_documents_rows = query_u64("SELECT COUNT(*) FROM ext_documents")?;
        let ext_documents_bytes =
            query_u64("SELECT COALESCE(SUM(LENGTH(data_json)), 0) FROM ext_documents")?;
        let nodes_state_rows = query_u64("SELECT COUNT(*) FROM nodes_state")?;
        let evolution_proposals_rows = query_u64("SELECT COUNT(*) FROM evolution_proposals")?;
        let scheduled_tasks_rows = query_u64("SELECT COUNT(*) FROM scheduled_tasks")?;

        let mut stmt = self
            .conn
            .prepare(
                "SELECT namespace, COUNT(*), COALESCE(SUM(LENGTH(data_json)), 0)
                 FROM ext_documents
                 GROUP BY namespace
                 ORDER BY 3 DESC
                 LIMIT 12",
            )
            .map_err(|_| ErrCode::InternalError)?;
        let ns_rows = stmt
            .query_map([], |row| {
                let ns: String = row.get(0)?;
                let cnt: i64 = row.get(1)?;
                let sz: i64 = row.get(2)?;
                Ok(NamespaceStorageStat {
                    namespace: ns,
                    doc_count: u64::try_from(cnt.max(0)).unwrap_or(0),
                    total_bytes: u64::try_from(sz.max(0)).unwrap_or(0),
                })
            })
            .map_err(|_| ErrCode::InternalError)?;
        let mut top_ext_namespaces = Vec::new();
        for item in ns_rows {
            top_ext_namespaces.push(item.map_err(|_| ErrCode::InternalError)?);
        }

        let mut blob_files_count = 0u64;
        let mut blob_disk_bytes = 0u64;
        if let Some(ref dir) = self.blob_dir
            && let Ok(entries) = fs::read_dir(dir)
        {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|s| s.to_str()) == Some("blob")
                    && let Ok(meta) = entry.metadata()
                {
                    blob_files_count = blob_files_count.saturating_add(1);
                    blob_disk_bytes = blob_disk_bytes.saturating_add(meta.len());
                }
            }
        }

        Ok(StorageStats {
            page_size,
            page_count,
            freelist_count,
            db_bytes: page_count.saturating_mul(page_size),
            reclaimable_bytes: freelist_count.saturating_mul(page_size),
            event_log_rows,
            event_log_bytes,
            memory_cards_rows,
            memory_synapses_rows,
            goals_rows,
            goal_subtasks_rows,
            ext_documents_rows,
            ext_documents_bytes,
            nodes_state_rows,
            evolution_proposals_rows,
            scheduled_tasks_rows,
            blob_files_count,
            blob_disk_bytes,
            top_ext_namespaces,
        })
    }

    /// Runs a bounded, 0-Token retention & garbage-collection sweep across append-only tables,
    /// oversized external documents, orphaned blobs/memory metadata, and SQLite WAL / freelist pages.
    pub fn prune_storage(
        &mut self,
        policy: &StorageRetentionPolicy,
        now_ts: i64,
        protected_artifact_keys: &HashSet<String>,
        vacuum: bool,
    ) -> Result<StoragePruneReport, ErrCode> {
        let before_stats = self.storage_stats()?;
        let mut report = StoragePruneReport {
            ran_at: now_ts,
            db_bytes_before: before_stats.db_bytes,
            ..StoragePruneReport::default()
        };

        // 0. Transparently offload legacy oversized inline `ext_documents` (>= 64 KiB) to `blob_dir`.
        if policy.offload_large_ext_docs && self.blob_dir.is_some() {
            let oversized: Vec<(String, String, String)> = {
                let mut stmt = self
                    .conn
                    .prepare(
                        "SELECT namespace, doc_key, data_json
                         FROM ext_documents
                         WHERE LENGTH(data_json) >= ?1",
                    )
                    .map_err(|_| ErrCode::InternalError)?;
                stmt.query_map(params![EXT_BLOB_OFFLOAD_THRESHOLD_BYTES as i64], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .map_err(|_| ErrCode::InternalError)?
                .filter_map(Result::ok)
                .collect()
            };
            for (ns, key, raw_json) in oversized {
                if raw_json.contains("\"__khora_blob_v1\"") {
                    continue;
                }
                let raw_len = raw_json.len() as u64;
                if let Some(ptr) = self.write_blob_pointer(&raw_json)? {
                    let updated = self
                        .conn
                        .execute(
                            "UPDATE ext_documents SET data_json = ?1 WHERE namespace = ?2 AND doc_key = ?3",
                            params![ptr, ns, key],
                        )
                        .map_err(|_| ErrCode::InternalError)?;
                    if updated > 0 {
                        report.offloaded_ext_docs = report.offloaded_ext_docs.saturating_add(1);
                        report.offloaded_ext_bytes =
                            report.offloaded_ext_bytes.saturating_add(raw_len);
                    }
                }
            }
        }

        // 1. Prune `event_log` by retention age while always preserving at least the newest 2,000 rows.
        const MIN_KEEP_EVENTS: i64 = 2_000;
        if policy.event_log_retention_days > 0 {
            let cutoff = now_ts.saturating_sub(i64::from(policy.event_log_retention_days) * 86_400);
            let floor_seq: Option<i64> = self
                .conn
                .query_row(
                    "SELECT seq_id FROM event_log ORDER BY seq_id DESC LIMIT 1 OFFSET ?1",
                    params![MIN_KEEP_EVENTS],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|_| ErrCode::InternalError)?;
            if let Some(max_deletable_seq) = floor_seq {
                let deleted = self
                    .conn
                    .execute(
                        "DELETE FROM event_log WHERE ts < ?1 AND seq_id <= ?2",
                        params![cutoff, max_deletable_seq],
                    )
                    .map_err(|_| ErrCode::InternalError)?;
                report.pruned_events = report.pruned_events.saturating_add(deleted as u64);
            }
        }
        // 1b. Enforce hard row ceiling on `event_log`.
        if policy.event_log_max_rows > 0 {
            let keep = i64::try_from(policy.event_log_max_rows.max(MIN_KEEP_EVENTS as u64))
                .unwrap_or(i64::MAX);
            let floor_seq: Option<i64> = self
                .conn
                .query_row(
                    "SELECT seq_id FROM event_log ORDER BY seq_id DESC LIMIT 1 OFFSET ?1",
                    params![keep],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|_| ErrCode::InternalError)?;
            if let Some(max_deletable_seq) = floor_seq {
                let deleted = self
                    .conn
                    .execute(
                        "DELETE FROM event_log WHERE seq_id <= ?1",
                        params![max_deletable_seq],
                    )
                    .map_err(|_| ErrCode::InternalError)?;
                report.pruned_events = report.pruned_events.saturating_add(deleted as u64);
            }
        }

        // 1c. Compact bulky aged `op=204` (`TurnDone`) output payloads while preserving 100% of
        // usage/billing/model/status metadata for annual digests and ledgers.
        if policy.event_payload_compact_days > 0 {
            let cutoff =
                now_ts.saturating_sub(i64::from(policy.event_payload_compact_days) * 86_400);
            let candidates: Vec<(i64, String)> = {
                let mut stmt = self
                    .conn
                    .prepare(
                        "SELECT seq_id, payload_json
                         FROM event_log
                         WHERE op = 204 AND ts < ?1 AND LENGTH(payload_json) > 1024
                         LIMIT 500",
                    )
                    .map_err(|_| ErrCode::InternalError)?;
                stmt.query_map(params![cutoff], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(|_| ErrCode::InternalError)?
                .filter_map(Result::ok)
                .collect()
            };
            for (seq_id, raw) in candidates {
                let Ok(mut val) = serde_json::from_str::<serde_json::Value>(&raw) else {
                    continue;
                };
                let mut changed = false;
                if let Some(obj) = val.as_object_mut() {
                    if let Some(out_str) = obj.get("output").and_then(serde_json::Value::as_str)
                        && out_str.chars().count() > 512
                    {
                        let snippet: String = out_str.chars().take(512).collect();
                        obj.insert(
                            "output".to_string(),
                            serde_json::Value::String(format!("{snippet}... [compacted]")),
                        );
                        changed = true;
                    }
                    if obj
                        .get("phases")
                        .and_then(serde_json::Value::as_array)
                        .is_some_and(|a| !a.is_empty())
                    {
                        obj.insert("phases".to_string(), serde_json::Value::Array(Vec::new()));
                        changed = true;
                    }
                }
                if changed && let Ok(compacted) = serde_json::to_string(&val) {
                    let _ = self.conn.execute(
                        "UPDATE event_log SET payload_json = ?1 WHERE seq_id = ?2",
                        params![compacted, seq_id],
                    );
                    report.compacted_event_payloads =
                        report.compacted_event_payloads.saturating_add(1);
                }
            }
        }

        // 2. Prune aged `world.artifacts` and `world.subtask_progress` docs (skipping active goal
        //    keys and pinned living reference artifacts).
        if policy.artifact_retention_days > 0 {
            let cutoff = now_ts.saturating_sub(i64::from(policy.artifact_retention_days) * 86_400);
            for ns in ["world.artifacts", "world.subtask_progress"] {
                let mut stmt = self
                    .conn
                    .prepare(
                        "SELECT doc_key, data_json FROM ext_documents WHERE namespace = ?1 AND updated_at < ?2",
                    )
                    .map_err(|_| ErrCode::InternalError)?;
                let keys: Vec<String> = stmt
                    .query_map(params![ns, cutoff], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })
                    .map_err(|_| ErrCode::InternalError)?
                    .filter_map(Result::ok)
                    .filter(|(k, raw)| {
                        if protected_artifact_keys.contains(k) {
                            return false;
                        }
                        if ns == "world.artifacts"
                            && serde_json::from_str::<serde_json::Value>(raw)
                                .ok()
                                .and_then(|v| v.get("pinned").and_then(serde_json::Value::as_bool))
                                .unwrap_or(false)
                        {
                            return false;
                        }
                        true
                    })
                    .map(|(k, _)| k)
                    .collect();
                for k in keys {
                    let deleted = self
                        .conn
                        .execute(
                            "DELETE FROM ext_documents WHERE namespace = ?1 AND doc_key = ?2",
                            params![ns, k],
                        )
                        .map_err(|_| ErrCode::InternalError)?;
                    report.pruned_artifacts =
                        report.pruned_artifacts.saturating_add(deleted as u64);
                }
            }
        }

        // 2b. Prune aged terminal `goals` (Completed=2, Failed=3, Cancelled=4) together with their
        //     `goal_subtasks` and auxiliary goal/subtask ext docs so goal tables stay bounded.
        if policy.completed_goal_retention_days > 0 {
            let cutoff =
                now_ts.saturating_sub(i64::from(policy.completed_goal_retention_days) * 86_400);
            let expired_goals: Vec<String> = {
                let mut stmt = self
                    .conn
                    .prepare(
                        "SELECT goal_id FROM goals
                         WHERE status_code IN (2, 3, 4) AND updated_at < ?1",
                    )
                    .map_err(|_| ErrCode::InternalError)?;
                stmt.query_map(params![cutoff], |row| row.get::<_, String>(0))
                    .map_err(|_| ErrCode::InternalError)?
                    .filter_map(Result::ok)
                    .collect()
            };
            for gid in expired_goals {
                let subtask_ids: Vec<String> = {
                    let mut stmt = self
                        .conn
                        .prepare("SELECT subtask_id FROM goal_subtasks WHERE goal_id = ?1")
                        .map_err(|_| ErrCode::InternalError)?;
                    stmt.query_map(params![&gid], |row| row.get::<_, String>(0))
                        .map_err(|_| ErrCode::InternalError)?
                        .filter_map(Result::ok)
                        .collect()
                };
                for sid in &subtask_ids {
                    for ns in ["world.subtask_progress", "world.subtask_reviews"] {
                        let _ = self.conn.execute(
                            "DELETE FROM ext_documents WHERE namespace = ?1 AND doc_key = ?2",
                            params![ns, sid],
                        );
                    }
                }
                for ns in ["world.goal_budgets", "world.followups"] {
                    let _ = self.conn.execute(
                        "DELETE FROM ext_documents WHERE namespace = ?1 AND doc_key = ?2",
                        params![ns, &gid],
                    );
                }
                let del_st = self
                    .conn
                    .execute("DELETE FROM goal_subtasks WHERE goal_id = ?1", params![&gid])
                    .map_err(|_| ErrCode::InternalError)?;
                report.pruned_subtasks = report.pruned_subtasks.saturating_add(del_st as u64);
                let del_g = self
                    .conn
                    .execute("DELETE FROM goals WHERE goal_id = ?1", params![&gid])
                    .map_err(|_| ErrCode::InternalError)?;
                report.pruned_goals = report.pruned_goals.saturating_add(del_g as u64);
            }
        }

        // 3. Prune aged resolved `evolution_proposals` (`status_code != 0`).
        if policy.resolved_proposal_retention_days > 0 {
            let cutoff = now_ts
                .saturating_sub(i64::from(policy.resolved_proposal_retention_days) * 86_400);
            let deleted = self
                .conn
                .execute(
                    "DELETE FROM evolution_proposals WHERE status_code != 0 AND created_at < ?1",
                    params![cutoff],
                )
                .map_err(|_| ErrCode::InternalError)?;
            report.pruned_proposals = deleted as u64;
        }

        // 4. Optional ColdArchive unpinned memory card expiration (`pinned = 0` strictly enforced).
        if policy.cold_memory_retention_days > 0 {
            let cutoff =
                now_ts.saturating_sub(i64::from(policy.cold_memory_retention_days) * 86_400);
            let deleted = self
                .conn
                .execute(
                    "DELETE FROM memory_cards
                     WHERE mem_tier = 2 AND pinned = 0 AND last_recalled_at < ?1",
                    params![cutoff],
                )
                .map_err(|_| ErrCode::InternalError)?;
            report.pruned_cold_cards = deleted as u64;
        }

        // 5. Garbage-collect orphaned `memory_synapses` and `private_sync_hashes`.
        let orphan_syn = self
            .conn
            .execute(
                "DELETE FROM memory_synapses
                 WHERE src_card_id NOT IN (SELECT card_id FROM memory_cards)
                    OR dst_card_id NOT IN (SELECT card_id FROM memory_cards)",
                [],
            )
            .map_err(|_| ErrCode::InternalError)?;
        report.pruned_orphan_synapses = orphan_syn as u64;

        let orphan_sync = self
            .conn
            .execute(
                "DELETE FROM private_sync_hashes
                 WHERE card_id NOT IN (SELECT card_id FROM memory_cards)",
                [],
            )
            .map_err(|_| ErrCode::InternalError)?;
        report.pruned_orphan_sync_hashes = orphan_sync as u64;

        // 5b. Mark-and-sweep orphan `.blob` files no longer referenced by any `ext_documents` pointer.
        if let Some(ref dir) = self.blob_dir
            && dir.exists()
        {
            let mut referenced = HashSet::new();
            if let Ok(mut stmt) = self.conn.prepare(
                "SELECT data_json FROM ext_documents WHERE data_json LIKE '%__khora_blob_v1%'",
            ) && let Ok(rows) = stmt.query_map([], |row| row.get::<_, String>(0))
            {
                for raw in rows.flatten() {
                    if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
                        && let Some(sha) = val
                            .get("__khora_blob_v1")
                            .and_then(|v| v.get("sha256"))
                            .and_then(serde_json::Value::as_str)
                    {
                        referenced.insert(sha.to_string());
                    }
                }
            }
            if let Ok(entries) = fs::read_dir(dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if p.extension().and_then(|s| s.to_str()) == Some("blob")
                        && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
                        && !referenced.contains(stem)
                        && fs::remove_file(&p).is_ok()
                    {
                        report.gc_orphan_blobs = report.gc_orphan_blobs.saturating_add(1);
                    }
                }
            }
        }

        // 6. Optional WAL checkpoint / optimize / full VACUUM.
        if policy.compact_wal {
            let _ = self
                .conn
                .execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA optimize;");
        }
        if vacuum {
            self.conn
                .execute_batch("VACUUM;")
                .map_err(|_| ErrCode::InternalError)?;
            report.vacuumed = true;
        }

        let after_stats = self.storage_stats()?;
        report.db_bytes_after = after_stats.db_bytes;
        Ok(report)
    }
}

impl MemoryStore for SqliteMemoryStore {
    fn write_card(&mut self, mut card: MemoryCard) -> Result<String, ErrCode> {
        if card.summary.trim().is_empty() {
            return Err(ErrCode::InvalidPayload);
        }
        if matches!(card.mem_scope, MemScope::Private | MemScope::SpaceShared)
            && card.owner_id.trim().is_empty()
        {
            return Err(ErrCode::InvalidPayload);
        }
        if card.mem_scope == MemScope::GlobalShared && card.owner_id.trim().is_empty() {
            card.owner_id = "global".to_string();
        }
        if card.card_id.trim().is_empty() {
            let seq = self.card_seq.fetch_add(1, Ordering::Relaxed);
            card.card_id = format!("mc_{}_{}", card.created_at.max(0), seq);
        }

        let importance = card.importance.clamp(0.0, 1.0);
        let heat_score = card.heat_score.clamp(0.0, 1.0);
        let source_events_json =
            serde_json::to_string(&card.source_event_ids).map_err(|_| ErrCode::InvalidPayload)?;

        let tx = self
            .conn
            .transaction()
            .map_err(|_| ErrCode::InternalError)?;
        tx.execute(
            "INSERT INTO memory_cards (
                card_id, mem_scope, owner_id, mem_tier, pinned, summary,
                source_event_ids_json, importance, heat_score, recall_count,
                created_at, last_recalled_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
            ON CONFLICT(card_id) DO UPDATE SET
                mem_scope = excluded.mem_scope,
                owner_id = excluded.owner_id,
                mem_tier = excluded.mem_tier,
                pinned = excluded.pinned,
                summary = excluded.summary,
                source_event_ids_json = excluded.source_event_ids_json,
                importance = excluded.importance,
                heat_score = excluded.heat_score,
                recall_count = excluded.recall_count,
                created_at = excluded.created_at,
                last_recalled_at = excluded.last_recalled_at",
            params![
                card.card_id,
                i64::from(card.mem_scope as u8),
                card.owner_id,
                i64::from(card.mem_tier as u8),
                i64::from(u8::from(card.pinned)),
                card.summary,
                source_events_json,
                f64::from(importance),
                f64::from(heat_score),
                i64::from(card.recall_count),
                card.created_at,
                card.last_recalled_at,
            ],
        )
        .map_err(|_| ErrCode::InternalError)?;

        tx.execute(
            "DELETE FROM memory_card_entities WHERE card_id = ?1",
            params![card.card_id],
        )
        .map_err(|_| ErrCode::InternalError)?;

        {
            let mut ent_stmt = tx
                .prepare(
                    "INSERT OR IGNORE INTO memory_card_entities (card_id, entity_id)
                     VALUES (?1, ?2)",
                )
                .map_err(|_| ErrCode::InternalError)?;
            for ent in &card.entity_ids {
                let trimmed = ent.trim();
                if !trimmed.is_empty() {
                    ent_stmt
                        .execute(params![card.card_id, trimmed])
                        .map_err(|_| ErrCode::InternalError)?;
                }
            }
        }

        tx.commit().map_err(|_| ErrCode::InternalError)?;

        // Auto-wire Hebbian synapses for Private episodic traces ONLY when contextual coherence exists:
        // shared entity, shared source event, or recent (<= 30 min) lexical overlap.
        if card.mem_scope == MemScope::Private && !card.owner_id.trim().is_empty() {
            let new_entities: std::collections::HashSet<&str> = card
                .entity_ids
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            let new_events: std::collections::HashSet<&str> = card
                .source_event_ids
                .iter()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            let new_summary_lower = card.summary.to_lowercase();
            let new_terms: std::collections::HashSet<String> =
                crate::recall::extract_cjk_and_ascii_terms(&new_summary_lower)
                    .into_iter()
                    .filter(|t| t.chars().count() >= 2)
                    .collect();

            let window_start = card.created_at.saturating_sub(1800);
            let recent_peers: Vec<(String, String, String)> = self
                .conn
                .prepare(
                    "SELECT card_id, summary, source_event_ids_json FROM memory_cards
                     WHERE mem_scope = 0 AND owner_id = ?1 AND card_id != ?2
                       AND created_at >= ?3 AND created_at <= ?4
                     ORDER BY created_at DESC LIMIT 8",
                )
                .and_then(|mut s| {
                    let rows = s.query_map(
                        params![card.owner_id, card.card_id, window_start, card.created_at],
                        |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                            ))
                        },
                    )?;
                    Ok(rows.filter_map(Result::ok).collect())
                })
                .unwrap_or_default();

            let mut linked_count = 0usize;
            for (peer_id, peer_summary, peer_events_json) in recent_peers {
                if linked_count >= 4 {
                    break;
                }
                let peer_entities = self.load_entities_for_card(&peer_id).unwrap_or_default();
                let shares_entity = peer_entities
                    .iter()
                    .any(|e| new_entities.contains(e.trim()));
                let peer_events: Vec<String> =
                    serde_json::from_str(&peer_events_json).unwrap_or_default();
                let shares_event = peer_events.iter().any(|e| new_events.contains(e.trim()));
                let shares_term = if !shares_entity && !shares_event && !new_terms.is_empty() {
                    let peer_lower = peer_summary.to_lowercase();
                    crate::recall::extract_cjk_and_ascii_terms(&peer_lower)
                        .into_iter()
                        .any(|t| new_terms.contains(&t))
                } else {
                    false
                };

                let link = if shares_event {
                    Some(("episode_cooccur", 0.62_f32))
                } else if shares_entity {
                    Some(("entity_cooccur", 0.55_f32))
                } else if shares_term {
                    Some(("temporal_context", 0.45_f32))
                } else {
                    None
                };

                if let Some((reason, weight)) = link {
                    let _ = self.upsert_synapse(
                        &card.owner_id,
                        &card.card_id,
                        &peer_id,
                        weight,
                        reason,
                        card.created_at,
                    );
                    linked_count += 1;
                }
            }
        }

        if let Some(embedder) = self.embedder.clone() {
            let input_text = format_card_embedding_text(&card);
            if let Ok(vector) = embedder.embed(&input_text) {
                let _ = self.upsert_card_embedding(
                    &card.card_id,
                    embedder.model_id(),
                    &vector,
                    card.created_at,
                );
            }
        }

        Ok(card.card_id)
    }

    fn update_tier(
        &mut self,
        card_id: &str,
        tier: MemTier,
        pinned: Option<bool>,
    ) -> Result<(), ErrCode> {
        self.update_card_tier_and_pin(card_id, Some(tier), pinned)?;
        Ok(())
    }

    fn list_accessible(
        &self,
        node_id: &str,
        active_space_id: Option<&str>,
        scopes: &[MemScope],
        include_cold: bool,
    ) -> Result<Vec<MemoryCard>, ErrCode> {
        let mut scope_clauses: Vec<String> = Vec::new();
        let mut bind_vals: Vec<SqlVal> = Vec::new();

        if scopes.contains(&MemScope::Private) && !node_id.trim().is_empty() {
            scope_clauses.push("(mem_scope = 0 AND owner_id = ?)".to_string());
            bind_vals.push(SqlVal::Text(node_id.to_string()));
        }
        if scopes.contains(&MemScope::SpaceShared)
            && let Some(space_id) = active_space_id
            && !space_id.trim().is_empty()
        {
            scope_clauses.push("(mem_scope = 1 AND owner_id = ?)".to_string());
            bind_vals.push(SqlVal::Text(space_id.to_string()));
        }
        if scopes.contains(&MemScope::GlobalShared) {
            scope_clauses.push("(mem_scope = 2)".to_string());
        }

        if scope_clauses.is_empty() {
            return Ok(Vec::new());
        }

        let cold_clause = if include_cold {
            ""
        } else {
            " AND mem_tier != 2"
        };

        let sql = format!(
            "SELECT card_id, mem_scope, owner_id, mem_tier, pinned, summary,
                    source_event_ids_json, importance, heat_score, recall_count,
                    created_at, last_recalled_at
             FROM memory_cards
             WHERE ({}){cold_clause}
             ORDER BY heat_score DESC, last_recalled_at DESC, card_id ASC",
            scope_clauses.join(" OR ")
        );

        self.query_cards_with_entities(&sql, bind_vals)
    }

    fn apply_offboard_policy(
        &mut self,
        node_id: &str,
        policy: OffboardMemPolicy,
        target_node_id: Option<&str>,
    ) -> Result<u32, ErrCode> {
        // Hard Asset Safety Invariant: strictly operate ONLY on `mem_scope = 0` (`Private`)
        // owned by `node_id`. `SpaceShared (1)` and `GlobalShared (2)` cards are NEVER touched.
        let affected = match policy {
            OffboardMemPolicy::ColdSeal => self
                .conn
                .execute(
                    "UPDATE memory_cards
                     SET mem_tier = 2, pinned = 0
                     WHERE mem_scope = 0 AND owner_id = ?1",
                    params![node_id],
                )
                .map_err(|_| ErrCode::InternalError)?,
            OffboardMemPolicy::DistillHandover => {
                if let Some(target) = target_node_id
                    && !target.trim().is_empty()
                    && target != node_id
                {
                    self.conn
                        .execute(
                            "UPDATE memory_cards
                             SET owner_id = ?1, mem_tier = 1, pinned = 0
                             WHERE mem_scope = 0 AND owner_id = ?2",
                            params![target, node_id],
                        )
                        .map_err(|_| ErrCode::InternalError)?
                } else {
                    self.conn
                        .execute(
                            "UPDATE memory_cards
                             SET mem_scope = 2, owner_id = 'global', mem_tier = 1, pinned = 0
                             WHERE mem_scope = 0 AND owner_id = ?1",
                            params![node_id],
                        )
                        .map_err(|_| ErrCode::InternalError)?
                }
            }
            OffboardMemPolicy::PurgePrivate => self
                .conn
                .execute(
                    "DELETE FROM memory_cards
                     WHERE mem_scope = 0 AND owner_id = ?1",
                    params![node_id],
                )
                .map_err(|_| ErrCode::InternalError)?,
        };

        Ok(u32::try_from(affected).unwrap_or(u32::MAX))
    }
}

fn parse_event_row(row: &Row<'_>) -> rusqlite::Result<Result<EventLogRecord, ErrCode>> {
    let event_id: String = row.get(0)?;
    let space_id: Option<String> = row.get(1)?;
    let actor_id: String = row.get(2)?;
    let op_raw: i64 = row.get(3)?;
    let payload_json: String = row.get(4)?;
    let ts: i64 = row.get(5)?;

    let parsed = (|| {
        let op_u16 = u16::try_from(op_raw).map_err(|_| ErrCode::InternalError)?;
        let op = OpCode::try_from(op_u16)?;
        let payload = serde_json::from_str(&payload_json).map_err(|_| ErrCode::InternalError)?;
        Ok(EventLogRecord {
            event_id,
            space_id,
            actor_id,
            op,
            payload,
            ts,
        })
    })();
    Ok(parsed)
}

fn parse_node_record_row(row: &Row<'_>) -> rusqlite::Result<Result<NodeRecordItem, ErrCode>> {
    let seq_id: i64 = row.get(0)?;
    let event_id: String = row.get(1)?;
    let space_id: Option<String> = row.get(2)?;
    let actor_id: String = row.get(3)?;
    let op_raw: i64 = row.get(4)?;
    let payload_json: String = row.get(5)?;
    let ts: i64 = row.get(6)?;

    let parsed = (|| {
        let op_u16 = u16::try_from(op_raw).map_err(|_| ErrCode::InternalError)?;
        let op = OpCode::try_from(op_u16)?;
        let payload = serde_json::from_str(&payload_json).map_err(|_| ErrCode::InternalError)?;
        Ok(NodeRecordItem {
            seq_id,
            event_id,
            space_id,
            actor_id,
            op,
            payload,
            ts,
        })
    })();
    Ok(parsed)
}

fn parse_card_row(row: &Row<'_>) -> rusqlite::Result<Result<MemoryCard, ErrCode>> {
    let card_id: String = row.get(0)?;
    let scope_raw: i64 = row.get(1)?;
    let owner_id: String = row.get(2)?;
    let tier_raw: i64 = row.get(3)?;
    let pinned_raw: i64 = row.get(4)?;
    let summary: String = row.get(5)?;
    let source_events_json: String = row.get(6)?;
    let importance: f64 = row.get(7)?;
    let heat_score: f64 = row.get(8)?;
    let recall_count: i64 = row.get(9)?;
    let created_at: i64 = row.get(10)?;
    let last_recalled_at: i64 = row.get(11)?;

    let parsed = (|| {
        let scope_u8 = u8::try_from(scope_raw).map_err(|_| ErrCode::InternalError)?;
        let mem_scope = MemScope::try_from(scope_u8)?;
        let tier_u8 = u8::try_from(tier_raw).map_err(|_| ErrCode::InternalError)?;
        let mem_tier = MemTier::try_from(tier_u8)?;
        let source_event_ids: Vec<String> =
            serde_json::from_str(&source_events_json).map_err(|_| ErrCode::InternalError)?;
        Ok(MemoryCard {
            card_id,
            mem_scope,
            owner_id,
            mem_tier,
            pinned: pinned_raw != 0,
            summary,
            entity_ids: Vec::new(),
            source_event_ids,
            importance: importance as f32,
            heat_score: heat_score as f32,
            recall_count: u32::try_from(recall_count.max(0)).unwrap_or(u32::MAX),
            created_at,
            last_recalled_at,
        })
    })();
    Ok(parsed)
}

fn parse_seq_event_row(row: &Row<'_>) -> rusqlite::Result<Result<(i64, EventLogRecord), ErrCode>> {
    let seq_id: i64 = row.get(0)?;
    let event_id: String = row.get(1)?;
    let space_id: Option<String> = row.get(2)?;
    let actor_id: String = row.get(3)?;
    let op_raw: i64 = row.get(4)?;
    let payload_json: String = row.get(5)?;
    let ts: i64 = row.get(6)?;

    let parsed = (|| {
        let op_u16 = u16::try_from(op_raw).map_err(|_| ErrCode::InternalError)?;
        let op = OpCode::try_from(op_u16)?;
        let payload = serde_json::from_str(&payload_json).map_err(|_| ErrCode::InternalError)?;
        Ok((
            seq_id,
            EventLogRecord {
                event_id,
                space_id,
                actor_id,
                op,
                payload,
                ts,
            },
        ))
    })();
    Ok(parsed)
}

fn parse_goal_row(row: &Row<'_>) -> rusqlite::Result<Result<GoalRecord, ErrCode>> {
    let goal_id: String = row.get(0)?;
    let space_id: String = row.get(1)?;
    let created_by: String = row.get(2)?;
    let objective: String = row.get(3)?;
    let acceptance_criteria: Option<String> = row.get(4)?;
    let status_raw: i64 = row.get(5)?;
    let max_retries_raw: i64 = row.get(6)?;
    let distilled_card_id: Option<String> = row.get(7)?;
    let created_at: i64 = row.get(8)?;
    let updated_at: i64 = row.get(9)?;

    let parsed = (|| {
        let status_u8 = u8::try_from(status_raw).map_err(|_| ErrCode::InternalError)?;
        let status = GoalStatus::try_from(status_u8)?;
        let max_retries = u8::try_from(max_retries_raw.clamp(0, 5)).unwrap_or(2);
        Ok(GoalRecord {
            goal_id,
            space_id,
            created_by,
            objective,
            acceptance_criteria,
            status,
            max_retries,
            distilled_card_id,
            created_at,
            updated_at,
        })
    })();
    Ok(parsed)
}

fn parse_subtask_row(row: &Row<'_>) -> rusqlite::Result<Result<SubtaskRecord, ErrCode>> {
    let subtask_id: String = row.get(0)?;
    let goal_id: String = row.get(1)?;
    let space_id: String = row.get(2)?;
    let owner_node_id: Option<String> = row.get(3)?;
    let verifier_node_id: Option<String> = row.get(4)?;
    let depends_json: String = row.get(5)?;
    let content: String = row.get(6)?;
    let status_raw: i64 = row.get(7)?;
    let retries_raw: i64 = row.get(8)?;
    let max_retries_raw: i64 = row.get(9)?;
    let active_turn_id: Option<String> = row.get(10)?;
    let last_feedback: Option<String> = row.get(11)?;
    let result_summary: Option<String> = row.get(12)?;
    let created_at: i64 = row.get(13)?;
    let updated_at: i64 = row.get(14)?;
    let required_caps_json: String = row.get(15).unwrap_or_else(|_| "[]".to_string());
    let resource_locks_json: String = row.get(16).unwrap_or_else(|_| "[]".to_string());
    let reasoning_effort_raw: Option<i64> = row.get(17).unwrap_or(None);
    let wait_until_ts: Option<i64> = row.get(18).unwrap_or(None);
    let wait_reason: Option<String> = row.get(19).unwrap_or(None);
    let checkpoint: Option<String> = row.get(20).unwrap_or(None);
    let wait_hold_locks_raw: i64 = row.get(21).unwrap_or(0);

    let parsed = (|| {
        let status_u8 = u8::try_from(status_raw).map_err(|_| ErrCode::InternalError)?;
        let status = SubtaskStatus::try_from(status_u8)?;
        let depends_on: Vec<String> =
            serde_json::from_str(&depends_json).map_err(|_| ErrCode::InternalError)?;
        let required_caps: Vec<String> =
            serde_json::from_str(&required_caps_json).unwrap_or_default();
        let resource_locks: Vec<String> =
            serde_json::from_str(&resource_locks_json).unwrap_or_default();
        let reasoning_effort = reasoning_effort_raw
            .and_then(|v| u8::try_from(v).ok())
            .and_then(|u| ReasoningEffort::try_from(u).ok());
        let retries = u8::try_from(retries_raw.clamp(0, 255)).unwrap_or(0);
        let max_retries = u8::try_from(max_retries_raw.clamp(0, 5)).unwrap_or(2);
        Ok(SubtaskRecord {
            subtask_id,
            goal_id,
            space_id,
            owner_node_id,
            verifier_node_id,
            depends_on,
            required_caps,
            resource_locks,
            reasoning_effort,
            content,
            status,
            retries,
            max_retries,
            review_rounds: 0,
            max_review_rounds: khora_proto::default_subtask_max_review_rounds(),
            review_history: Vec::new(),
            human_directive: None,
            decision_brief: None,
            active_turn_id,
            last_feedback,
            result_summary,
            wait_until_ts,
            wait_reason,
            checkpoint,
            wait_hold_locks: wait_hold_locks_raw != 0,
            created_at,
            updated_at,
        })
    })();
    Ok(parsed)
}

fn parse_relation_row(row: &Row<'_>) -> rusqlite::Result<RelationImpression> {
    let source_node_id: String = row.get(0)?;
    let target_node_id: String = row.get(1)?;
    let affinity: f64 = row.get(2)?;
    let note: String = row.get(3)?;
    let updated_at: i64 = row.get(4)?;
    Ok(RelationImpression {
        source_node_id,
        target_node_id,
        affinity: affinity as f32,
        note,
        updated_at,
    })
}

fn parse_proposal_row(row: &Row<'_>) -> rusqlite::Result<Result<EvolutionProposal, ErrCode>> {
    let proposal_id: String = row.get(0)?;
    let node_id: String = row.get(1)?;
    let proposed_essence: String = row.get(2)?;
    let previous_essence: Option<String> = row.get(3)?;
    let source_cards_json: String = row.get(4)?;
    let status_raw: i64 = row.get(5)?;
    let created_at: i64 = row.get(6)?;

    let parsed = (|| {
        let status_u8 = u8::try_from(status_raw).map_err(|_| ErrCode::InternalError)?;
        let status_code = ProposalStatus::try_from(status_u8)?;
        let source_card_ids: Vec<String> =
            serde_json::from_str(&source_cards_json).map_err(|_| ErrCode::InternalError)?;
        Ok(EvolutionProposal {
            proposal_id,
            node_id,
            proposed_essence,
            previous_essence,
            source_card_ids,
            status_code,
            created_at,
        })
    })();
    Ok(parsed)
}

fn parse_ext_doc_row(row: &Row<'_>) -> rusqlite::Result<Result<ExtDocument, ErrCode>> {
    let namespace: String = row.get(0)?;
    let key: String = row.get(1)?;
    let version_raw: i64 = row.get(2)?;
    let data_json: String = row.get(3)?;
    let updated_at: i64 = row.get(4)?;

    let parsed = (|| {
        let version = u64::try_from(version_raw).map_err(|_| ErrCode::InternalError)?;
        let data: serde_json::Value =
            serde_json::from_str(&data_json).map_err(|_| ErrCode::InternalError)?;
        Ok(ExtDocument {
            namespace,
            key,
            version,
            data,
            updated_at,
        })
    })();
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::*;
    use crate::recall::estimate_card_tokens;

    fn make_card(
        card_id: &str,
        scope: MemScope,
        owner_id: &str,
        summary: &str,
        entities: Vec<&str>,
        importance: f32,
        created_at: i64,
    ) -> MemoryCard {
        MemoryCard {
            card_id: card_id.to_string(),
            mem_scope: scope,
            owner_id: owner_id.to_string(),
            mem_tier: MemTier::Hot,
            pinned: false,
            summary: summary.to_string(),
            entity_ids: entities.into_iter().map(str::to_string).collect(),
            source_event_ids: vec!["e_0".to_string()],
            importance,
            heat_score: importance,
            recall_count: 0,
            created_at,
            last_recalled_at: created_at,
        }
    }

    #[test]
    fn wal_file_persistence_survives_reopen_for_events_and_cards()
    -> Result<(), Box<dyn std::error::Error>> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let db_path = std::env::temp_dir().join(format!("khora_mem_wal_{nanos}.sqlite"));

        {
            let mut store = SqliteMemoryStore::open_file(&db_path)?;
            assert_eq!(store.journal_mode()?.to_lowercase(), "wal");

            store.append_event(&EventLogRecord {
                event_id: "e_1".to_string(),
                space_id: Some("sp_01".to_string()),
                actor_id: "client_1".to_string(),
                op: OpCode::ClientInput,
                payload: serde_json::json!({"content": "hello"}),
                ts: 1_000,
            })?;
            store.append_event(&EventLogRecord {
                event_id: "e_2".to_string(),
                space_id: Some("sp_01".to_string()),
                actor_id: "node_a".to_string(),
                op: OpCode::TurnDone,
                payload: serde_json::json!({"status_code": 0}),
                ts: 1_005,
            })?;

            store.write_card(make_card(
                "mc_wal_1",
                MemScope::SpaceShared,
                "sp_01",
                "wal checkpoint persisted cleanly",
                vec!["ent_sqlite", "ent_wal"],
                0.85,
                1_000,
            ))?;
        }

        // Reopen and verify full durability.
        {
            let store = SqliteMemoryStore::open_file(&db_path)?;
            assert_eq!(store.journal_mode()?.to_lowercase(), "wal");

            let all_events = store.poll_events(Some("sp_01"), None, 10)?;
            assert_eq!(all_events.len(), 2);
            assert_eq!(all_events[0].event_id, "e_1");
            assert_eq!(all_events[0].op, OpCode::ClientInput);

            let after_e1 = store.poll_events(Some("sp_01"), Some("e_1"), 10)?;
            assert_eq!(after_e1.len(), 1);
            assert_eq!(after_e1[0].event_id, "e_2");

            let card = store
                .get_card("mc_wal_1")?
                .ok_or("missing persisted card")?;
            assert_eq!(card.mem_scope, MemScope::SpaceShared);
            assert_eq!(card.entity_ids, vec!["ent_sqlite", "ent_wal"]);
        }

        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(db_path.with_extension("sqlite-wal"));
        let _ = std::fs::remove_file(db_path.with_extension("sqlite-shm"));
        Ok(())
    }

    #[test]
    fn scope_isolation_never_leaks_private_or_other_space_cards() -> Result<(), ErrCode> {
        let mut store = SqliteMemoryStore::open_in_memory()?;
        store.write_card(make_card(
            "mc_priv_a",
            MemScope::Private,
            "node_a",
            "secret alpha key for database migration",
            vec!["ent_shared_bridge"],
            0.95,
            100,
        ))?;
        store.write_card(make_card(
            "mc_priv_b",
            MemScope::Private,
            "node_b",
            "node b personal scratchpad",
            vec!["ent_b"],
            0.9,
            100,
        ))?;
        store.write_card(make_card(
            "mc_sp1",
            MemScope::SpaceShared,
            "sp_01",
            "space one database migration plan",
            vec!["ent_shared_bridge"],
            0.9,
            100,
        ))?;
        store.write_card(make_card(
            "mc_sp2",
            MemScope::SpaceShared,
            "sp_02",
            "space two database migration secrets",
            vec!["ent_shared_bridge"],
            0.9,
            100,
        ))?;
        store.write_card(make_card(
            "mc_global",
            MemScope::GlobalShared,
            "global",
            "global coding standards for database",
            vec!["ent_db"],
            0.8,
            100,
        ))?;

        let scopes = [
            MemScope::Private,
            MemScope::SpaceShared,
            MemScope::GlobalShared,
        ];
        // Even though `mc_priv_a` and `mc_sp2` share `ent_shared_bridge` with `mc_sp1`,
        // `node_b` in `sp_01` MUST NEVER see `mc_priv_a` or `mc_sp2`.
        let recalled_b = store.recall_associative(
            "node_b",
            Some("sp_01"),
            "database migration",
            &scopes,
            512,
            false,
            200,
        )?;
        let ids: Vec<&str> = recalled_b.iter().map(|c| c.card_id.as_str()).collect();
        assert!(ids.contains(&"mc_sp1"));
        assert!(ids.contains(&"mc_global"));
        assert!(!ids.contains(&"mc_priv_a"));
        assert!(!ids.contains(&"mc_sp2"));
        Ok(())
    }

    #[test]
    fn one_hop_entity_graph_expansion_surfaces_linked_context_with_different_wording()
    -> Result<(), ErrCode> {
        let mut store = SqliteMemoryStore::open_in_memory()?;
        store.write_card(make_card(
            "mc_seed",
            MemScope::SpaceShared,
            "sp_07",
            "postgresql primary failover runbook checklist",
            vec!["svc_pg_cluster"],
            0.9,
            100,
        ))?;
        // Completely different vocabulary, linked only by `svc_pg_cluster`.
        store.write_card(make_card(
            "mc_hop1",
            MemScope::SpaceShared,
            "sp_07",
            "max pool connections capped at 48 with 250ms timeout",
            vec!["svc_pg_cluster"],
            0.85,
            100,
        ))?;
        // Unrelated card with different entity.
        store.write_card(make_card(
            "mc_unrelated",
            MemScope::SpaceShared,
            "sp_07",
            "frontend animation frame rate target 60fps",
            vec!["svc_ui"],
            0.95,
            100,
        ))?;

        let recalled = store.recall_associative(
            "node_a",
            Some("sp_07"),
            "postgresql failover runbook",
            &[MemScope::SpaceShared],
            512,
            false,
            500,
        )?;
        let ids: Vec<&str> = recalled.iter().map(|c| c.card_id.as_str()).collect();
        assert_eq!(ids, vec!["mc_seed", "mc_hop1"]);
        assert!(!ids.contains(&"mc_unrelated"));

        // Verify recall_count and last_recalled_at were bumped in SQLite.
        let hop1 = store.get_card("mc_hop1")?.ok_or(ErrCode::MemCardNotFound)?;
        assert_eq!(hop1.recall_count, 1);
        assert_eq!(hop1.last_recalled_at, 500);
        Ok(())
    }

    #[test]
    fn recall_enforces_hard_token_budget_truncation() -> Result<(), ErrCode> {
        let mut store = SqliteMemoryStore::open_in_memory()?;
        let c1 = make_card(
            "mc_1",
            MemScope::GlobalShared,
            "global",
            "rust compiler memory safety zero cost abstractions",
            vec!["ent_rust"],
            0.95,
            100,
        );
        let c2 = make_card(
            "mc_2",
            MemScope::GlobalShared,
            "global",
            "rust borrow checker enforces alias xor mutability rules strictly",
            vec!["ent_rust"],
            0.85,
            100,
        );
        let c3 = make_card(
            "mc_3",
            MemScope::GlobalShared,
            "global",
            "rust workspace clippy lints forbid unsafe and unwrap across crates",
            vec!["ent_rust"],
            0.75,
            100,
        );
        let budget = estimate_card_tokens(&c1) + estimate_card_tokens(&c2);
        store.write_card(c1)?;
        store.write_card(c2)?;
        store.write_card(c3)?;

        let recalled = store.recall_associative(
            "node_a",
            None,
            "rust compiler borrow checker",
            &[MemScope::GlobalShared],
            budget,
            false,
            300,
        )?;
        let total_tokens: u32 = recalled.iter().map(estimate_card_tokens).sum();
        assert!(total_tokens <= budget);
        assert_eq!(recalled.len(), 2);
        Ok(())
    }

    #[test]
    fn decay_sweep_demotes_cold_cards_respects_pin_and_unfreeze_restores_recall()
    -> Result<(), ErrCode> {
        let mut store = SqliteMemoryStore::open_in_memory()?;
        let mut pinned = make_card(
            "mc_pinned",
            MemScope::GlobalShared,
            "global",
            "immutable protocol numeric invariant",
            vec!["ent_proto"],
            0.6,
            1_000,
        );
        pinned.pinned = true;

        let ephemeral = make_card(
            "mc_decay",
            MemScope::GlobalShared,
            "global",
            "ephemeral protocol latency snapshot",
            vec!["ent_proto"],
            0.5,
            1_000,
        );
        store.write_card(pinned)?;
        store.write_card(ephemeral)?;

        // Advance 40 days -> non-pinned card decays below cold_threshold (0.15) into ColdArchive (2).
        let forty_days_later = 1_000 + 40 * 86_400;
        let swept = store.run_decay_sweep(forty_days_later, DecayConfig::default())?;
        assert_eq!(swept, 1);

        let decayed_card = store
            .get_card("mc_decay")?
            .ok_or(ErrCode::MemCardNotFound)?;
        assert_eq!(decayed_card.mem_tier, MemTier::ColdArchive);

        let pinned_card = store
            .get_card("mc_pinned")?
            .ok_or(ErrCode::MemCardNotFound)?;
        assert_eq!(pinned_card.mem_tier, MemTier::Hot);

        // Default recall (include_cold = false) excludes ColdArchive.
        let recalled_without_cold = store.recall_associative(
            "node_a",
            None,
            "protocol latency snapshot",
            &[MemScope::GlobalShared],
            512,
            false,
            forty_days_later + 10,
        )?;
        assert!(
            !recalled_without_cold
                .iter()
                .any(|c| c.card_id == "mc_decay")
        );

        // Explicit include_cold = true still finds it.
        let recalled_with_cold = store.recall_associative(
            "node_a",
            None,
            "protocol latency snapshot",
            &[MemScope::GlobalShared],
            512,
            true,
            forty_days_later + 20,
        )?;
        assert!(recalled_with_cold.iter().any(|c| c.card_id == "mc_decay"));

        // Unfreeze 2 -> 0 restores default recall.
        store.update_tier("mc_decay", MemTier::Hot, None)?;
        let recalled_after_unfreeze = store.recall_associative(
            "node_a",
            None,
            "protocol latency snapshot",
            &[MemScope::GlobalShared],
            512,
            false,
            forty_days_later + 30,
        )?;
        assert!(
            recalled_after_unfreeze
                .iter()
                .any(|c| c.card_id == "mc_decay")
        );
        Ok(())
    }

    #[test]
    fn offboard_policies_strictly_preserve_shared_cards_and_handle_private_cards()
    -> Result<(), ErrCode> {
        // 1. ColdSeal (0)
        {
            let mut store = SqliteMemoryStore::open_in_memory()?;
            store.write_card(make_card(
                "p1",
                MemScope::Private,
                "node_a",
                "private note a",
                vec![],
                0.8,
                100,
            ))?;
            store.write_card(make_card(
                "s1",
                MemScope::SpaceShared,
                "sp_01",
                "shared space asset",
                vec![],
                0.8,
                100,
            ))?;
            store.write_card(make_card(
                "g1",
                MemScope::GlobalShared,
                "global",
                "shared global asset",
                vec![],
                0.8,
                100,
            ))?;

            let affected =
                store.apply_offboard_policy("node_a", OffboardMemPolicy::ColdSeal, None)?;
            assert_eq!(affected, 1);
            assert_eq!(
                store
                    .get_card("p1")?
                    .ok_or(ErrCode::MemCardNotFound)?
                    .mem_tier,
                MemTier::ColdArchive
            );
            assert_eq!(
                store
                    .get_card("s1")?
                    .ok_or(ErrCode::MemCardNotFound)?
                    .mem_tier,
                MemTier::Hot
            );
            assert_eq!(
                store
                    .get_card("g1")?
                    .ok_or(ErrCode::MemCardNotFound)?
                    .mem_tier,
                MemTier::Hot
            );
        }

        // 2. DistillHandover (1) -> transfers private cards to target_node_id while preserving shared
        {
            let mut store = SqliteMemoryStore::open_in_memory()?;
            store.write_card(make_card(
                "p2",
                MemScope::Private,
                "node_a",
                "handover runbook",
                vec![],
                0.8,
                100,
            ))?;
            store.write_card(make_card(
                "s2",
                MemScope::SpaceShared,
                "sp_01",
                "shared space asset",
                vec![],
                0.8,
                100,
            ))?;

            let affected = store.apply_offboard_policy(
                "node_a",
                OffboardMemPolicy::DistillHandover,
                Some("node_b"),
            )?;
            assert_eq!(affected, 1);
            let p2 = store.get_card("p2")?.ok_or(ErrCode::MemCardNotFound)?;
            assert_eq!(p2.owner_id, "node_b");
            assert_eq!(p2.mem_tier, MemTier::Warm);
            assert!(store.get_card("s2")?.is_some());
        }

        // 3. PurgePrivate (2) -> deletes ONLY node_a's Private cards, never SpaceShared or GlobalShared
        {
            let mut store = SqliteMemoryStore::open_in_memory()?;
            store.write_card(make_card(
                "p3",
                MemScope::Private,
                "node_a",
                "ephemeral secret",
                vec!["ent_x"],
                0.8,
                100,
            ))?;
            store.write_card(make_card(
                "p_other",
                MemScope::Private,
                "node_b",
                "node b private note",
                vec![],
                0.8,
                100,
            ))?;
            store.write_card(make_card(
                "s3",
                MemScope::SpaceShared,
                "sp_01",
                "shared space asset",
                vec![],
                0.8,
                100,
            ))?;
            store.write_card(make_card(
                "g3",
                MemScope::GlobalShared,
                "global",
                "shared global asset",
                vec![],
                0.8,
                100,
            ))?;

            let affected =
                store.apply_offboard_policy("node_a", OffboardMemPolicy::PurgePrivate, None)?;
            assert_eq!(affected, 1);
            assert!(store.get_card("p3")?.is_none());
            assert!(store.get_card("p_other")?.is_some());
            assert!(store.get_card("s3")?.is_some());
            assert!(store.get_card("g3")?.is_some());
        }

        Ok(())
    }

    #[test]
    fn relations_upsert_and_target_filtering_isolate_peers() -> Result<(), ErrCode> {
        let mut store = SqliteMemoryStore::open_in_memory()?;
        store.upsert_relation(&RelationImpression {
            source_node_id: "node_a".to_string(),
            target_node_id: "node_peer".to_string(),
            affinity: 0.4,
            note: "initial_note".to_string(),
            updated_at: 100,
        })?;
        store.upsert_relation(&RelationImpression {
            source_node_id: "node_a".to_string(),
            target_node_id: "node_peer".to_string(),
            affinity: 0.85,
            note: "updated_note".to_string(),
            updated_at: 110,
        })?;
        store.upsert_relation(&RelationImpression {
            source_node_id: "node_a".to_string(),
            target_node_id: "node_unrelated".to_string(),
            affinity: -0.5,
            note: "unrelated_note".to_string(),
            updated_at: 111,
        })?;
        store.upsert_relation(&RelationImpression {
            source_node_id: "node_other".to_string(),
            target_node_id: "node_peer".to_string(),
            affinity: 0.1,
            note: "other_source".to_string(),
            updated_at: 112,
        })?;

        let all = store.list_relations("node_a")?;
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].target_node_id, "node_peer");
        assert!((all[0].affinity - 0.85).abs() < 1e-6);
        assert_eq!(all[0].note, "updated_note");

        let filtered = store.list_relations_for_targets("node_a", &["node_peer".to_string()])?;
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].target_node_id, "node_peer");

        let empty = store.list_relations_for_targets("node_a", &[])?;
        assert!(empty.is_empty());
        Ok(())
    }

    #[test]
    fn evolution_proposals_crud_and_status_filtering_work() -> Result<(), ErrCode> {
        let mut store = SqliteMemoryStore::open_in_memory()?;
        let p1 = store.create_proposal(EvolutionProposal {
            proposal_id: String::new(),
            node_id: "node_a".to_string(),
            proposed_essence: "essence_v2".to_string(),
            previous_essence: Some("essence_v1".to_string()),
            source_card_ids: vec!["mc_1".to_string()],
            status_code: ProposalStatus::Pending,
            created_at: 100,
        })?;
        assert!(!p1.proposal_id.is_empty());
        assert_eq!(p1.previous_essence.as_deref(), Some("essence_v1"));

        let p2 = store.create_proposal(EvolutionProposal {
            proposal_id: String::new(),
            node_id: "node_b".to_string(),
            proposed_essence: "essence_b2".to_string(),
            previous_essence: None,
            source_card_ids: vec!["mc_2".to_string()],
            status_code: ProposalStatus::Pending,
            created_at: 101,
        })?;

        let fetched = store
            .get_proposal(&p1.proposal_id)?
            .ok_or(ErrCode::InvalidPayload)?;
        assert_eq!(fetched, p1);

        let all_pending = store.list_proposals(None, Some(ProposalStatus::Pending))?;
        assert_eq!(all_pending.len(), 2);

        let node_a_only = store.list_proposals(Some("node_a"), None)?;
        assert_eq!(node_a_only.len(), 1);
        assert_eq!(node_a_only[0].proposal_id, p1.proposal_id);

        let accepted = store.update_proposal_status(&p1.proposal_id, ProposalStatus::Accepted)?;
        assert_eq!(accepted.status_code, ProposalStatus::Accepted);
        assert_eq!(accepted.previous_essence.as_deref(), Some("essence_v1"));

        let remaining_pending = store.list_proposals(None, Some(ProposalStatus::Pending))?;
        assert_eq!(remaining_pending.len(), 1);
        assert_eq!(remaining_pending[0].proposal_id, p2.proposal_id);

        assert_eq!(
            store.update_proposal_status("missing_id", ProposalStatus::Rejected),
            Err(ErrCode::InvalidPayload)
        );
        Ok(())
    }

    #[test]
    fn evolution_proposals_migrates_legacy_db_without_previous_essence() -> Result<(), ErrCode> {
        let conn = Connection::open_in_memory().map_err(|_| ErrCode::InternalError)?;
        conn.execute_batch(
            "CREATE TABLE evolution_proposals (
                proposal_id TEXT PRIMARY KEY,
                node_id TEXT NOT NULL,
                proposed_essence TEXT NOT NULL,
                source_card_ids_json TEXT NOT NULL,
                status_code INTEGER NOT NULL,
                created_at INTEGER NOT NULL
             );
             INSERT INTO evolution_proposals (
                proposal_id, node_id, proposed_essence, source_card_ids_json, status_code, created_at
             ) VALUES ('ep_legacy_1', 'node_old', 'old_v2', '[]', 0, 50);",
        )
        .map_err(|_| ErrCode::InternalError)?;

        let mut store = SqliteMemoryStore::init(conn, None)?;
        let legacy = store
            .get_proposal("ep_legacy_1")?
            .ok_or(ErrCode::InvalidPayload)?;
        assert_eq!(legacy.previous_essence, None);
        assert_eq!(legacy.proposed_essence, "old_v2");

        let updated = store.update_proposal_status_and_previous(
            "ep_legacy_1",
            ProposalStatus::Accepted,
            Some("old_v1"),
        )?;
        assert_eq!(updated.status_code, ProposalStatus::Accepted);
        assert_eq!(updated.previous_essence.as_deref(), Some("old_v1"));
        Ok(())
    }

    #[test]
    fn consolidation_cursor_and_rule_consolidator_are_idempotent() -> Result<(), ErrCode> {
        use crate::consolidation::{RuleConsolidator, SleepConsolidator};

        let mut store = SqliteMemoryStore::open_in_memory()?;
        assert_eq!(store.get_consolidation_cursor("node_a")?, 0);

        store.append_event(&EventLogRecord {
            event_id: "e_1".to_string(),
            space_id: Some("sp_1".to_string()),
            actor_id: "client_b".to_string(),
            op: OpCode::ClientInput,
            payload: serde_json::json!({
                "space_id": "sp_1",
                "target_node_id": "node_a",
                "input_type": 0,
                "content": "inspect cache miss"
            }),
            ts: 100,
        })?;
        store.append_event(&EventLogRecord {
            event_id: "e_2".to_string(),
            space_id: Some("sp_1".to_string()),
            actor_id: "node_a".to_string(),
            op: OpCode::TurnDone,
            payload: serde_json::json!({
                "turn_id": "t_1",
                "status_code": 0,
                "output": "fixed cache ttl"
            }),
            ts: 101,
        })?;
        store.append_event(&EventLogRecord {
            event_id: "e_3".to_string(),
            space_id: Some("sp_1".to_string()),
            actor_id: "node_other".to_string(),
            op: OpCode::TurnDone,
            payload: serde_json::json!({
                "turn_id": "t_2",
                "status_code": 0,
                "output": "other node work"
            }),
            ts: 102,
        })?;

        let cursor_before = store.get_consolidation_cursor("node_a")?;
        let batch1 = store.poll_node_events_after_seq("node_a", cursor_before, 64)?;
        assert_eq!(batch1.len(), 2);
        let max_seq = batch1.last().map_or(cursor_before, |(seq, _)| *seq);
        let events1: Vec<EventLogRecord> = batch1.into_iter().map(|(_, ev)| ev).collect();

        let consolidator = RuleConsolidator::default();
        let cards1 = consolidator.consolidate("node_a", &events1, 200)?;
        assert_eq!(cards1.len(), 1);
        for card in cards1 {
            store.write_card(card)?;
        }
        store.set_consolidation_cursor("node_a", max_seq)?;
        assert_eq!(store.get_consolidation_cursor("node_a")?, max_seq);

        // Second run on same events produces 0 duplicates because cursor advanced.
        let cursor_after = store.get_consolidation_cursor("node_a")?;
        let batch2 = store.poll_node_events_after_seq("node_a", cursor_after, 64)?;
        assert!(batch2.is_empty());

        let stored_cards = store.list_cards_admin(Some(MemScope::Private), Some("node_a"), true)?;
        assert_eq!(stored_cards.len(), 1);
        assert_eq!(stored_cards[0].source_event_ids, vec!["e_1", "e_2"]);
        Ok(())
    }

    #[test]
    fn ext_documents_version_isolation_delete_and_wal_reopen()
    -> Result<(), Box<dyn std::error::Error>> {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let db_path = std::env::temp_dir().join(format!("khora_ext_docs_wal_{nanos}.sqlite"));

        {
            let store = SqliteMemoryStore::open_file(&db_path)?;
            assert_eq!(store.journal_mode()?.to_lowercase(), "wal");

            // Insert starts at version 1.
            let v1 = store.put_ext_doc(
                "ns_alpha",
                "k_layout",
                &serde_json::json!({ "zones": [1, 2], "scale": 1.5 }),
                1_000,
            )?;
            assert_eq!(v1.namespace, "ns_alpha");
            assert_eq!(v1.key, "k_layout");
            assert_eq!(v1.version, 1);
            assert_eq!(v1.updated_at, 1_000);

            // Update increments version to 2.
            let v2 = store.put_ext_doc(
                "ns_alpha",
                "k_layout",
                &serde_json::json!({ "zones": [1, 2, 3], "scale": 2.0 }),
                1_005,
            )?;
            assert_eq!(v2.version, 2);
            assert_eq!(v2.updated_at, 1_005);

            // Second key in same namespace and same key in another namespace stay isolated.
            let other_key = store.put_ext_doc(
                "ns_alpha",
                "k_dict",
                &serde_json::json!({ "entries": { "2": "idle" } }),
                1_006,
            )?;
            assert_eq!(other_key.version, 1);

            let other_ns = store.put_ext_doc(
                "ns_beta",
                "k_layout",
                &serde_json::json!({ "isolated": true }),
                1_007,
            )?;
            assert_eq!(other_ns.version, 1);

            let listed_alpha = store.list_ext_docs("ns_alpha")?;
            assert_eq!(listed_alpha.len(), 2);
            assert_eq!(listed_alpha[0].key, "k_dict");
            assert_eq!(listed_alpha[1].key, "k_layout");
            assert_eq!(listed_alpha[1].version, 2);

            let listed_beta = store.list_ext_docs("ns_beta")?;
            assert_eq!(listed_beta.len(), 1);
            assert_eq!(listed_beta[0].data, serde_json::json!({ "isolated": true }));

            // Delete removes target key only and returns false on repeat delete.
            assert!(store.delete_ext_doc("ns_alpha", "k_dict")?);
            assert!(!store.delete_ext_doc("ns_alpha", "k_dict")?);
            assert_eq!(store.get_ext_doc("ns_alpha", "k_dict")?, None);
        }

        // Reopen WAL database and confirm persisted state and continued version incrementing.
        {
            let reopened = SqliteMemoryStore::open_file(&db_path)?;
            let loaded = reopened
                .get_ext_doc("ns_alpha", "k_layout")?
                .ok_or(ErrCode::ExtDocNotFound)?;
            assert_eq!(loaded.version, 2);
            assert_eq!(
                loaded.data,
                serde_json::json!({ "zones": [1, 2, 3], "scale": 2.0 })
            );
            assert_eq!(loaded.updated_at, 1_005);

            let v3 = reopened.put_ext_doc(
                "ns_alpha",
                "k_layout",
                &serde_json::json!({ "zones": [4] }),
                1_010,
            )?;
            assert_eq!(v3.version, 3);

            let beta_loaded = reopened
                .get_ext_doc("ns_beta", "k_layout")?
                .ok_or(ErrCode::ExtDocNotFound)?;
            assert_eq!(beta_loaded.version, 1);
        }

        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(format!("{}-wal", db_path.display()));
        let _ = std::fs::remove_file(format!("{}-shm", db_path.display()));
        Ok(())
    }

    #[test]
    fn query_node_records_filters_orders_and_paginates_by_cursor() -> Result<(), ErrCode> {
        let mut store = SqliteMemoryStore::open_in_memory()?;

        // 1. ClientInput targeted at node_a in sp_01
        store.append_event(&EventLogRecord {
            event_id: "e_1".to_string(),
            space_id: Some("sp_01".to_string()),
            actor_id: "client_b".to_string(),
            op: OpCode::ClientInput,
            payload: serde_json::json!({
                "space_id": "sp_01",
                "target_node_id": "node_a",
                "input_type": 0,
                "content": "hello node_a"
            }),
            ts: 100,
        })?;

        // 2. Unrelated event for node_b (must be excluded)
        store.append_event(&EventLogRecord {
            event_id: "e_2".to_string(),
            space_id: Some("sp_01".to_string()),
            actor_id: "node_b".to_string(),
            op: OpCode::TurnDone,
            payload: serde_json::json!({
                "turn_id": "t_b",
                "status_code": 0,
                "output": "other node"
            }),
            ts: 101,
        })?;

        // 3. ApprovalPendingBroadcast (404) targeting node_a
        store.append_event(&EventLogRecord {
            event_id: "e_3".to_string(),
            space_id: Some("sp_01".to_string()),
            actor_id: "hub_sys".to_string(),
            op: OpCode::ApprovalPendingBroadcast,
            payload: serde_json::json!({
                "approval_id": "apr_1",
                "node_id": "node_a",
                "turn_id": "t_1",
                "tool_id": "fs.write"
            }),
            ts: 102,
        })?;

        // 4. ApprovalDecision (209) by operator targeting node_a
        store.append_event(&EventLogRecord {
            event_id: "e_4".to_string(),
            space_id: Some("sp_01".to_string()),
            actor_id: "operator".to_string(),
            op: OpCode::ApprovalDecision,
            payload: serde_json::json!({
                "approval_id": "apr_1",
                "decision": 1,
                "node_id": "node_a"
            }),
            ts: 103,
        })?;

        // 5. TurnDone (204) by node_a in sp_02
        store.append_event(&EventLogRecord {
            event_id: "e_5".to_string(),
            space_id: Some("sp_02".to_string()),
            actor_id: "node_a".to_string(),
            op: OpCode::TurnDone,
            payload: serde_json::json!({
                "turn_id": "t_1",
                "status_code": 0,
                "output": "done_a",
                "phases": [{ "phase_code": 1, "content": "thinking" }]
            }),
            ts: 104,
        })?;

        // Zero limit returns empty cleanly.
        let empty = store.query_node_records("node_a", None, None, None, 0)?;
        assert_eq!(empty.node_id, "node_a");
        assert!(empty.records.is_empty());
        assert!(!empty.has_more);
        assert_eq!(empty.next_before_seq, None);

        // Page 1 (limit=2): newest first (e_5, e_4), has_more=true.
        let page1 = store.query_node_records("node_a", None, None, None, 2)?;
        assert_eq!(page1.node_id, "node_a");
        assert_eq!(page1.records.len(), 2);
        assert_eq!(page1.records[0].event_id, "e_5");
        assert_eq!(page1.records[1].event_id, "e_4");
        assert!(page1.records[0].seq_id > page1.records[1].seq_id);
        assert!(page1.has_more);
        assert_eq!(page1.next_before_seq, Some(page1.records[1].seq_id));

        // Page 2 using next_before_seq: (e_3, e_1), has_more=false.
        let page2 = store.query_node_records("node_a", None, None, page1.next_before_seq, 2)?;
        assert_eq!(page2.records.len(), 2);
        assert_eq!(page2.records[0].event_id, "e_3");
        assert_eq!(page2.records[1].event_id, "e_1");
        assert!(!page2.has_more);
        assert_eq!(page2.next_before_seq, None);

        // Filter by space_id = sp_01
        let sp1 = store.query_node_records("node_a", Some("sp_01"), None, None, 10)?;
        let sp1_ids: Vec<&str> = sp1.records.iter().map(|r| r.event_id.as_str()).collect();
        assert_eq!(sp1_ids, vec!["e_4", "e_3", "e_1"]);

        // Filter by ops = [201, 204]
        let ops_filtered = store.query_node_records("node_a", None, Some(&[201, 204]), None, 10)?;
        let ops_ids: Vec<&str> = ops_filtered
            .records
            .iter()
            .map(|r| r.event_id.as_str())
            .collect();
        assert_eq!(ops_ids, vec!["e_5", "e_1"]);

        Ok(())
    }

    #[test]
    fn hippocampal_cjk_bm25_recalls_chinese_memories_without_embedder() -> Result<(), ErrCode> {
        let mut store = SqliteMemoryStore::open_in_memory()?;
        // "\u{672c}\u{673a}\u{4ee3}\u{7406}\u{7aef}\u{53e3} 7890 \u{9700}\u{8981}\u{5173}\u{95ed}\u{4ee5}\u{907f}\u{514d} WebSocket \u{8d85}\u{65f6}"
        let cjk_proxy = "\u{672c}\u{673a}\u{4ee3}\u{7406}\u{7aef}\u{53e3} 7890 \u{9700}\u{8981}\u{5173}\u{95ed}\u{4ee5}\u{907f}\u{514d} WebSocket \u{8d85}\u{65f6}";
        // "\u{5496}\u{5561}\u{673a}\u{6bcf}\u{5929}\u{4e0a}\u{5348}\u{5341}\u{70b9}\u{6e05}\u{6d17}\u{4e00}\u{6b21}"
        let cjk_coffee = "\u{5496}\u{5561}\u{673a}\u{6bcf}\u{5929}\u{4e0a}\u{5348}\u{5341}\u{70b9}\u{6e05}\u{6d17}\u{4e00}\u{6b21}";

        let id_proxy = store.write_card(MemoryCard {
            card_id: String::new(),
            mem_scope: MemScope::Private,
            owner_id: "n_mac".to_string(),
            mem_tier: MemTier::Hot,
            pinned: false,
            summary: cjk_proxy.to_string(),
            entity_ids: vec!["net_proxy".to_string()],
            source_event_ids: vec![],
            importance: 0.85,
            heat_score: 0.85,
            recall_count: 0,
            created_at: 1_000,
            last_recalled_at: 1_000,
        })?;
        let _id_coffee = store.write_card(MemoryCard {
            card_id: String::new(),
            mem_scope: MemScope::Private,
            owner_id: "n_mac".to_string(),
            mem_tier: MemTier::Hot,
            pinned: false,
            summary: cjk_coffee.to_string(),
            entity_ids: vec!["lounge".to_string()],
            source_event_ids: vec![],
            importance: 0.90,
            heat_score: 0.90,
            recall_count: 0,
            created_at: 5_000,
            last_recalled_at: 5_000,
        })?;

        // Query: "\u{4ee3}\u{7406}\u{7aef}\u{53e3}\u{600e}\u{4e48}\u{914d}\u{7f6e}" (no spaces, pure CJK)
        let query = "\u{4ee3}\u{7406}\u{7aef}\u{53e3}\u{600e}\u{4e48}\u{914d}\u{7f6e}";
        let recalled = store.recall_hippocampal(
            "n_mac",
            None,
            &[],
            query,
            &[MemScope::Private],
            512,
            false,
            6_000,
        )?;
        assert_eq!(recalled.len(), 1);
        assert_eq!(recalled[0].card_id, id_proxy);
        Ok(())
    }

    #[test]
    fn hippocampal_two_hop_synaptic_spreading_recalls_zero_lexical_overlap_card()
    -> Result<(), ErrCode> {
        let mut store = SqliteMemoryStore::open_in_memory()?;
        let id_a = store.write_card(MemoryCard {
            card_id: String::new(),
            mem_scope: MemScope::Private,
            owner_id: "n_dev".to_string(),
            mem_tier: MemTier::Hot,
            pinned: false,
            summary: "wireguard tunnel mtu mismatch causes handshake stall".to_string(),
            entity_ids: vec!["wg0".to_string()],
            source_event_ids: vec![],
            importance: 0.85,
            heat_score: 0.85,
            recall_count: 0,
            created_at: 1_000,
            last_recalled_at: 1_000,
        })?;
        let id_b = store.write_card(MemoryCard {
            card_id: String::new(),
            mem_scope: MemScope::Private,
            owner_id: "n_dev".to_string(),
            mem_tier: MemTier::Hot,
            pinned: false,
            summary: "docker daemon bridge subnet overlaps host vpn range".to_string(),
            entity_ids: vec!["docker0".to_string()],
            source_event_ids: vec![],
            importance: 0.82,
            heat_score: 0.82,
            recall_count: 0,
            created_at: 5_000,
            last_recalled_at: 5_000,
        })?;
        let id_c = store.write_card(MemoryCard {
            card_id: String::new(),
            mem_scope: MemScope::Private,
            owner_id: "n_dev".to_string(),
            mem_tier: MemTier::Hot,
            pinned: false,
            summary: "override daemon json default address pools to 172.30.0.0/16".to_string(),
            entity_ids: vec!["fix_pool".to_string()],
            source_event_ids: vec![],
            importance: 0.88,
            heat_score: 0.88,
            recall_count: 0,
            created_at: 9_000,
            last_recalled_at: 9_000,
        })?;

        // Wire Hebbian chain A <-> B <-> C (0 literal overlap between query "wireguard" and C).
        store.upsert_synapse("n_dev", &id_a, &id_b, 0.85, "co_recall", 9_100)?;
        store.upsert_synapse("n_dev", &id_b, &id_c, 0.85, "co_recall", 9_100)?;

        let recalled = store.recall_hippocampal(
            "n_dev",
            None,
            &[],
            "wireguard handshake stall",
            &[MemScope::Private],
            1024,
            false,
            9_500,
        )?;
        let ids: Vec<&str> = recalled.iter().map(|c| c.card_id.as_str()).collect();
        assert!(ids.contains(&id_a.as_str()));
        assert!(ids.contains(&id_b.as_str()));
        assert!(ids.contains(&id_c.as_str()));
        Ok(())
    }

    #[test]
    fn hippocampal_casual_unrelated_greeting_returns_zero_cards() -> Result<(), ErrCode> {
        let mut store = SqliteMemoryStore::open_in_memory()?;
        store.write_card(MemoryCard {
            card_id: String::new(),
            mem_scope: MemScope::Private,
            owner_id: "n_dev".to_string(),
            mem_tier: MemTier::Hot,
            pinned: false,
            summary: "postgres replica lag spikes during nightly vacuum".to_string(),
            entity_ids: vec!["pg_replica".to_string()],
            source_event_ids: vec![],
            importance: 0.95,
            heat_score: 0.95,
            recall_count: 3,
            created_at: 1_000,
            last_recalled_at: 1_000,
        })?;

        // Casual greeting: "\u{65e9}\u{4e0a}\u{597d}\u{5440}" / "hello there"
        let peers = vec!["n_peer".to_string()];
        let recalled_cjk = store.recall_hippocampal(
            "n_dev",
            Some("sp_office"),
            &peers,
            "\u{65e9}\u{4e0a}\u{597d}\u{5440}",
            &[MemScope::Private],
            512,
            false,
            1_200,
        )?;
        assert!(recalled_cjk.is_empty());

        let recalled_en = store.recall_hippocampal(
            "n_dev",
            Some("sp_office"),
            &peers,
            "hello there",
            &[MemScope::Private],
            512,
            false,
            1_205,
        )?;
        assert!(recalled_en.is_empty());
        Ok(())
    }

    #[test]
    fn hippocampal_strict_private_isolation_across_hosts() -> Result<(), ErrCode> {
        let mut store = SqliteMemoryStore::open_in_memory()?;
        store.write_card(MemoryCard {
            card_id: String::new(),
            mem_scope: MemScope::Private,
            owner_id: "n_win".to_string(),
            mem_tier: MemTier::Hot,
            pinned: false,
            summary: "repo checkout at C:\\Users\\dev\\khora build uses msvc".to_string(),
            entity_ids: vec!["repo_khora".to_string()],
            source_event_ids: vec![],
            importance: 0.9,
            heat_score: 0.9,
            recall_count: 0,
            created_at: 1_000,
            last_recalled_at: 1_000,
        })?;

        let win_peer = vec!["n_win".to_string()];
        let mac_recall = store.recall_hippocampal(
            "n_mac",
            Some("sp_team"),
            &win_peer,
            "repo checkout khora build",
            &[MemScope::Private],
            512,
            false,
            1_100,
        )?;
        assert!(mac_recall.is_empty());

        let mac_peer = vec!["n_mac".to_string()];
        let win_recall = store.recall_hippocampal(
            "n_win",
            Some("sp_team"),
            &mac_peer,
            "repo checkout khora build",
            &[MemScope::Private],
            512,
            false,
            1_100,
        )?;
        assert_eq!(win_recall.len(), 1);
        Ok(())
    }

    #[test]
    fn append_event_and_put_ext_docs_rolls_back_atomically_on_trigger_abort()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut store = SqliteMemoryStore::open_in_memory()?;
        store.put_ext_doc(
            "khora.side_effects",
            "ledger",
            &serde_json::json!({ "records": [{ "business_executions": 0 }] }),
            10,
        )?;
        store.conn.execute_batch(
            r#"CREATE TRIGGER fail_receipt BEFORE UPDATE ON ext_documents
               WHEN NEW.namespace='khora.side_effects' AND NEW.doc_key='ledger'
               AND instr(NEW.data_json,'"business_executions":1')>0
               BEGIN SELECT RAISE(ABORT,'isolated receipt fault'); END;"#,
        )?;
        let ev = EventLogRecord {
            event_id: "ev_atomic_1".to_string(),
            space_id: Some("sp_ops".to_string()),
            actor_id: "n_win".to_string(),
            op: OpCode::TurnStreamBroadcast,
            payload: serde_json::json!({ "delta": "atomic message" }),
            ts: 11,
        };
        let committed_doc = serde_json::json!({ "records": [{ "business_executions": 1 }] });
        let err = store.append_event_and_put_ext_docs(
            &ev,
            &[("khora.side_effects", "ledger", &committed_doc)],
            11,
        );
        assert_eq!(err, Err(ErrCode::InternalError));
        // Event log MUST have rolled back together with ext_documents!
        assert!(store.poll_events(Some("sp_ops"), None, 50)?.is_empty());

        store.conn.execute_batch("DROP TRIGGER fail_receipt;")?;
        store.append_event_and_put_ext_docs(
            &ev,
            &[("khora.side_effects", "ledger", &committed_doc)],
            12,
        )?;
        assert_eq!(store.poll_events(Some("sp_ops"), None, 50)?.len(), 1);
        let doc = store
            .get_ext_doc("khora.side_effects", "ledger")?
            .ok_or(ErrCode::InternalError)?;
        assert_eq!(doc.data, committed_doc);
        Ok(())
    }

    #[test]
    fn append_events_and_put_ext_docs_atomic_multi_event_and_max_event_seq_gap()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut store = SqliteMemoryStore::open_in_memory()?;
        store.put_ext_doc(
            "khora.side_effects",
            "ledger",
            &serde_json::json!({ "records": [{ "business_executions": 0 }] }),
            10,
        )?;
        store.conn.execute_batch(
            r#"CREATE TRIGGER fail_multi BEFORE UPDATE ON ext_documents
               WHEN NEW.namespace='khora.side_effects' AND NEW.doc_key='ledger'
               AND instr(NEW.data_json,'"business_executions":1')>0
               BEGIN SELECT RAISE(ABORT,'isolated multi-event fault'); END;"#,
        )?;
        let ev_peer = EventLogRecord {
            event_id: "e_7".to_string(),
            space_id: Some("sp_ops".to_string()),
            actor_id: "n_win".to_string(),
            op: OpCode::ClientInput,
            payload: serde_json::json!({ "content": "peer reply" }),
            ts: 11,
        };
        let ev_speak = EventLogRecord {
            event_id: "e_6".to_string(),
            space_id: Some("sp_ops".to_string()),
            actor_id: "n_win".to_string(),
            op: OpCode::TurnStreamBroadcast,
            payload: serde_json::json!({ "delta": "peer reply" }),
            ts: 11,
        };
        let in_flight_doc =
            serde_json::json!({ "turns": [{ "turn_id": "t_1", "node_id": "n_mac" }] });
        let ledger_doc = serde_json::json!({ "records": [{ "business_executions": 1 }] });
        let err = store.append_events_and_put_ext_docs(
            &[ev_peer.clone(), ev_speak.clone()],
            &[
                ("khora.reliability", "in_flight_turns", &in_flight_doc),
                ("khora.side_effects", "ledger", &ledger_doc),
            ],
            11,
        );
        assert_eq!(err, Err(ErrCode::InternalError));
        // BOTH op=201 and op=403 AND in_flight_turns MUST have rolled back atomically!
        assert!(store.poll_events(Some("sp_ops"), None, 50)?.is_empty());
        assert!(
            store
                .get_ext_doc("khora.reliability", "in_flight_turns")?
                .is_none()
        );

        store.conn.execute_batch("DROP TRIGGER fail_multi;")?;
        store.append_events_and_put_ext_docs(
            &[ev_peer, ev_speak],
            &[
                ("khora.reliability", "in_flight_turns", &in_flight_doc),
                ("khora.side_effects", "ledger", &ledger_doc),
            ],
            12,
        )?;
        assert_eq!(store.poll_events(Some("sp_ops"), None, 50)?.len(), 2);
        // Only 2 rows in event_log (seq_id=1..2), yet event_id reached "e_7" -> max_event_seq MUST return 7!
        assert_eq!(store.max_event_seq()?, 7);
        Ok(())
    }

    #[test]
    fn write_or_reinforce_card_merges_near_duplicates_across_category_prefixes()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut store = SqliteMemoryStore::open_in_memory()?;
        let make_card = |summary: &str, ts: i64| MemoryCard {
            card_id: String::new(),
            mem_scope: MemScope::Private,
            owner_id: "n_codex".to_string(),
            mem_tier: MemTier::Hot,
            pinned: false,
            summary: summary.to_string(),
            entity_ids: vec!["znet-observer".to_string()],
            source_event_ids: Vec::new(),
            importance: 0.75,
            heat_score: 0.75,
            recall_count: 0,
            created_at: ts,
            last_recalled_at: ts,
        };

        let (id1, created1) = store.write_or_reinforce_card(make_card(
            "[Ops] Read-only 6h observer check: analyze ~/.znet-observer/ daily jsonl for dropouts, DNS, proxy, and Mac sleep gaps.",
            1_000,
        ))?;
        assert!(created1);

        // Rephrased version with a different [Category] prefix must reinforce id1, NOT create a 2nd card!
        let (id2, created2) = store.write_or_reinforce_card(make_card(
            "[Workflow] 6h read-only observer check: inspect ~/.znet-observer/ daily jsonl for dropouts, DNS, proxy, and Mac sleep gaps.",
            1_100,
        ))?;
        assert!(!created2);
        assert_eq!(id2, id1);

        // Distinct durable topic must create a separate card.
        let (id3, created3) = store.write_or_reinforce_card(make_card(
            "[Build] Cargo disk hygiene: check free disk space before compiling and always reuse existing target/ cache.",
            1_200,
        ))?;
        assert!(created3);
        assert_ne!(id3, id1);

        let cards = store.list_cards_admin(Some(MemScope::Private), Some("n_codex"), false)?;
        assert_eq!(cards.len(), 2);
        let reinforced = cards
            .iter()
            .find(|c| c.card_id == id1)
            .ok_or("missing reinforced card")?;
        assert_eq!(reinforced.recall_count, 1);
        Ok(())
    }
}
