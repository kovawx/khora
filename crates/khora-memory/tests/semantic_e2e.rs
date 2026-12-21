//! Mock HTTP E2E tests for optional semantic embeddings (`/v1/embeddings`)
//! and `OpenAiCompatConsolidator` (`/v1/chat/completions`) in `khora-memory`.

use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use khora_memory::{
    ConsolidatorConfig, EmbedderConfig, MemoryStore, OpenAiCompatConsolidator,
    OpenAiCompatEmbedder, SleepConsolidator, SqliteMemoryStore,
};
use khora_proto::{EventLogRecord, MemScope, MemTier, MemoryCard, OpCode};
use serde_json::{Value, json};
use tokio::net::TcpListener;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

static DB_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDbFile(PathBuf);

impl TempDbFile {
    fn new(tag: &str) -> Self {
        let n = DB_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!(
            "khora_mem_sem_{tag}_{}_{}.db",
            std::process::id(),
            n
        ));
        Self(path)
    }
}

impl Drop for TempDbFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
        let _ = fs::remove_file(format!("{}-wal", self.0.display()));
        let _ = fs::remove_file(format!("{}-shm", self.0.display()));
    }
}

fn mock_vector_for_text(text: &str) -> Vec<f32> {
    let lower = text.to_lowercase();
    // Map semantically related concepts ("latency"/"slow"/"p99" vs "database"/"pg"/"connection")
    // into orthogonal axes with zero lexical overlap required.
    let db_axis = if lower.contains("postgres")
        || lower.contains("pg_pool")
        || lower.contains("database")
        || lower.contains("sql_conn")
    {
        1.0
    } else {
        0.0
    };
    let net_axis = if lower.contains("tls") || lower.contains("dns") || lower.contains("socket") {
        1.0
    } else {
        0.0
    };
    let ui_axis = if lower.contains("canvas") || lower.contains("svg") {
        1.0
    } else {
        0.0
    };
    if db_axis == 0.0 && net_axis == 0.0 && ui_axis == 0.0 {
        vec![0.0, 0.0, 0.0, 1.0]
    } else {
        vec![db_axis, net_axis, ui_axis, 0.0]
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn optional_embeddings_persist_in_sqlite_and_enable_zero_lexical_recall_with_1hop()
-> TestResult {
    let embed_calls = Arc::new(AtomicUsize::new(0));
    let calls_ref = Arc::clone(&embed_calls);

    let app = Router::new().route(
        "/v1/embeddings",
        post(move |Json(body): Json<Value>| {
            let calls_ref = Arc::clone(&calls_ref);
            async move {
                calls_ref.fetch_add(1, Ordering::Relaxed);
                let input = body["input"].as_str().unwrap_or("");
                let vec = mock_vector_for_text(input);
                (
                    StatusCode::OK,
                    Json(json!({
                        "object": "list",
                        "data": [{
                            "object": "embedding",
                            "index": 0,
                            "embedding": vec
                        }]
                    })),
                )
            }
        }),
    );

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let db_file = TempDbFile::new("embed");
    let embedder = Arc::new(OpenAiCompatEmbedder::new(EmbedderConfig::new(
        format!("http://{addr}"),
        "text-embedding-3-small",
        Some("sk-mock".to_string()),
    ))?);

    // 1. Write 3 cards with embedder enabled -> persisted into SQLite memory_card_embeddings.
    let (db_card_id, hop_card_id) = {
        let mut store = SqliteMemoryStore::open_file(&db_file.0)?
            .with_embedder(Arc::clone(&embedder) as Arc<dyn khora_memory::EmbeddingProvider>);

        let c_db = store.write_card(MemoryCard {
            card_id: String::new(),
            mem_scope: MemScope::Private,
            owner_id: "node_a".to_string(),
            mem_tier: MemTier::Hot,
            pinned: false,
            summary: "postgres max_clients saturated".to_string(),
            entity_ids: vec!["ent_cluster_9".to_string()],
            source_event_ids: vec!["e_1".to_string()],
            importance: 0.8,
            heat_score: 0.8,
            recall_count: 0,
            created_at: 100,
            last_recalled_at: 100,
        })?;
        // 1-hop neighbor sharing ent_cluster_9 but unrelated text/vector.
        let c_hop = store.write_card(MemoryCard {
            card_id: String::new(),
            mem_scope: MemScope::Private,
            owner_id: "node_a".to_string(),
            mem_tier: MemTier::Hot,
            pinned: false,
            summary: "runbook alpha restart order".to_string(),
            entity_ids: vec!["ent_cluster_9".to_string()],
            source_event_ids: vec!["e_2".to_string()],
            importance: 0.7,
            heat_score: 0.7,
            recall_count: 0,
            created_at: 101,
            last_recalled_at: 101,
        })?;
        let _c_ui = store.write_card(MemoryCard {
            card_id: String::new(),
            mem_scope: MemScope::Private,
            owner_id: "node_a".to_string(),
            mem_tier: MemTier::Hot,
            pinned: false,
            summary: "canvas svg viewport resize".to_string(),
            entity_ids: vec!["ent_ui".to_string()],
            source_event_ids: vec!["e_3".to_string()],
            importance: 0.9,
            heat_score: 0.9,
            recall_count: 0,
            created_at: 102,
            last_recalled_at: 102,
        })?;

        assert_eq!(
            store.get_card_embedding(&c_db)?,
            Some(vec![1.0, 0.0, 0.0, 0.0])
        );
        (c_db, c_hop)
    };
    assert_eq!(embed_calls.load(Ordering::Relaxed), 3);

    // 2. Reopen SQLite file: without embedder (0-Token default), zero-lexical query "sql_conn"
    // makes 0 HTTP calls and returns empty; with embedder, recalls c_db + 1-hop c_hop!
    {
        let mut store_zero = SqliteMemoryStore::open_file(&db_file.0)?;
        let before = embed_calls.load(Ordering::Relaxed);
        let empty = store_zero.recall_associative(
            "node_a",
            None,
            "sql_conn",
            &[MemScope::Private],
            512,
            false,
            200,
        )?;
        assert_eq!(embed_calls.load(Ordering::Relaxed), before);
        assert!(empty.is_empty());

        store_zero.set_embedder(Some(embedder));
        let recalled = store_zero.recall_associative(
            "node_a",
            None,
            "sql_conn",
            &[MemScope::Private],
            512,
            false,
            201,
        )?;
        assert_eq!(embed_calls.load(Ordering::Relaxed), before + 1);
        let ids: Vec<&str> = recalled.iter().map(|c| c.card_id.as_str()).collect();
        assert_eq!(ids, vec![db_card_id.as_str(), hop_card_id.as_str()]);
    }

    srv.abort();
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn openai_compat_consolidator_distills_via_http_and_falls_back_on_error() -> TestResult {
    let llm_calls = Arc::new(AtomicUsize::new(0));
    let calls_ok = Arc::clone(&llm_calls);

    let app = Router::new()
        .route(
            "/ok/v1/chat/completions",
            post(move |Json(_body): Json<Value>| {
                let calls_ok = Arc::clone(&calls_ok);
                async move {
                    calls_ok.fetch_add(1, Ordering::Relaxed);
                    let content = "```json\n{\"cards\":[{\"summary\":\"distilled_db_fix_pool_32\",\"entity_ids\":[\"pg_pool\",\"sp_01\"],\"source_event_ids\":[\"e_2\",\"e_3\",\"invalid_hallucinated_id\"],\"importance\":0.88}]}\n```";
                    (
                        StatusCode::OK,
                        Json(json!({
                            "choices": [{
                                "message": {
                                    "role": "assistant",
                                    "content": content
                                }
                            }]
                        })),
                    )
                }
            }),
        )
        .route(
            "/fail/v1/chat/completions",
            post(|| async { (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "err_code": 3002 }))) }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let events = vec![
        EventLogRecord {
            event_id: "e_1".to_string(),
            space_id: Some("sp_01".to_string()),
            actor_id: "node_a".to_string(),
            op: OpCode::NodeStateChange,
            payload: json!({ "next_state": 3 }),
            ts: 100,
        },
        EventLogRecord {
            event_id: "e_2".to_string(),
            space_id: Some("sp_01".to_string()),
            actor_id: "client_b".to_string(),
            op: OpCode::ClientInput,
            payload: json!({ "content": "fix db timeout" }),
            ts: 101,
        },
        EventLogRecord {
            event_id: "e_3".to_string(),
            space_id: Some("sp_01".to_string()),
            actor_id: "node_a".to_string(),
            op: OpCode::TurnDone,
            payload: json!({ "turn_id": "t_1", "output": "set pool to 32" }),
            ts: 102,
        },
    ];

    let ok_consolidator = OpenAiCompatConsolidator::new(ConsolidatorConfig::new(
        format!("http://{addr}/ok"),
        "gpt-4o-mini",
        Some("sk-consolidate".to_string()),
    ))?;

    // Non-relevant events only -> 0 HTTP calls.
    let none = ok_consolidator.consolidate("node_a", &events[..1], 200)?;
    assert!(none.is_empty());
    assert_eq!(llm_calls.load(Ordering::Relaxed), 0);

    // Relevant batch -> 1 HTTP call, strips fence, filters hallucinated source_event_ids.
    let distilled = ok_consolidator.consolidate("node_a", &events, 200)?;
    assert_eq!(llm_calls.load(Ordering::Relaxed), 1);
    assert_eq!(distilled.len(), 1);
    assert_eq!(distilled[0].summary, "distilled_db_fix_pool_32");
    assert_eq!(distilled[0].mem_scope, MemScope::Private);
    assert_eq!(distilled[0].owner_id, "node_a");
    assert_eq!(distilled[0].source_event_ids, vec!["e_2", "e_3"]);
    assert_eq!(distilled[0].entity_ids, vec!["pg_pool", "sp_01"]);

    // Failing endpoint with fallback_to_rule=true degrades cleanly to 0-Token RuleConsolidator.
    let fallback_consolidator = OpenAiCompatConsolidator::new(ConsolidatorConfig::new(
        format!("http://{addr}/fail"),
        "gpt-4o-mini",
        None,
    ))?;
    let ruled = fallback_consolidator.consolidate("node_a", &events, 201)?;
    assert_eq!(ruled.len(), 1);
    assert!(ruled[0].summary.contains("201:fix db timeout"));

    srv.abort();
    Ok(())
}
