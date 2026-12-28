//! Shared daemon state bridging `khora-core::HubEngine` with bounded live WebSocket connections.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use khora_core::{
    ApprovalResolutionOutcome, DailyCostGuardrailAlert, DecayConfig, DispatchInstruction,
    GoalSweepOutcome, HubEngine, ScheduleSweepOutcome, ToolExecOutcome,
};
use khora_proto::{
    ApprovalDecision, ApprovalDecisionPayload, ApprovalTimeoutAction, ClientInputPayload, Envelope,
    ErrCode, ErrorBody, EvolutionProposal, MetaSyncPayload, NodeControlPayload, NodeMeta,
    NodeMetaPatchPayload, OffboardReqPayload, OffboardResPayload, OpCode, PROTOCOL_VERSION,
    ProvisionNodeRequest, ReasonCode, ReflectRelationBody, ReflectRelationResponse,
    SecurityPolicy, StateChangePayload, StimulusKind, ToolExecResPayload, WorldStimulusRequest,
    WorldStimulusResponse,
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::mpsc::error::TrySendError;
use tokio::sync::{mpsc, oneshot};

use crate::action_links::{
    ACTION_LINK_SECRET_EXT_KEY, ACTION_LINK_SECRET_EXT_NS, ActionLinkManager,
};
use crate::auth::TokenStore;
use crate::channels::ChannelRuntimeStatus;

/// Default bounded outbound queue capacity per live `/v1/ws/node` connection.
pub const DEFAULT_NODE_OUTBOUND_CAPACITY: usize = 256;

#[derive(Debug, Clone)]
struct LiveNodeConn {
    conn_id: u64,
    session_epoch: u64,
    tx: mpsc::Sender<Envelope>,
    shutdown_tx: Arc<Mutex<Option<oneshot::Sender<()>>>>,
}

/// Shared application state for `khorad` HTTP and WebSocket handlers.
#[derive(Debug)]
pub struct HubState {
    engine: Arc<HubEngine>,
    tokens: Arc<TokenStore>,
    node_conns: RwLock<HashMap<String, LiveNodeConn>>,
    approval_waiters: Mutex<HashMap<String, oneshot::Sender<ApprovalDecision>>>,
    notified_terminal_goals: Mutex<HashSet<(String, u8, i64)>>,
    action_links: ActionLinkManager,
    channels_reload_notify: Arc<tokio::sync::Notify>,
    channel_statuses: RwLock<HashMap<String, ChannelRuntimeStatus>>,
    live_channel_waiters: Mutex<HashSet<String>>,
    zombie_cancel_sent_at: Mutex<HashMap<(String, String), i64>>,
    media_dir: PathBuf,
    releases_dir: PathBuf,
    media_seq: AtomicU64,
    outbound_capacity: usize,
    out_seq: AtomicU64,
    conn_seq: AtomicU64,
    idempotent_dispatch_lock: Mutex<()>,
}

pub const PROVISIONED_TOKENS_EXT_NS: &str = "khora.auth";
const PROVISIONED_TOKENS_EXT_KEY: &str = "provisioned_nodes";

impl HubState {
    #[must_use]
    pub fn new(engine: Arc<HubEngine>, tokens: Arc<TokenStore>) -> Self {
        Self::with_outbound_capacity(engine, tokens, DEFAULT_NODE_OUTBOUND_CAPACITY)
    }

    /// Creates `HubState` with an explicit bounded per-node outbound WS queue capacity
    /// and hydrates any previously provisioned node tokens persisted in SQLite.
    #[must_use]
    pub fn with_outbound_capacity(
        engine: Arc<HubEngine>,
        tokens: Arc<TokenStore>,
        outbound_capacity: usize,
    ) -> Self {
        if let Ok(doc) = engine.get_ext_doc(PROVISIONED_TOKENS_EXT_NS, PROVISIONED_TOKENS_EXT_KEY)
            && let Some(map) = doc
                .data
                .get("tokens")
                .and_then(serde_json::Value::as_object)
        {
            for (nid, tok_val) in map {
                if let Some(tok) = tok_val.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    let _ = tokens.insert_token(tok, nid.clone(), khora_proto::TokenRole::Node);
                }
            }
        }
        let action_secret = engine
            .get_ext_doc(ACTION_LINK_SECRET_EXT_NS, ACTION_LINK_SECRET_EXT_KEY)
            .ok()
            .and_then(|d| {
                d.data
                    .get("secret_hex")
                    .and_then(serde_json::Value::as_str)
                    .and_then(ActionLinkManager::parse_secret_hex)
            })
            .unwrap_or_else(|| {
                let fresh = ActionLinkManager::generate_secret();
                let now_ts = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs() as i64;
                let _ = engine.put_ext_doc(
                    ACTION_LINK_SECRET_EXT_NS,
                    ACTION_LINK_SECRET_EXT_KEY,
                    json!({ "secret_hex": ActionLinkManager::secret_hex(&fresh) }),
                    now_ts,
                );
                fresh
            });
        let state = Self {
            engine,
            tokens,
            node_conns: RwLock::new(HashMap::new()),
            approval_waiters: Mutex::new(HashMap::new()),
            notified_terminal_goals: Mutex::new(HashSet::new()),
            action_links: ActionLinkManager::from_secret(action_secret),
            channels_reload_notify: Arc::new(tokio::sync::Notify::new()),
            channel_statuses: RwLock::new(HashMap::new()),
            live_channel_waiters: Mutex::new(HashSet::new()),
            zombie_cancel_sent_at: Mutex::new(HashMap::new()),
            media_dir: crate::media::resolve_default_media_dir(),
            releases_dir: crate::releases::resolve_default_releases_dir(),
            media_seq: AtomicU64::new(1),
            outbound_capacity: outbound_capacity.max(1),
            out_seq: AtomicU64::new(1),
            conn_seq: AtomicU64::new(1),
            idempotent_dispatch_lock: Mutex::new(()),
        };
        crate::access::hydrate_access_passes(&state);
        state
    }

    /// Persists a dynamically provisioned node Bearer token in internal SQLite storage so
    /// external agents automatically reconnect after `khora-hub` restarts without re-provisioning.
    pub fn persist_provisioned_node_token(
        &self,
        node_id: &str,
        raw_token: &str,
    ) -> Result<(), ErrCode> {
        let mut map = self
            .engine
            .get_ext_doc(PROVISIONED_TOKENS_EXT_NS, PROVISIONED_TOKENS_EXT_KEY)
            .ok()
            .and_then(|d| {
                d.data
                    .get("tokens")
                    .and_then(serde_json::Value::as_object)
                    .cloned()
            })
            .unwrap_or_default();
        map.insert(
            node_id.to_string(),
            serde_json::Value::String(raw_token.to_string()),
        );
        let _ = self.engine.put_ext_doc(
            PROVISIONED_TOKENS_EXT_NS,
            PROVISIONED_TOKENS_EXT_KEY,
            serde_json::json!({
                "tokens": map,
                "updated_at": self.now_ts(),
            }),
            self.now_ts(),
        )?;
        Ok(())
    }

    #[must_use]
    pub fn engine(&self) -> &Arc<HubEngine> {
        &self.engine
    }

    #[must_use]
    pub fn tokens(&self) -> &Arc<TokenStore> {
        &self.tokens
    }

    #[must_use]
    pub const fn outbound_capacity(&self) -> usize {
        self.outbound_capacity
    }

    pub fn mark_channel_waiter_active(&self, turn_id: &str) {
        if let Ok(mut set) = self.live_channel_waiters.lock() {
            set.insert(turn_id.to_string());
        }
    }

    pub fn clear_channel_waiter(&self, turn_id: &str) {
        if let Ok(mut set) = self.live_channel_waiters.lock() {
            set.remove(turn_id);
        }
    }

    #[must_use]
    pub fn has_live_channel_waiter(&self, turn_id: &str) -> bool {
        self.live_channel_waiters
            .lock()
            .map(|set| set.contains(turn_id))
            .unwrap_or(false)
    }

    #[must_use]
    pub fn media_dir(&self) -> &Path {
        &self.media_dir
    }

    #[must_use]
    pub fn releases_dir(&self) -> &Path {
        &self.releases_dir
    }

    #[cfg(test)]
    pub fn set_releases_dir_for_test(&mut self, dir: PathBuf) {
        self.releases_dir = dir;
    }

    #[must_use]
    pub fn next_media_seq(&self) -> u64 {
        self.media_seq.fetch_add(1, Ordering::Relaxed)
    }

    #[must_use]
    pub fn next_seq(&self) -> u64 {
        self.out_seq.fetch_add(1, Ordering::Relaxed)
    }

    #[must_use]
    pub fn next_conn_id(&self) -> u64 {
        self.conn_seq.fetch_add(1, Ordering::Relaxed)
    }

    #[must_use]
    pub fn now_ts(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
            .unwrap_or(0)
    }

    /// Builds a server-originated canonical `Envelope`.
    pub fn build_envelope<T: Serialize>(
        &self,
        op: OpCode,
        ref_seq: Option<u64>,
        payload: &T,
    ) -> Result<Envelope, ErrCode> {
        let p = serde_json::to_value(payload).map_err(|err| {
            tracing::error!(op = op as u16, error = %err, "envelope_payload_serialize_failed");
            ErrCode::InternalError
        })?;
        Ok(Envelope {
            v: PROTOCOL_VERSION,
            op,
            seq: self.next_seq(),
            ref_seq,
            ts: self.now_ts(),
            p,
        })
    }

    /// Builds an `op=999` (`Error`) envelope carrying strictly `{ "err_code": <u16> }`.
    #[must_use]
    pub fn build_error_envelope(&self, ref_seq: Option<u64>, err_code: ErrCode) -> Envelope {
        let body = ErrorBody { err_code };
        let p = serde_json::to_value(body)
            .unwrap_or_else(|_| serde_json::json!({ "err_code": err_code as u16 }));
        Envelope {
            v: PROTOCOL_VERSION,
            op: OpCode::Error,
            seq: self.next_seq(),
            ref_seq,
            ts: self.now_ts(),
            p,
        }
    }

    /// Registers a bounded live node WS outbound sender so `op=202` frames can be routed to it.
    pub fn bind_node_conn(
        &self,
        node_id: &str,
        conn_id: u64,
        tx: mpsc::Sender<Envelope>,
    ) -> Result<(), ErrCode> {
        let (shutdown_tx, _shutdown_rx) = oneshot::channel();
        let epoch = self.engine.next_node_session_epoch(node_id).unwrap_or(1);
        let _ = self.bind_node_conn_with_fencing(node_id, conn_id, epoch, tx, shutdown_tx)?;
        Ok(())
    }

    /// Registers a bounded live node WS outbound sender with single-active-executor fencing:
    /// if `node_id` already has a live connection, immediately triggers its `shutdown_tx` so
    /// only ONE executor connection can ever be active for a given `node_id`.
    /// Returns `true` if a superseded connection was evicted.
    pub fn bind_node_conn_with_fencing(
        &self,
        node_id: &str,
        conn_id: u64,
        session_epoch: u64,
        tx: mpsc::Sender<Envelope>,
        shutdown_tx: oneshot::Sender<()>,
    ) -> Result<bool, ErrCode> {
        let prev = {
            let mut map = self.node_conns.write().map_err(|_| {
                tracing::error!(node_id, conn_id, "node_conns_rwlock_poisoned");
                ErrCode::InternalError
            })?;
            map.insert(
                node_id.to_string(),
                LiveNodeConn {
                    conn_id,
                    session_epoch,
                    tx,
                    shutdown_tx: Arc::new(Mutex::new(Some(shutdown_tx))),
                },
            )
        };
        let mut evicted = false;
        if let Some(old) = prev
            && old.conn_id != conn_id
        {
            evicted = true;
            if let Ok(mut slot) = old.shutdown_tx.lock()
                && let Some(tx_close) = slot.take()
            {
                let _ = tx_close.send(());
            }
            tracing::warn!(
                node_id,
                old_conn_id = old.conn_id,
                old_epoch = old.session_epoch,
                new_conn_id = conn_id,
                new_epoch = session_epoch,
                "node_conn_fenced_superseded_connection"
            );
        }
        tracing::info!(node_id, conn_id, session_epoch, evicted, "node_conn_bound");
        Ok(evicted)
    }

    /// Returns `true` iff `(node_id, conn_id)` is still the sole active live connection for `node_id`.
    #[must_use]
    pub fn is_active_node_conn(&self, node_id: &str, conn_id: u64) -> bool {
        self.node_conns
            .read()
            .is_ok_and(|map| map.get(node_id).is_some_and(|c| c.conn_id == conn_id))
    }

    /// Returns a snapshot of all currently connected live node IDs.
    #[must_use]
    pub fn connected_node_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .node_conns
            .read()
            .map(|map| map.keys().cloned().collect())
            .unwrap_or_default();
        ids.sort();
        ids
    }

    /// Headless World Perception fan-out: delivers an objective world event to currently connected
    /// & `Idle` peers that opted into `FeatureFlags::WORLD_PERCEPTION` (Bit 7).
    pub fn notify_peers_of_world_event(
        &self,
        source_node_id: &str,
        stimulus_kind: StimulusKind,
        space_id: Option<&str>,
        facts: serde_json::Value,
        cooldown_sec: u64,
    ) {
        let connected = self.connected_node_ids();
        if connected.len() <= 1 {
            return;
        }
        let dispatches = self.engine.emit_peer_world_event(
            source_node_id,
            stimulus_kind,
            space_id,
            facts,
            cooldown_sec,
            &connected,
            self.now_ts(),
        );
        self.forward_handoffs(&dispatches);
    }

    /// Pillar 2: Same-zone `PeerActionNearby (2)` fan-out to connected & `Idle` peers in `zone_id`.
    pub fn notify_same_zone_peers(
        &self,
        source_node_id: &str,
        zone_id: &str,
        facts: serde_json::Value,
        cooldown_sec: u64,
    ) {
        let connected = self.connected_node_ids();
        if connected.len() <= 1 || zone_id.trim().is_empty() {
            return;
        }
        let dispatches = self.engine.emit_same_zone_peer_event(
            source_node_id,
            zone_id,
            facts,
            cooldown_sec,
            &connected,
            self.now_ts(),
        );
        self.forward_handoffs(&dispatches);
    }

    /// Environment-mediated perception fan-out when an agent mutates a declarative world object.
    pub fn notify_world_object_changed(
        &self,
        source_node_id: &str,
        zone_id: Option<&str>,
        facts: serde_json::Value,
        cooldown_sec: u64,
    ) {
        let connected = self.connected_node_ids();
        if connected.is_empty() {
            return;
        }
        let dispatches = self.engine.emit_world_object_changed_event(
            source_node_id,
            zone_id,
            facts,
            cooldown_sec,
            &connected,
            self.now_ts(),
        );
        self.forward_handoffs(&dispatches);
    }

    /// Triggers an autonomous, brain-driven `self_reflection` turn on a live `Idle` node.
    pub fn trigger_node_reflection(
        &self,
        node_id: &str,
        trigger_reason: &str,
        space_id: Option<&str>,
        context: Option<serde_json::Value>,
    ) -> Result<bool, ErrCode> {
        let allow_dispatch = self.is_node_connected(node_id);
        let (dispatched, maybe_inst) = self.engine.trigger_self_reflection(
            node_id,
            trigger_reason,
            space_id,
            context,
            allow_dispatch,
            self.now_ts(),
        )?;
        if let Some(inst) = maybe_inst {
            if let Err(err) = self.send_dispatch(&inst) {
                tracing::warn!(
                    node_id,
                    trigger_reason,
                    err_code = err as u16,
                    "self_reflection_dispatch_failed"
                );
                let _ = self.engine.handle_node_disconnect(
                    node_id,
                    ReasonCode::HeartbeatTimeout,
                    self.now_ts(),
                );
                return Ok(false);
            }
            return Ok(true);
        }
        Ok(dispatched)
    }

    /// Removes a node WS sender only if it matches `conn_id`, preventing stale-disconnect races.
    pub fn unbind_node_conn(&self, node_id: &str, conn_id: u64) -> Result<bool, ErrCode> {
        let mut map = self.node_conns.write().map_err(|_| {
            tracing::error!(node_id, conn_id, "node_conns_rwlock_poisoned");
            ErrCode::InternalError
        })?;
        let should_remove = map
            .get(node_id)
            .is_some_and(|existing| existing.conn_id == conn_id);
        if should_remove {
            map.remove(node_id);
            tracing::info!(node_id, conn_id, "node_conn_unbound");
        }
        Ok(should_remove)
    }

    fn send_node_envelope<T: Serialize>(
        &self,
        node_id: &str,
        op: OpCode,
        payload: &T,
    ) -> Result<(), ErrCode> {
        let tx = {
            let map = self.node_conns.read().map_err(|_| {
                tracing::error!(node_id, op = op as u16, "node_conns_rwlock_poisoned");
                ErrCode::InternalError
            })?;
            map.get(node_id).map(|conn| conn.tx.clone())
        }
        .ok_or(ErrCode::NodeUnavailable)?;

        let env = self.build_envelope(op, None, payload)?;
        match tx.try_send(env) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                tracing::warn!(
                    node_id,
                    op = op as u16,
                    capacity = self.outbound_capacity,
                    "node_outbound_queue_full"
                );
                Err(ErrCode::NodeUnavailable)
            }
            Err(TrySendError::Closed(_)) => {
                tracing::warn!(node_id, op = op as u16, "node_outbound_channel_closed");
                Err(ErrCode::NodeUnavailable)
            }
        }
    }

    /// Sends an `op=202` dispatch frame to the target node's active WebSocket channel.
    pub fn send_dispatch(&self, dispatch: &DispatchInstruction) -> Result<(), ErrCode> {
        self.send_node_envelope(
            &dispatch.target_node_id,
            OpCode::TurnDispatch,
            &dispatch.payload,
        )
    }

    /// Returns `true` if `node_id` currently has an active bound `/v1/ws/node` connection.
    #[must_use]
    pub fn is_node_connected(&self, node_id: &str) -> bool {
        self.node_conns
            .read()
            .is_ok_and(|map| map.contains_key(node_id))
    }

    /// Sends an `op=105` (`NodeMetaSync`) hot-refresh frame to a live node's WebSocket channel.
    pub fn send_meta_sync(&self, sync: &MetaSyncPayload) -> Result<(), ErrCode> {
        self.send_node_envelope(&sync.node_id, OpCode::NodeMetaSync, sync)
    }

    /// Sends an `op=107` (`NodeControl`) live command frame (hot config sync / self-upgrade / sync-now).
    pub fn send_node_control(&self, ctrl: &NodeControlPayload) -> Result<(), ErrCode> {
        self.send_node_envelope(&ctrl.node_id, OpCode::NodeControl, ctrl)
    }

    /// Starts a fresh conversation boundary in `space_id` (clearing subsequent Hub
    /// `recent_history`) and notifies the target connected node(s) via `op=106`
    /// (`action="reset_session"`) to clear any cached agent sessions/threads.
    pub fn reset_conversation_sessions(
        &self,
        space_id: &str,
        actor_id: &str,
        target_node_id: Option<&str>,
        now_ts: i64,
    ) -> Result<Vec<String>, ErrCode> {
        let _ = self
            .engine()
            .reset_space_conversation(space_id, actor_id, target_node_id, now_ts)?;
        let targets: Vec<String> = match target_node_id.map(str::trim).filter(|s| !s.is_empty()) {
            Some(nid) => vec![nid.to_string()],
            None => self.connected_node_ids(),
        };
        let mut notified = Vec::new();
        for nid in targets {
            let ctrl = NodeControlPayload {
                node_id: nid.clone(),
                command_id: format!("reset_session:{nid}:{now_ts}:{}", self.next_seq()),
                action: "reset_session".to_string(),
                target_version: None,
                download_path: None,
                sha256: None,
                source_commit: None,
                allow_source_build: false,
                force: false,
                adapter_policy: None,
                target_turn_id: None,
                recovery_request_id: None,
                expected_progress_seq: None,
            };
            if self.send_node_control(&ctrl).is_ok() {
                notified.push(nid);
            }
        }
        Ok(notified)
    }

    /// Best-effort hot-push of an `op=105` (`NodeMetaSync`) frame to a live node, logging and
    /// ignoring if the node is currently offline.
    pub fn push_meta_sync(&self, node_id: &str, sync: &MetaSyncPayload) {
        if let Err(err) = self.send_meta_sync(sync) {
            tracing::debug!(
                node_id,
                err_code = err as u16,
                "meta_sync_hot_push_skipped_node_offline"
            );
        }
    }

    /// Sends an `op=208` (`ToolExecRes`) frame directly to a waiting node's live WebSocket channel.
    pub fn send_tool_exec_res(
        &self,
        node_id: &str,
        res: &ToolExecResPayload,
    ) -> Result<(), ErrCode> {
        self.send_node_envelope(node_id, OpCode::ToolExecRes, res)
    }

    /// Dynamically provisions a new node or updates an existing node profile, persisting it and
    /// hot-pushing `op=105` if an existing node is currently connected.
    pub fn provision_node(&self, req: &ProvisionNodeRequest) -> Result<NodeMeta, ErrCode> {
        let (meta, maybe_sync) = self.engine.provision_node_with_sync(req, self.now_ts())?;
        if let Some(sync) = maybe_sync
            && let Err(err) = self.send_meta_sync(&sync)
        {
            tracing::debug!(
                node_id = %meta.node_id,
                err_code = err as u16,
                "provision_meta_sync_hot_push_skipped_node_offline"
            );
        }
        Ok(meta)
    }

    /// Applies an admin `NodeMeta` patch, bumps `meta_version`, and hot-pushes `op=105` if connected.
    pub fn patch_node_meta(
        &self,
        node_id: &str,
        patch: NodeMetaPatchPayload,
    ) -> Result<NodeMeta, ErrCode> {
        let (meta, sync) = self.engine.patch_node_meta(node_id, patch)?;
        if let Err(err) = self.send_meta_sync(&sync) {
            tracing::debug!(
                node_id,
                err_code = err as u16,
                "meta_sync_hot_push_skipped_node_offline"
            );
        }
        Ok(meta)
    }

    /// World Rule #1: Distills persona evolution from hot private memories; when `auto_apply` is
    /// `true`, immediately applies `core_payload.essence`, persists, and hot-pushes `op=105` if online.
    pub fn evolve_persona_from_memory(
        &self,
        node_id: &str,
        auto_apply: bool,
    ) -> Result<EvolutionProposal, ErrCode> {
        let (proposal, maybe_sync) =
            self.engine
                .evolve_persona_from_memory(node_id, auto_apply, self.now_ts())?;
        if let Some(sync) = maybe_sync {
            self.push_meta_sync(node_id, &sync);
        }
        Ok(proposal)
    }

    /// World Rule #1: Rolls back an `Accepted` persona evolution proposal to `previous_essence`
    /// and hot-pushes `op=105` to the live node if connected.
    pub fn rollback_evolution_proposal(
        &self,
        proposal_id: &str,
    ) -> Result<EvolutionProposal, ErrCode> {
        let (proposal, sync) = self
            .engine
            .rollback_evolution_proposal(proposal_id, self.now_ts())?;
        self.push_meta_sync(&sync.node_id, &sync);
        Ok(proposal)
    }

    /// World Rule #2: Ensures baseline peer `RelationImpression` and, if `node_id` is live & idle,
    /// dispatches a World-Rule reflection turn (`from_id = "world_rule"`).
    pub fn reflect_node_relation(
        &self,
        node_id: &str,
        req: ReflectRelationBody,
    ) -> Result<ReflectRelationResponse, ErrCode> {
        let now_ts = self.now_ts();
        if !self.is_node_connected(node_id) {
            let (relation, _) = self.engine.ensure_relation_reflection_baseline(
                node_id,
                &req.target_node_id,
                req.space_id.as_deref(),
                req.context_excerpt.as_deref(),
                now_ts,
            )?;
            return Ok(ReflectRelationResponse {
                relation,
                dispatched: false,
            });
        }

        let (relation, maybe_dispatch) = self.engine.trigger_relation_reflection(
            node_id,
            &req.target_node_id,
            req.space_id.as_deref(),
            req.context_excerpt.as_deref(),
            now_ts,
        )?;
        let dispatched = if let Some(dispatch) = maybe_dispatch {
            match self.send_dispatch(&dispatch) {
                Ok(()) => true,
                Err(err) => {
                    tracing::warn!(
                        node_id,
                        target_node_id = %req.target_node_id,
                        err_code = err as u16,
                        "relation_reflect_dispatch_delivery_failed"
                    );
                    let _ = self.engine.handle_node_disconnect(
                        node_id,
                        ReasonCode::HeartbeatTimeout,
                        now_ts,
                    );
                    false
                }
            }
        } else {
            false
        };
        Ok(ReflectRelationResponse {
            relation,
            dispatched,
        })
    }

    /// Neutral World Sensory Window (`POST /v1/world/stimulus`, `op=407`).
    ///
    /// Records objective sensory trajectory in SQLite, broadcasts `op=407`, and dispatches an
    /// objective sensory turn (`from_id = "world_stimulus"`) when the target node is connected & idle.
    pub fn ingest_world_stimulus(
        &self,
        req: WorldStimulusRequest,
    ) -> Result<WorldStimulusResponse, ErrCode> {
        let now_ts = self.now_ts();
        let can_deliver = self.is_node_connected(req.target_node_id.trim());
        let (mut res, maybe_dispatch) =
            self.engine
                .ingest_world_stimulus_with_dispatch(&req, can_deliver, now_ts)?;
        if let Some(dispatch) = maybe_dispatch {
            match self.send_dispatch(&dispatch) {
                Ok(()) => {
                    res.dispatched = true;
                }
                Err(err) => {
                    tracing::warn!(
                        target_node_id = %dispatch.target_node_id,
                        err_code = err as u16,
                        "world_stimulus_dispatch_delivery_failed"
                    );
                    let _ = self.engine.handle_node_disconnect(
                        &dispatch.target_node_id,
                        ReasonCode::HeartbeatTimeout,
                        now_ts,
                    );
                    res.dispatched = false;
                }
            }
        }
        Ok(res)
    }

    /// Resolves a persona evolution proposal (`0 = Reject`, `1 = Accept`) and hot-pushes `op=105` on accept.
    pub fn resolve_evolution_proposal(
        &self,
        proposal_id: &str,
        decision: u8,
    ) -> Result<EvolutionProposal, ErrCode> {
        let (proposal, maybe_sync) = self
            .engine
            .resolve_evolution_proposal(proposal_id, decision)?;
        if let Some(sync) = maybe_sync
            && let Err(err) = self.send_meta_sync(&sync)
        {
            tracing::debug!(
                proposal_id,
                node_id = %sync.node_id,
                err_code = err as u16,
                "evolution_meta_sync_hot_push_skipped"
            );
        }
        Ok(proposal)
    }

    /// Resolves a pending approval (`op=209` / REST), transitions node `4 -> 3`, and pushes `op=208`.
    pub fn resolve_approval(
        &self,
        actor_id: &str,
        req: ApprovalDecisionPayload,
    ) -> Result<ApprovalResolutionOutcome, ErrCode> {
        let approval_id = req.approval_id.clone();
        let outcome = self
            .engine
            .handle_approval_decision(actor_id, req, self.now_ts())?;
        if let Ok(mut waiters) = self.approval_waiters.lock()
            && let Some(tx) = waiters.remove(&approval_id)
        {
            let _ = tx.send(outcome.decision);
        }
        if let Err(err) = self.send_tool_exec_res(&outcome.node_id, &outcome.tool_exec_res) {
            tracing::warn!(
                node_id = %outcome.node_id,
                turn_id = %outcome.turn_id,
                err_code = err as u16,
                "approval_tool_exec_res_push_failed"
            );
        }
        Ok(outcome)
    }

    /// Requests human approval for an external CLI action (Codex `app-server`, Claude Code
    /// `--permission-prompt-tool`, or remote runner) and awaits the Console/DingTalk decision.
    pub async fn request_and_wait_external_approval(
        &self,
        node_id: &str,
        space_id: Option<String>,
        turn_id: Option<String>,
        tool_id: &str,
        args: Value,
        timeout_sec: Option<u64>,
    ) -> Result<Value, ErrCode> {
        let now_ts = self.now_ts();
        let outcome = self.engine.request_external_approval(
            node_id,
            space_id,
            turn_id,
            tool_id,
            args.clone(),
            now_ts,
        )?;
        match outcome {
            ToolExecOutcome::Executed(res) => Ok(json!({
                "ok": true,
                "behavior": "allow",
                "decision": "allow_space",
                "auto_approved": true,
                "approval_id": Value::Null,
                "tool_id": res.tool_id,
                "updatedInput": args.get("input").cloned().unwrap_or(args),
                "message": "Auto-approved by Khora security policy or space allowlist",
            })),
            ToolExecOutcome::PendingApproval(pending) => {
                let triage = crate::decision::evaluate_approval_risk(
                    self,
                    node_id,
                    pending.space_id.as_deref(),
                    tool_id,
                    &args,
                )
                .await;
                if triage.auto_allow {
                    let _ = self.resolve_approval(
                        "jev_decision",
                        ApprovalDecisionPayload {
                            approval_id: pending.approval_id.clone(),
                            decision: ApprovalDecision::AllowOnce,
                        },
                    );
                    return Ok(json!({
                        "ok": true,
                        "behavior": "allow",
                        "decision": "allow_once",
                        "auto_approved": true,
                        "approval_id": pending.approval_id,
                        "tool_id": tool_id,
                        "updatedInput": args.get("input").cloned().unwrap_or(args),
                        "message": format!("Auto-approved by Khora decision policy: {}", triage.reason),
                        "decision_triage": {
                            "mode": triage.mode,
                            "used_jev": triage.used_jev,
                            "risk_label": triage.risk_label,
                            "risk_score": triage.risk_score,
                            "safe_probability": triage.safe_probability,
                        },
                    }));
                }

                let (tx, rx) = oneshot::channel::<ApprovalDecision>();
                if let Ok(mut waiters) = self.approval_waiters.lock() {
                    waiters.insert(pending.approval_id.clone(), tx);
                }

                let policy_timeout = self
                    .engine
                    .get_node_security_policy(node_id)
                    .map(|p| u64::from(p.approval_timeout_sec))
                    .unwrap_or(0);
                let effective_timeout = timeout_sec
                    .filter(|&s| s > 0)
                    .or((policy_timeout > 0).then_some(policy_timeout))
                    .unwrap_or(180)
                    .clamp(5, 600);

                let decision =
                    match tokio::time::timeout(Duration::from_secs(effective_timeout), rx).await {
                        Ok(Ok(dec)) => dec,
                        Ok(Err(_)) => ApprovalDecision::Reject,
                        Err(_) => {
                            if let Ok(mut waiters) = self.approval_waiters.lock() {
                                waiters.remove(&pending.approval_id);
                            }
                            let timeout_now = self.now_ts();
                            let denied_or_expired = self
                                .engine
                                .security_boundary_manager()
                                .is_explicitly_denied(node_id, tool_id, &args)
                                .is_some()
                                || self
                                    .engine
                                    .security_boundary_manager()
                                    .is_grant_expired(node_id, timeout_now);
                            let timeout_dec = self
                                .engine
                                .get_node_security_policy(node_id)
                                .map(|p| match p.approval_timeout_action {
                                    ApprovalTimeoutAction::AutoAllowAllowlisted
                                        if !denied_or_expired
                                            && p.tool_allowlist.iter().any(|t| {
                                                t.trim().eq_ignore_ascii_case(tool_id)
                                            }) =>
                                    {
                                        ApprovalDecision::AllowOnce
                                    }
                                    ApprovalTimeoutAction::RejectAndContinue
                                    | ApprovalTimeoutAction::AutoAllowAllowlisted => {
                                        ApprovalDecision::Reject
                                    }
                                })
                                .unwrap_or(ApprovalDecision::Reject);
                            let _ = self.resolve_approval(
                                "system_timeout",
                                ApprovalDecisionPayload {
                                    approval_id: pending.approval_id.clone(),
                                    decision: timeout_dec,
                                },
                            );
                            timeout_dec
                        }
                    };

                let (behavior, decision_str, message) = match decision {
                    ApprovalDecision::AllowOnce => {
                        ("allow", "allow_once", "Approved once via Khora Console")
                    }
                    ApprovalDecision::AllowSpace => (
                        "allow",
                        "allow_space",
                        "Approved for session/space via Khora Console",
                    ),
                    ApprovalDecision::Reject => {
                        ("deny", "reject", "Rejected or timed out in Khora Console")
                    }
                };

                Ok(json!({
                    "ok": behavior == "allow",
                    "behavior": behavior,
                    "decision": decision_str,
                    "auto_approved": false,
                    "approval_id": pending.approval_id,
                    "tool_id": pending.tool_id,
                    "updatedInput": args.get("input").cloned().unwrap_or(args),
                    "message": message,
                }))
            }
        }
    }

    /// Submits a client `op=201` input with optional `idempotency_key` deduplication and delivers
    /// `op=202` to the live node ONLY on initial execution (never duplicating turns on retry).
    ///
    /// Separates reservation, transport delivery, and completion:
    /// - Deterministic pre-transport send failures (`Closed` / `Full` / `NodeUnavailable`) roll
    ///   back the undelivered turn and mark the key `DeliveryFailed` so a matching retry after
    ///   node reconnect actually delivers `op=202` once.
    /// - Once handed to outbound WS transport, the key advances to `Dispatched` (and `Completed`
    ///   on `TurnDone`). If status persistence fails after send, the key stays `Reserved` so
    ///   ambiguous deliveries are never blindly replayed or falsely acknowledged.
    pub fn submit_and_dispatch_idempotent(
        &self,
        from_id: &str,
        input: ClientInputPayload,
        dispatch_key: Option<&str>,
    ) -> Result<khora_core::IdempotentDispatchOutcome<DispatchInstruction>, ErrCode> {
        let now_ts = self.now_ts();
        let clean_key = dispatch_key.map(str::trim).filter(|s| !s.is_empty());
        if let Some(key) = clean_key {
            let _guard = self
                .idempotent_dispatch_lock
                .lock()
                .map_err(|_| ErrCode::InternalError)?;
            let out = self
                .engine
                .reserve_client_input_dispatch(from_id, input, key, now_ts)?;
            if let Some(ref dispatch) = out.dispatch {
                if let Err(err) = self.send_dispatch(dispatch) {
                    tracing::warn!(
                        node_id = %dispatch.target_node_id,
                        turn_id = %dispatch.payload.turn_id,
                        err_code = err as u16,
                        "turn_dispatch_delivery_failed_marking_retryable_and_disconnected"
                    );
                    if let Err(rb_err) = self.engine.mark_dispatch_delivery_failed(
                        key,
                        &dispatch.target_node_id,
                        &dispatch.payload.turn_id,
                        now_ts,
                    ) {
                        tracing::warn!(
                            node_id = %dispatch.target_node_id,
                            turn_id = %dispatch.payload.turn_id,
                            err_code = rb_err as u16,
                            "dispatch_delivery_failed_rollback_error"
                        );
                    }
                    if let Err(disc_err) = self.engine.handle_node_disconnect(
                        &dispatch.target_node_id,
                        ReasonCode::HeartbeatTimeout,
                        now_ts,
                    ) {
                        tracing::warn!(
                            node_id = %dispatch.target_node_id,
                            err_code = disc_err as u16,
                            "disconnect_fallback_failed"
                        );
                    }
                    return Err(err);
                }
                self.engine.mark_dispatch_delivered(key, now_ts)?;
            }
            return Ok(out);
        }

        let disp = self.engine.submit_client_input(from_id, input, now_ts)?;
        let tid = disp.payload.turn_id.clone();
        let nid = disp.target_node_id.clone();
        let sid = disp.payload.space_id.clone();
        if let Err(err) = self.send_dispatch(&disp) {
            tracing::warn!(
                node_id = %disp.target_node_id,
                turn_id = %disp.payload.turn_id,
                err_code = err as u16,
                "turn_dispatch_delivery_failed_marking_disconnected"
            );
            let _ = self
                .engine
                .mark_dispatch_delivery_failed("", &nid, &tid, now_ts);
            if let Err(disc_err) = self.engine.handle_node_disconnect(
                &disp.target_node_id,
                ReasonCode::HeartbeatTimeout,
                now_ts,
            ) {
                tracing::warn!(
                    node_id = %disp.target_node_id,
                    err_code = disc_err as u16,
                    "disconnect_fallback_failed"
                );
            }
            return Err(err);
        }
        Ok(khora_core::IdempotentDispatchOutcome {
            dispatch: Some(disp),
            turn_id: tid,
            node_id: Some(nid),
            space_id: Some(sid),
            idempotent_replay: false,
        })
    }

    /// Submits a client `op=201` input through `HubEngine` and delivers `op=202` to the live node.
    pub fn submit_and_dispatch(
        &self,
        from_id: &str,
        input: ClientInputPayload,
    ) -> Result<DispatchInstruction, ErrCode> {
        self.submit_and_dispatch_idempotent(from_id, input, None)?
            .dispatch
            .ok_or(ErrCode::InternalError)
    }

    /// Attempts to forward any auto-handed-off turns to live peer nodes.
    pub fn forward_handoffs(&self, dispatches: &[DispatchInstruction]) {
        for dispatch in dispatches {
            if let Err(err) = self.send_dispatch(dispatch) {
                tracing::warn!(
                    target_node_id = %dispatch.target_node_id,
                    turn_id = %dispatch.payload.turn_id,
                    err_code = err as u16,
                    "handoff_dispatch_delivery_failed"
                );
            }
        }
    }

    /// Drops any live WS outbound handle for `node_id` unconditionally (used during offboarding).
    pub fn drop_node_conn(&self, node_id: &str) -> Result<(), ErrCode> {
        let mut map = self.node_conns.write().map_err(|_| {
            tracing::error!(node_id, "node_conns_rwlock_poisoned");
            ErrCode::InternalError
        })?;
        map.remove(node_id);
        Ok(())
    }

    /// Best-effort immediate disconnect of a live node WS session (e.g., on guest pass expiry/revocation).
    pub fn disconnect_node(&self, node_id: &str) {
        let _ = self.drop_node_conn(node_id);
        let _ = self.engine.handle_node_disconnect(
            node_id,
            khora_proto::ReasonCode::GracefulDisconnect,
            self.now_ts(),
        );
    }

    /// Executes admin node offboarding, drops the node's live connection handle, and forwards handoffs.
    pub fn offboard_node(
        &self,
        node_id: &str,
        req: OffboardReqPayload,
    ) -> Result<OffboardResPayload, ErrCode> {
        let outcome = self.engine.offboard_node(node_id, req, self.now_ts())?;
        if let Err(err) = self.drop_node_conn(node_id) {
            tracing::warn!(
                node_id,
                err_code = err as u16,
                "offboard_drop_node_conn_failed"
            );
        }
        self.forward_handoffs(&outcome.handoff_dispatches);
        Ok(outcome.response)
    }

    /// Runs a heartbeat timeout watchdog sweep (`reason_code=302`), drops timed-out WS handles,
    /// and forwards any capability-matched handoff dispatches to live peer nodes.
    pub fn sweep_heartbeat_timeouts(
        &self,
        now_ts: i64,
        timeout_secs: u64,
    ) -> Result<Vec<StateChangePayload>, ErrCode> {
        let outcome = self
            .engine
            .sweep_heartbeat_timeouts_with_handoffs(now_ts, timeout_secs)?;
        for change in &outcome.state_changes {
            if let Err(err) = self.drop_node_conn(&change.node_id) {
                tracing::warn!(
                    node_id = %change.node_id,
                    err_code = err as u16,
                    "watchdog_drop_node_conn_failed"
                );
            }
        }
        self.forward_handoffs(&outcome.handoff_dispatches);
        Ok(outcome.state_changes)
    }

    /// Runs an idle auto-sleep sweep (`Idle(2) -> Sleeping(5)`, `reason_code=101`).
    pub fn sweep_idle_sleep(&self, now_ts: i64) -> Result<Vec<StateChangePayload>, ErrCode> {
        self.engine.sweep_idle_sleep(now_ts)
    }

    /// Runs a 0-Token mathematical memory decay sweep with default decay parameters.
    pub fn run_memory_decay_sweep(&self, now_ts: i64) -> Result<u32, ErrCode> {
        self.engine
            .run_memory_decay_sweep(now_ts, DecayConfig::default())
    }

    /// Updates a node's [`SecurityPolicy`] and hot-pushes `op=105` to the live node/adapter.
    pub fn set_node_security_policy(
        &self,
        node_id: &str,
        policy: SecurityPolicy,
    ) -> Result<SecurityPolicy, ErrCode> {
        let (saved, maybe_sync) =
            self.engine
                .set_node_security_policy(node_id, policy, self.now_ts())?;
        if let Some(sync) = maybe_sync
            && let Err(err) = self.send_meta_sync(&sync)
        {
            tracing::debug!(
                node_id,
                err_code = err as u16,
                "security_policy_hot_push_skipped"
            );
        }
        Ok(saved)
    }

    /// Sweeps timed-out pending approvals and pushes `op=208` to unblock waiting nodes.
    pub fn sweep_approval_timeouts(&self, now_ts: i64) -> Result<usize, ErrCode> {
        let resolved = self.engine.sweep_approval_timeouts(now_ts)?;
        for outcome in &resolved {
            if let Ok(mut waiters) = self.approval_waiters.lock()
                && let Some(tx) = waiters.remove(&outcome.approval_id)
            {
                let _ = tx.send(outcome.decision);
            }
            if let Err(err) = self.send_tool_exec_res(&outcome.node_id, &outcome.tool_exec_res) {
                tracing::warn!(
                    node_id = %outcome.node_id,
                    turn_id = %outcome.turn_id,
                    err_code = err as u16,
                    "approval_timeout_push_failed"
                );
            }
        }
        Ok(resolved.len())
    }

    /// Sweeps due scheduled tasks (`start_at_ts <= now_ts`) and delivers `op=202` to each owner agent.
    pub fn sweep_scheduled_tasks(&self, now_ts: i64) -> Result<ScheduleSweepOutcome, ErrCode> {
        let outcome = self.engine.sweep_scheduled_tasks(now_ts)?;
        self.forward_handoffs(&outcome.dispatches);
        Ok(outcome)
    }

    /// Sweeps active Goal DAG boards, unlocking ready subtasks, delivering `op=202` turns,
    /// Loads the full outbound webhook config (`webhooks` + declarative render templates)
    /// from `world.webhooks/default`.
    #[must_use]
    pub fn get_webhook_config(&self) -> crate::webhooks::WebhookConfigDoc {
        self.engine
            .get_ext_doc(khora_core::WORLD_WEBHOOKS_EXT_NS, "default")
            .ok()
            .and_then(|doc| {
                serde_json::from_value::<crate::webhooks::WebhookConfigDoc>(doc.data).ok()
            })
            .unwrap_or_default()
    }

    /// Loads all configured outbound webhook endpoints from `world.webhooks/default`.
    #[must_use]
    pub fn list_webhooks(&self) -> Vec<crate::webhooks::WebhookEndpoint> {
        self.get_webhook_config().webhooks
    }

    /// Returns the signed one-time action link manager for interactive external notifications.
    #[must_use]
    pub fn action_links(&self) -> &ActionLinkManager {
        &self.action_links
    }

    /// Fires a non-blocking outbound webhook notification to all matching enabled endpoints.
    pub fn emit_webhook_event(
        &self,
        event: &str,
        title: String,
        summary: String,
        data: serde_json::Value,
    ) {
        let cfg = self.get_webhook_config();
        if cfg.webhooks.is_empty() {
            return;
        }
        let now = self.now_ts();
        crate::channels::inbound::record_proactive_alert_in_channel_threads(
            self,
            &cfg.webhooks,
            event,
            &title,
            &summary,
            &data,
            now,
        );
        let actions = self
            .action_links
            .build_buttons_for_event(&cfg.render, event, &data, now);
        crate::webhooks::spawn_webhook_fanout_with_actions(
            cfg.webhooks,
            cfg.render,
            event.to_string(),
            title,
            summary,
            data,
            now,
            actions,
        );
    }

    /// Emits a deduplicated, domain-agnostic Goal terminal digest (`goal_completed` / `goal_failed`)
    /// containing strictly engine-owned Goal/Subtask/Cost metadata.
    pub fn emit_goal_terminal_webhook(&self, goal_id: &str, now_ts: i64) -> bool {
        let Ok(bundle) = self.engine.get_goal_with_subtasks(goal_id) else {
            return false;
        };
        let (event_name, status_label) = match bundle.goal.status {
            khora_proto::GoalStatus::Completed => ("goal_completed", "completed"),
            khora_proto::GoalStatus::Failed => ("goal_failed", "failed"),
            _ => return false,
        };
        let dedup_key = (
            bundle.goal.goal_id.clone(),
            bundle.goal.status as u8,
            bundle.goal.updated_at,
        );
        let first = self
            .notified_terminal_goals
            .lock()
            .map(|mut set| set.insert(dedup_key))
            .unwrap_or(false);
        if !first {
            return false;
        }

        let snap = self.engine.world_guardrails_snapshot(now_ts).ok();
        let cost_usd = snap
            .as_ref()
            .and_then(|s| s.get("total_cost_usd").and_then(Value::as_f64))
            .unwrap_or(0.0);
        let daily_turns = snap
            .as_ref()
            .and_then(|s| s.get("total_turns").and_then(Value::as_u64))
            .unwrap_or(0);

        let total_subtasks = bundle.subtasks.len();
        let done_subtasks = bundle
            .subtasks
            .iter()
            .filter(|s| s.status == khora_proto::SubtaskStatus::Done)
            .count();
        let elapsed_sec = bundle
            .goal
            .updated_at
            .saturating_sub(bundle.goal.created_at)
            .max(0);

        let mut digest_lines = Vec::with_capacity(total_subtasks);
        for st in &bundle.subtasks {
            let st_label = match st.status {
                khora_proto::SubtaskStatus::Pending => "pending",
                khora_proto::SubtaskStatus::Ready => "ready",
                khora_proto::SubtaskStatus::Running => "running",
                khora_proto::SubtaskStatus::InReview => "in_review",
                khora_proto::SubtaskStatus::Done => "done",
                khora_proto::SubtaskStatus::Failed => "failed",
                khora_proto::SubtaskStatus::Waiting => "waiting",
                khora_proto::SubtaskStatus::NeedsDecision => "needs_decision",
            };
            let owner = st.owner_node_id.as_deref().unwrap_or("unassigned");
            let raw_note = st
                .result_summary
                .as_deref()
                .or(st.wait_reason.as_deref())
                .or(st.last_feedback.as_deref())
                .unwrap_or("-");
            let note = truncate_digest_chars(raw_note, 140);
            digest_lines.push(format!("- {} [{}] ({}): {}", st.subtask_id, st_label, owner, note));
        }
        let subtasks_digest = if digest_lines.is_empty() {
            "-".to_string()
        } else {
            digest_lines.join("\n")
        };

        let title = if event_name == "goal_completed" {
            format!("Goal completed: {}", bundle.goal.objective)
        } else {
            format!("Goal failed: {}", bundle.goal.objective)
        };
        let summary = format!(
            "goal_id={goal_id} | subtasks={done_subtasks}/{total_subtasks} | elapsed={}s | daily_cost=${cost_usd:.4} ({daily_turns} turns)\n{subtasks_digest}",
            elapsed_sec
        );
        self.emit_webhook_event(
            event_name,
            title,
            summary,
            json!({
                "goal_id": goal_id,
                "objective": bundle.goal.objective,
                "status": status_label,
                "subtasks_done": done_subtasks,
                "subtasks_total": total_subtasks,
                "elapsed_sec": elapsed_sec,
                "distilled_card_id": bundle.goal.distilled_card_id,
                "daily_cost_usd": cost_usd,
                "turns": daily_turns,
                "subtasks_digest": subtasks_digest,
            }),
        );
        true
    }

    /// Evaluates aggregate daily USD cost guardrails and emits `budget_warning` / `budget_hard_cap`
    /// webhooks when a configured threshold is crossed.
    pub fn check_daily_cost_guardrail(&self, now_ts: i64) -> Option<DailyCostGuardrailAlert> {
        let alert = self.engine.evaluate_daily_cost_guardrail(now_ts)?;
        if alert.hard_cap_triggered {
            self.emit_webhook_event(
                "budget_hard_cap",
                format!(
                    "Daily cost hard cap reached (${:.2} / ${:.2}) - autonomy paused",
                    alert.spent_usd, alert.threshold_usd
                ),
                format!(
                    "spent_usd=${:.4} | threshold_usd=${:.2} | autonomy_paused=true (resume via Console or action button)",
                    alert.spent_usd, alert.threshold_usd
                ),
                json!({
                    "spent_usd": alert.spent_usd,
                    "threshold_usd": alert.threshold_usd,
                    "daily_cost_usd": alert.spent_usd,
                    "utc_day": alert.utc_day,
                    "autonomy_paused": true,
                    "urgency": "high",
                }),
            );
        } else {
            self.emit_webhook_event(
                "budget_warning",
                format!(
                    "Daily cost soft threshold reached (${:.2} / ${:.2})",
                    alert.spent_usd, alert.threshold_usd
                ),
                format!(
                    "spent_usd=${:.4} | threshold_usd=${:.2} | autonomy_paused=false",
                    alert.spent_usd, alert.threshold_usd
                ),
                json!({
                    "spent_usd": alert.spent_usd,
                    "threshold_usd": alert.threshold_usd,
                    "daily_cost_usd": alert.spent_usd,
                    "utc_day": alert.utc_day,
                    "autonomy_paused": false,
                    "urgency": "normal",
                }),
            );
        }
        Some(alert)
    }

    /// Sweeps active Goal DAG boards, advancing ready subtasks, forwarding dispatches,
    /// distilling pinned knowledge cards on Goal completion, and emitting outbound webhooks.
    pub fn sweep_goal_boards(&self, now_ts: i64) -> Result<GoalSweepOutcome, ErrCode> {
        let outcome = self.engine.sweep_goal_boards(now_ts)?;
        self.forward_handoffs(&outcome.dispatches);
        for gid in &outcome.completed_goal_ids {
            let _ = self.emit_goal_terminal_webhook(gid, now_ts);
        }
        for gid in &outcome.failed_goal_ids {
            let _ = self.emit_goal_terminal_webhook(gid, now_ts);
        }
        Ok(outcome)
    }

    /// Sweeps unconsolidated memory batches for Agent-based consolidation strategies
    /// (`DesignatedAgent`, `IdleAgent`, `SelfAgent`) and dispatches turns to idle curators.
    pub fn sweep_pending_memory_consolidations(&self, now_ts: i64) -> Result<usize, ErrCode> {
        let dispatches = self.engine.sweep_pending_memory_consolidations(now_ts)?;
        let count = dispatches.len();
        if count > 0 {
            self.forward_handoffs(&dispatches);
        }
        Ok(count)
    }

    /// Returns the shared wake handle for hot-reloading pluggable channel drivers.
    #[must_use]
    pub fn channels_reload_notify(&self) -> Arc<tokio::sync::Notify> {
        Arc::clone(&self.channels_reload_notify)
    }

    /// Triggers an immediate reconciliation of all pluggable channel drivers.
    pub fn trigger_channels_reload(&self) {
        self.channels_reload_notify.notify_waiters();
    }

    /// Returns a snapshot of live runtime statuses keyed by `channel_id`.
    #[must_use]
    pub fn channel_statuses(&self) -> HashMap<String, ChannelRuntimeStatus> {
        self.channel_statuses
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Mutates or inserts live runtime status for `channel_id`.
    pub fn set_channel_status(
        &self,
        channel_id: &str,
        f: impl FnOnce(&mut ChannelRuntimeStatus),
    ) {
        if let Ok(mut guard) = self.channel_statuses.write() {
            let entry = guard
                .entry(channel_id.to_string())
                .or_insert_with(|| ChannelRuntimeStatus {
                    channel_id: channel_id.to_string(),
                    provider: String::new(),
                    enabled: false,
                    connected: false,
                    state: "disabled".to_string(),
                    last_error: None,
                    last_connected_ts: 0,
                    messages_handled: 0,
                });
            f(entry);
        }
    }

    /// Removes runtime status entries for channels that no longer exist in configuration.
    pub fn prune_channel_statuses(&self, keep_ids: &HashSet<String>) {
        if let Ok(mut guard) = self.channel_statuses.write() {
            guard.retain(|k, _| keep_ids.contains(k));
        }
    }

    /// Runs an optional budget-locked autonomous world pulse and delivers any resulting `op=202` frames.
    pub fn run_autonomous_pulse(&self, now_ts: i64, min_idle_sec: u64) -> Result<usize, ErrCode> {
        let dispatches = self.engine.run_autonomous_pulse(now_ts, min_idle_sec)?;
        let count = dispatches.len();
        self.forward_handoffs(&dispatches);
        Ok(count)
    }

    /// Admin kill-switch to cancel stuck `Busy` turns on `node_id`, send real `op=107`
    /// (`action="cancel_turn"`) frames so `khora-adapter` immediately terminates local child
    /// processes, restore `Idle (2)`, release/reset bound subtasks, and forward board dispatches.
    pub fn cancel_node_turns(
        &self,
        node_id: &str,
        reason: Option<&str>,
        reset_subtask: bool,
        now_ts: i64,
    ) -> Result<(Vec<String>, usize), ErrCode> {
        let (cancelled_ids, dispatches) =
            self.engine
                .cancel_active_turns(node_id, reason, reset_subtask, now_ts)?;
        if cancelled_ids.is_empty() {
            let ctrl = NodeControlPayload {
                node_id: node_id.to_string(),
                command_id: format!("cancel:active:{now_ts}:{}", self.next_seq()),
                action: "cancel_turn".to_string(),
                target_version: None,
                download_path: None,
                sha256: None,
                source_commit: None,
                allow_source_build: false,
                force: true,
                adapter_policy: None,
                target_turn_id: None,
                recovery_request_id: None,
                expected_progress_seq: None,
            };
            let _ = self.send_node_control(&ctrl);
        } else {
            for tid in &cancelled_ids {
                let ctrl = NodeControlPayload {
                    node_id: node_id.to_string(),
                    command_id: format!("cancel:{tid}:{now_ts}:{}", self.next_seq()),
                    action: "cancel_turn".to_string(),
                    target_version: None,
                    download_path: None,
                    sha256: None,
                    source_commit: None,
                    allow_source_build: false,
                    force: true,
                    adapter_policy: None,
                    target_turn_id: Some(tid.clone()),
                    recovery_request_id: None,
                    expected_progress_seq: None,
                };
                let _ = self.send_node_control(&ctrl);
            }
        }
        let dispatched = dispatches.len();
        self.forward_handoffs(&dispatches);
        Ok((cancelled_ids, dispatched))
    }

    /// Rate-limited safety net: when a node streams `op=203` chunks for a `turn_id` that Hub
    /// already cancelled or no longer tracks, proactively push `op=107` (`action="cancel_turn"`)
    /// so the local adapter terminates the zombie process instead of burning tokens.
    pub fn maybe_send_zombie_turn_cancel(&self, node_id: &str, turn_id: &str, now_ts: i64) {
        let key = (node_id.to_string(), turn_id.to_string());
        let should_send = self
            .zombie_cancel_sent_at
            .lock()
            .map(|mut map| {
                if map
                    .get(&key)
                    .is_some_and(|&prev| now_ts.saturating_sub(prev) < 15)
                {
                    false
                } else {
                    if map.len() > 256 {
                        map.retain(|_, ts| now_ts.saturating_sub(*ts) < 300);
                    }
                    map.insert(key, now_ts);
                    true
                }
            })
            .unwrap_or(false);
        if should_send {
            let ctrl = NodeControlPayload {
                node_id: node_id.to_string(),
                command_id: format!("cancel_zombie:{turn_id}:{now_ts}:{}", self.next_seq()),
                action: "cancel_turn".to_string(),
                target_version: None,
                download_path: None,
                sha256: None,
                source_commit: None,
                allow_source_build: false,
                force: true,
                adapter_policy: None,
                target_turn_id: Some(turn_id.to_string()),
                recovery_request_id: None,
                expected_progress_seq: None,
            };
            let _ = self.send_node_control(&ctrl);
        }
    }

    /// Phase 1 of P0-1 targeted single-turn recovery: validates evidence, live connection, and
    /// targeted-recovery capability, then delivers `op=107` (`action="recover_turn"`, explicit
    /// `target_turn_id`, `recovery_request_id`, `expected_progress_seq` — NEVER abusing
    /// `source_commit`). Occupancy is NOT released until explicit Phase 2 node confirmation
    /// (`confirm_stalled_turn_recovery`).
    #[allow(clippy::too_many_arguments)]
    pub fn recover_stalled_turn(
        &self,
        actor_id: &str,
        node_id: &str,
        turn_id: &str,
        expected_progress_seq: Option<u64>,
        note: Option<&str>,
        reset_subtask: bool,
        now_ts: i64,
    ) -> Result<(khora_core::TurnRecoveryResult, usize), ErrCode> {
        let connected = self.is_node_connected(node_id);
        let (pending_opt, result) = self.engine.request_stalled_turn_recovery(
            actor_id,
            node_id,
            turn_id,
            expected_progress_seq,
            note,
            reset_subtask,
            connected,
            now_ts,
        )?;
        if let Some(pending) = pending_opt {
            let ctrl_payload = json!({
                "node_id": node_id,
                "command_id": format!("recover:{}:{}", turn_id, pending.recovery_request_id),
                "action": "recover_turn",
                "target_turn_id": turn_id,
                "recovery_request_id": pending.recovery_request_id,
                "expected_progress_seq": pending.expected_progress_seq,
                "allow_source_build": false,
                "force": false,
            });
            if self
                .send_node_envelope(node_id, OpCode::NodeControl, &ctrl_payload)
                .is_err()
            {
                let failed = self.engine.mark_recovery_delivery_failed(
                    actor_id,
                    node_id,
                    turn_id,
                    &pending.recovery_request_id,
                    now_ts,
                )?;
                self.emit_webhook_event(
                    "turn_recovery",
                    format!("Turn {turn_id} on {node_id} recovery delivery failed"),
                    format!("outcome={}", failed.outcome as u8),
                    json!({
                        "kind": "turn_recovery_escalated",
                        "node_id": node_id,
                        "turn_id": turn_id,
                        "outcome": failed.outcome,
                        "command_exit_code": failed.command_exit_code,
                        "decision_basis": failed.audit.decision_basis,
                    }),
                );
                return Ok((failed, 0));
            }
            return Ok((result, 0));
        }

        if result.escalated_to_human {
            self.emit_webhook_event(
                "turn_recovery",
                format!("Turn {turn_id} on {node_id} escalated to human verification"),
                format!("outcome={}", result.outcome as u8),
                json!({
                    "kind": "turn_recovery_escalated",
                    "node_id": node_id,
                    "turn_id": turn_id,
                    "outcome": result.outcome,
                    "command_exit_code": result.command_exit_code,
                    "decision_basis": result.audit.decision_basis,
                }),
            );
        }
        Ok((result, 0))
    }

    /// Phase 2 of P0-1 targeted single-turn recovery: processes explicit node confirmation
    /// (`RecoveryConfirmationCode::TargetStopped`, `AbortedNewProgress`, etc.) and releases
    /// occupancy + unlocks downstream ONLY on confirmed `TargetStopped`.
    pub fn confirm_stalled_turn_recovery(
        &self,
        actor_id: &str,
        node_id: &str,
        conf: &khora_core::TurnRecoveryConfirmation,
        now_ts: i64,
    ) -> Result<(khora_core::TurnRecoveryResult, usize), ErrCode> {
        let (result, dispatches) = self
            .engine
            .confirm_stalled_turn_recovery(actor_id, node_id, conf, now_ts)?;
        if result.escalated_to_human {
            self.emit_webhook_event(
                "turn_recovery",
                format!(
                    "Turn {} on {node_id} recovery unconfirmed; escalated to human",
                    conf.target_turn_id
                ),
                format!("outcome={}", result.outcome as u8),
                json!({
                    "kind": "turn_recovery_escalated",
                    "node_id": node_id,
                    "turn_id": conf.target_turn_id,
                    "recovery_request_id": conf.recovery_request_id,
                    "outcome": result.outcome,
                    "command_exit_code": result.command_exit_code,
                    "decision_basis": result.audit.decision_basis,
                }),
            );
        }
        let dispatched = dispatches.len();
        self.forward_handoffs(&dispatches);
        Ok((result, dispatched))
    }

    /// Expires pending two-phase recovery requests that timed out waiting for explicit node
    /// confirmation, keeping turn occupancy held and notifying human operators at most once.
    pub fn sweep_timed_out_recoveries(&self, now_ts: i64) -> Result<usize, ErrCode> {
        let expired = self.engine.sweep_timed_out_recoveries(now_ts)?;
        let count = expired.len();
        for item in expired {
            self.emit_webhook_event(
                "turn_recovery",
                format!(
                    "Turn {} on {} recovery confirmation timed out; escalated to human",
                    item.turn_id, item.node_id
                ),
                format!("outcome={}", item.outcome as u8),
                json!({
                    "kind": "turn_recovery_confirm_timeout",
                    "node_id": item.node_id,
                    "turn_id": item.turn_id,
                    "recovery_request_id": item.recovery_request_id,
                    "outcome": item.outcome,
                    "command_exit_code": item.command_exit_code,
                    "decision_basis": item.audit.decision_basis,
                }),
            );
        }
        Ok(count)
    }

    /// P0-1 evidence-aware execution stall sweep: expires any timed-out recovery confirmations
    /// and emits at most one alert per stuck turn, with zero alerts on silent long builds,
    /// approval waits, or sleep-wake grace.
    pub fn sweep_execution_stalls(&self, now_ts: i64) -> Result<usize, ErrCode> {
        let _ = self.sweep_timed_out_recoveries(now_ts)?;
        let alerts = self.engine.sweep_execution_stalls(now_ts)?;
        let count = alerts.len();
        for alert in alerts {
            let mins = (alert.silent_sec / 60).max(1);
            let alert_title = format!(
                "Execution stall alert: {} turn {} (silent {}m)",
                alert.node_id, alert.turn_id, mins
            );
            let alert_msg = format!(
                "Node `{}` turn `{}` in `{}` has been silent for {}m (activity={:?}, rule_code={}, escalated={}). Open Console to inspect execution telemetry or trigger targeted recovery.",
                alert.node_id,
                alert.turn_id,
                alert.space_id,
                mins,
                alert.activity,
                alert.decision_basis.rule_code as u16,
                alert.escalated_to_human
            );
            self.emit_webhook_event(
                "execution_stall",
                alert_title.clone(),
                alert_msg.clone(),
                json!({
                    "kind": "execution_stall_alert",
                    "from_node_id": alert.node_id,
                    "node_id": alert.node_id,
                    "title": alert_title,
                    "message": alert_msg,
                    "urgency": if alert.escalated_to_human { "urgent" } else { "attention" },
                    "turn_id": alert.turn_id,
                    "space_id": alert.space_id,
                    "activity": alert.activity,
                    "silent_sec": alert.silent_sec,
                    "command_exit_code": alert.command_exit_code,
                    "sufficient_evidence_for_recovery": alert.sufficient_evidence_for_recovery,
                    "escalated_to_human": alert.escalated_to_human,
                    "decision_basis": alert.decision_basis,
                }),
            );
        }
        Ok(count)
    }

    /// Runs the built-in 0-Token turn-stall watchdog and dispatches outbound webhooks when any
    /// `Busy` node has been silent beyond `stall_threshold_sec`.
    pub fn sweep_stalled_turns(
        &self,
        stall_threshold_sec: u64,
        now_ts: i64,
    ) -> Result<usize, ErrCode> {
        let alerts = self.engine.sweep_stalled_turns(stall_threshold_sec, now_ts)?;
        let count = alerts.len();
        for alert in alerts {
            let mins = (alert.silent_sec / 60).max(1);
            let subtask_note = alert
                .subtask_id
                .as_deref()
                .map(|s| format!(" | subtask={s}"))
                .unwrap_or_default();
            self.emit_webhook_event(
                "execution_stall",
                format!(
                    "Node {} turn {} silent for {}m (possible hang)",
                    alert.node_id, alert.turn_id, mins
                ),
                format!(
                    "node={} | turn={} | space={}{} | silent={}s (use Console or cancel-turn API if stuck)",
                    alert.node_id, alert.turn_id, alert.space_id, subtask_note, alert.silent_sec
                ),
                serde_json::json!({
                    "node_id": alert.node_id,
                    "turn_id": alert.turn_id,
                    "space_id": alert.space_id,
                    "subtask_id": alert.subtask_id,
                    "goal_id": alert.goal_id,
                    "silent_sec": alert.silent_sec,
                    "urgency": "high",
                    "kind": "turn_stall_alert",
                }),
            );
        }
        Ok(count)
    }

    /// Evaluates 0-Token declarative `world_laws` from `world.manifest/default` and forwards
    /// any threshold-triggered alert dispatches to live idle `WORLD_PERCEPTION` peers.
    pub fn sweep_world_laws(
        &self,
        force_all: bool,
        now_ts: i64,
    ) -> Result<serde_json::Value, ErrCode> {
        let connected = self.connected_node_ids();
        let (summary, dispatches) = self
            .engine
            .sweep_world_laws(&connected, force_all, now_ts)?;
        self.forward_handoffs(&dispatches);
        // Decorative world-law drifts (e.g. virtual studio objects) stay inside the 2D studio
        // and internal agent stimuli (`forward_handoffs`) instead of spamming external human IM.
        Ok(summary)
    }
}

