//! Pure-numeric real-time event broadcast bus for `op=401`..`op=407`.

use khora_proto::{
    ApprovalPendingPayload, Envelope, ErrCode, ExtDocDeltaPayload, MetricDeltaPayload, OpCode,
    PROTOCOL_VERSION, SpaceMemberPayload, StateChangePayload, TurnStreamPayload,
    WorldStimulusBroadcastPayload,
};
use tokio::sync::broadcast;

/// Default capacity of the in-memory broadcast channel.
pub const DEFAULT_EVENT_BUS_CAPACITY: usize = 256;

/// Canonical pure-numeric hub events broadcast to subscribed clients.
#[derive(Debug, Clone, PartialEq)]
pub enum HubEvent {
    /// `op=401`: Node lifecycle state transition.
    NodeState(StateChangePayload),
    /// `op=402`: Space membership change.
    SpaceMember(SpaceMemberPayload),
    /// `op=403`: Turn execution stream chunk or completion delivery.
    TurnStream(TurnStreamPayload),
    /// `op=404`: Tool execution waiting on human approval.
    ApprovalPending(ApprovalPendingPayload),
    /// `op=405`: Live node numeric metric delta broadcast.
    MetricDelta(MetricDeltaPayload),
    /// `op=406`: Lightweight invalidation notice for opaque external documents.
    ExtDocDelta(ExtDocDeltaPayload),
    /// `op=407`: Neutral world sensory stimulus or agent expression trajectory event.
    WorldStimulus(WorldStimulusBroadcastPayload),
}

impl HubEvent {
    #[must_use]
    pub const fn op_code(&self) -> OpCode {
        match self {
            Self::NodeState(_) => OpCode::NodeStateBroadcast,
            Self::SpaceMember(_) => OpCode::SpaceMemberBroadcast,
            Self::TurnStream(_) => OpCode::TurnStreamBroadcast,
            Self::ApprovalPending(_) => OpCode::ApprovalPendingBroadcast,
            Self::MetricDelta(_) => OpCode::MetricDeltaBroadcast,
            Self::ExtDocDelta(_) => OpCode::ExtDocBroadcast,
            Self::WorldStimulus(_) => OpCode::WorldStimulus,
        }
    }

    /// Encodes the event into the canonical wire envelope `{ v, op, seq, ts, p }`.
    pub fn to_envelope(&self, seq: u64, ts: i64) -> Result<Envelope, ErrCode> {
        let p = match self {
            Self::NodeState(payload) => serde_json::to_value(payload),
            Self::SpaceMember(payload) => serde_json::to_value(payload),
            Self::TurnStream(payload) => serde_json::to_value(payload),
            Self::ApprovalPending(payload) => serde_json::to_value(payload),
            Self::MetricDelta(payload) => serde_json::to_value(payload),
            Self::ExtDocDelta(payload) => serde_json::to_value(payload),
            Self::WorldStimulus(payload) => serde_json::to_value(payload),
        }
        .map_err(|_| ErrCode::InternalError)?;

        Ok(Envelope {
            v: PROTOCOL_VERSION,
            op: self.op_code(),
            seq,
            ref_seq: None,
            ts,
            p,
        })
    }
}

/// Thread-safe fan-out broadcast bus for pure-numeric hub events.
#[derive(Debug, Clone)]
pub struct EventBus {
    tx: broadcast::Sender<HubEvent>,
}

impl Default for EventBus {
    fn default() -> Self {
        Self::new(DEFAULT_EVENT_BUS_CAPACITY)
    }
}

impl EventBus {
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let cap = capacity.max(16);
        let (tx, _rx) = broadcast::channel(cap);
        Self { tx }
    }

    /// Subscribes to live `HubEvent` frames (`401` / `402` / `403`).
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<HubEvent> {
        self.tx.subscribe()
    }

    /// Broadcasts `op=401` (`NodeStateBroadcast`). Returns receiver count notified.
    pub fn publish_node_state(&self, payload: StateChangePayload) -> usize {
        self.publish(HubEvent::NodeState(payload))
    }

    /// Broadcasts `op=402` (`SpaceMemberBroadcast`). Returns receiver count notified.
    pub fn publish_space_member(&self, payload: SpaceMemberPayload) -> usize {
        self.publish(HubEvent::SpaceMember(payload))
    }

    /// Broadcasts `op=403` (`TurnStreamBroadcast`). Returns receiver count notified.
    pub fn publish_turn_stream(&self, payload: TurnStreamPayload) -> usize {
        self.publish(HubEvent::TurnStream(payload))
    }

    /// Broadcasts `op=404` (`ApprovalPendingBroadcast`). Returns receiver count notified.
    pub fn publish_approval_pending(&self, payload: ApprovalPendingPayload) -> usize {
        self.publish(HubEvent::ApprovalPending(payload))
    }

    /// Broadcasts `op=405` (`MetricDeltaBroadcast`). Returns receiver count notified.
    pub fn publish_metric_delta(&self, payload: MetricDeltaPayload) -> usize {
        self.publish(HubEvent::MetricDelta(payload))
    }

    /// Broadcasts `op=406` (`ExtDocBroadcast`). Returns receiver count notified.
    pub fn publish_ext_doc_delta(&self, payload: ExtDocDeltaPayload) -> usize {
        self.publish(HubEvent::ExtDocDelta(payload))
    }

    /// Broadcasts `op=407` (`WorldStimulus`). Returns receiver count notified.
    pub fn publish_world_stimulus(&self, payload: WorldStimulusBroadcastPayload) -> usize {
        self.publish(HubEvent::WorldStimulus(payload))
    }

    pub fn publish(&self, event: HubEvent) -> usize {
        self.tx.send(event).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use khora_proto::{
        LifecycleState, PhaseCode, ReasonCode, SpaceMemberAction, SpaceType, StreamEventKind,
        UsageStats,
    };

    use super::*;

    #[test]
    fn event_bus_fans_out_numeric_401_402_403_frames() -> Result<(), Box<dyn std::error::Error>> {
        let bus = EventBus::default();
        let mut rx_a = bus.subscribe();
        let mut rx_b = bus.subscribe();

        let state_payload = StateChangePayload {
            node_id: "n_c".to_string(),
            space_id: Some("sp_1".to_string()),
            prev_state: LifecycleState::Idle,
            next_state: LifecycleState::Busy,
            reason_code: ReasonCode::EventWake,
            turn_id: Some("t_1".to_string()),
        };
        assert_eq!(bus.publish_node_state(state_payload.clone()), 2);

        let member_payload = SpaceMemberPayload {
            space_id: "sp_1".to_string(),
            space_type: SpaceType::DynamicGroup,
            node_id: "n_c".to_string(),
            action: SpaceMemberAction::Joined,
            member_count: 1,
        };
        assert_eq!(bus.publish_space_member(member_payload.clone()), 2);

        let stream_payload = TurnStreamPayload {
            turn_id: "t_1".to_string(),
            space_id: "sp_1".to_string(),
            node_id: "n_c".to_string(),
            event_kind: StreamEventKind::Done,
            phase_code: PhaseCode::OutputDelta,
            status_code: Some(0),
            delta: "done".to_string(),
            usage: Some(UsageStats::default()),
        };
        assert_eq!(bus.publish_turn_stream(stream_payload.clone()), 2);

        let e1 = rx_a.try_recv()?;
        let e2 = rx_a.try_recv()?;
        let e3 = rx_a.try_recv()?;
        assert_eq!(e1.op_code(), OpCode::NodeStateBroadcast);
        assert_eq!(e2.op_code(), OpCode::SpaceMemberBroadcast);
        assert_eq!(e3.op_code(), OpCode::TurnStreamBroadcast);

        let env1 = e1.to_envelope(1, 100).map_err(|e| format!("{e:?}"))?;
        assert_eq!(env1.op, OpCode::NodeStateBroadcast);
        assert_eq!(env1.p["next_state"], serde_json::json!(3));

        assert_eq!(rx_b.try_recv()?, HubEvent::NodeState(state_payload));
        assert_eq!(rx_b.try_recv()?, HubEvent::SpaceMember(member_payload));
        assert_eq!(rx_b.try_recv()?, HubEvent::TurnStream(stream_payload));

        let metric_payload = MetricDeltaPayload {
            node_id: "n_c".to_string(),
            metric_id: "m_01".to_string(),
            prev_value: 0.9,
            next_value: 0.15,
        };
        assert_eq!(bus.publish_metric_delta(metric_payload.clone()), 2);
        let e4 = rx_a.try_recv()?;
        assert_eq!(e4.op_code(), OpCode::MetricDeltaBroadcast);
        let env4 = e4.to_envelope(4, 104).map_err(|e| format!("{e:?}"))?;
        assert_eq!(env4.op, OpCode::MetricDeltaBroadcast);
        assert_eq!(env4.p["metric_id"], serde_json::json!("m_01"));
        assert_eq!(rx_b.try_recv()?, HubEvent::MetricDelta(metric_payload));

        let ext_payload = ExtDocDeltaPayload {
            namespace: "ext_ns".to_string(),
            key: "doc_a".to_string(),
            version: 3,
            deleted: false,
        };
        assert_eq!(bus.publish_ext_doc_delta(ext_payload.clone()), 2);
        let e5 = rx_a.try_recv()?;
        assert_eq!(e5.op_code(), OpCode::ExtDocBroadcast);
        let env5 = e5.to_envelope(5, 105).map_err(|e| format!("{e:?}"))?;
        assert_eq!(env5.op, OpCode::ExtDocBroadcast);
        assert_eq!(env5.p["version"], serde_json::json!(3));
        assert_eq!(rx_b.try_recv()?, HubEvent::ExtDocDelta(ext_payload));
        Ok(())
    }
}