fn truncate_digest_chars(raw: &str, max_chars: usize) -> String {
    let single_line = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single_line.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}...")
    } else {
        head
    }
}

#[cfg(test)]
mod tests {
    use khora_proto::{GovPolicy, TurnDispatchPayload, TurnInputRef};

    use super::*;

    #[test]
    fn bounded_outbound_channel_returns_3002_when_full() -> Result<(), Box<dyn std::error::Error>> {
        let engine = Arc::new(HubEngine::new()?);
        let tokens = Arc::new(TokenStore::new());
        let state = HubState::with_outbound_capacity(engine, tokens, 1);
        let (tx, mut rx) = mpsc::channel(state.outbound_capacity());
        state.bind_node_conn("n_slow", 1, tx)?;

        let dispatch = DispatchInstruction {
            target_node_id: "n_slow".to_string(),
            payload: TurnDispatchPayload {
                turn_id: "t_1".to_string(),
                event_id: "e_1".to_string(),
                space_id: "sp_1".to_string(),
                gov_policy: GovPolicy::SteppedTurn,
                meta_version: 1,
                stage_hint: None,
                ephemeral_hints: Vec::new(),
                recalled_cards: Vec::new(),
                relation_hints: Vec::new(),
                recent_history: Vec::new(),
                input: TurnInputRef {
                    from_id: "c_1".to_string(),
                    content: "hi".to_string(),
                },
                turn_token_budget: 100,
                security_policy: None,
                runtime_control: None,
            },
        };

        assert_eq!(state.send_dispatch(&dispatch), Ok(()));
        assert_eq!(
            state.send_dispatch(&dispatch),
            Err(ErrCode::NodeUnavailable)
        );

        let received = rx.try_recv()?;
        assert_eq!(received.op, OpCode::TurnDispatch);
        assert_eq!(state.send_dispatch(&dispatch), Ok(()));
        Ok(())
    }

    #[test]
    fn goal_terminal_webhook_deduplicates_and_budget_buttons_build()
    -> Result<(), Box<dyn std::error::Error>> {
        use khora_proto::{CreateGoalBody, CreateSubtaskBody, Space, SpaceType, SubtaskStatus};

        let engine = Arc::new(HubEngine::new()?);
        engine.create_space(Space {
            space_id: "sp_1".to_string(),
            space_type: SpaceType::DynamicGroup,
            gov_policy: GovPolicy::Autonomous,
            member_ids: Vec::new(),
            shared_mem_scope_id: "mem_1".to_string(),
            stage_hint: None,
            max_turns: 20,
            token_budget_cap: 100_000,
            on_close_archive_mode: 0,
        })?;
        let goal = engine.create_goal(
            "admin_0",
            CreateGoalBody {
                goal_id: Some("g_term".to_string()),
                space_id: "sp_1".to_string(),
                objective: "Generic delivery".to_string(),
                acceptance_criteria: None,
                max_retries: Some(1),
            },
            1_000,
        )?;
        let _ = engine.add_subtask(
            &goal.goal_id,
            CreateSubtaskBody {
                subtask_id: Some("st_done".to_string()),
                owner_node_id: None,
                verifier_node_id: None,
                depends_on: Vec::new(),
                required_caps: Vec::new(),
                resource_locks: Vec::new(),
                reasoning_effort: None,
                content: "Do work".to_string(),
                max_retries: Some(1),
            },
            1_001,
        )?;
        let _ = engine.patch_subtask(
            "admin",
            "st_done",
            khora_core::PatchSubtaskRequest {
                force_status: Some(SubtaskStatus::Done),
                result_summary: Some("All checks green".to_string()),
                ..Default::default()
            },
            1_010,
        )?;

        let tokens = Arc::new(TokenStore::new());
        let state = HubState::new(engine, tokens);
        // First terminal webhook fires; second duplicate call for same terminal timestamp is suppressed.
        assert!(state.emit_goal_terminal_webhook("g_term", 1_011));
        assert!(!state.emit_goal_terminal_webhook("g_term", 1_012));

        let render = crate::webhooks::WebhookRenderConfig {
            console_url: Some("http://127.0.0.1:18780/#token=secret".to_string()),
            ..Default::default()
        };
        let hard_btns = state.action_links().build_buttons_for_event(
            &render,
            "budget_hard_cap",
            &json!({ "spent_usd": 52.0, "threshold_usd": 50.0 }),
            1_015,
        );
        assert_eq!(hard_btns.len(), 1);
        assert!(hard_btns[0].url.starts_with("http://127.0.0.1:18780/v1/actions/confirm?token="));

        let warn_btns = state.action_links().build_buttons_for_event(
            &render,
            "budget_warning",
            &json!({ "spent_usd": 41.0, "threshold_usd": 40.0 }),
            1_015,
        );
        assert_eq!(warn_btns.len(), 1);
        Ok(())
    }
}
