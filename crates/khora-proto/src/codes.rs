use bitflags::bitflags;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_repr::{Deserialize_repr, Serialize_repr};

pub const PROTOCOL_VERSION: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum LifecycleState {
    Unregistered = 0,
    Offline = 1,
    Idle = 2,
    Busy = 3,
    Blocked = 4,
    Sleeping = 5,
    Offboarded = 6,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u16)]
pub enum ReasonCode {
    Normal = 0,
    IdleTimeout = 101,
    EventWake = 102,
    QuotaExhausted = 201,
    NodeOverloaded = 202,
    BudgetOrStepCap = 203,
    GracefulDisconnect = 301,
    HeartbeatTimeout = 302,
    ApprovalRequired = 401,
    OffboardCommand = 501,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum SpaceType {
    Exclusive = 0,
    DynamicGroup = 1,
    GlobalPublic = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum GovPolicy {
    StrictFlow = 0,
    SteppedTurn = 1,
    Autonomous = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum MemScope {
    Private = 0,
    SpaceShared = 1,
    GlobalShared = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum MemTier {
    Hot = 0,
    Warm = 1,
    ColdArchive = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum OffboardMemPolicy {
    ColdSeal = 0,
    DistillHandover = 1,
    PurgePrivate = 2,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum NodeKind {
    #[default]
    ApiShell = 0,
    ExternalAdapter = 1,
    AutomationScript = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum TokenRole {
    Admin = 0,
    Node = 1,
    Client = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum PhaseCode {
    OutputDelta = 0,
    Reasoning = 1,
    ToolExec = 2,
    Verification = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum ApprovalDecision {
    Reject = 0,
    AllowOnce = 1,
    AllowSpace = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum MetricOp {
    Lt = 0,
    Lte = 1,
    Gt = 2,
    Gte = 3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum SpaceMemberAction {
    Joined = 1,
    Left = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum StreamEventKind {
    Chunk = 0,
    Done = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum ProposalStatus {
    Pending = 0,
    Accepted = 1,
    Rejected = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum HistoryRole {
    User = 0,
    Assistant = 1,
    Tool = 2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum OrgRelCode {
    ReportsTo = 0,
    DelegatesTo = 1,
    PeersWith = 2,
    CanSummon = 3,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum SecurityTier {
    #[default]
    RequireApproval = 0,
    Allowlist = 1,
    FullAccess = 2,
}

impl TryFrom<u8> for SecurityTier {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::RequireApproval),
            1 => Ok(Self::Allowlist),
            2 => Ok(Self::FullAccess),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum ApprovalTimeoutAction {
    #[default]
    RejectAndContinue = 0,
    AutoAllowAllowlisted = 1,
}

impl TryFrom<u8> for ApprovalTimeoutAction {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::RejectAndContinue),
            1 => Ok(Self::AutoAllowAllowlisted),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

/// Ownership mode for agent persona synchronization between local files and Hub `NodeMeta`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum SyncMode {
    #[default]
    HubManaged = 0,
    AgentLocal = 1,
    Bidirectional = 2,
}

impl TryFrom<u8> for SyncMode {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::HubManaged),
            1 => Ok(Self::AgentLocal),
            2 => Ok(Self::Bidirectional),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

/// Outcome code returned by `POST /v1/nodes/{node_id}/sync/persona`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum SyncResolution {
    #[default]
    NoChange = 0,
    AppliedToHub = 1,
    PullFromHub = 2,
    ConflictProposed = 3,
}

impl TryFrom<u8> for SyncResolution {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::NoChange),
            1 => Ok(Self::AppliedToHub),
            2 => Ok(Self::PullFromHub),
            3 => Ok(Self::ConflictProposed),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

/// Lifecycle state of a persistent Goal board.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum GoalStatus {
    #[default]
    Active = 0,
    Blocked = 1,
    Completed = 2,
    Failed = 3,
}

impl TryFrom<u8> for GoalStatus {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Active),
            1 => Ok(Self::Blocked),
            2 => Ok(Self::Completed),
            3 => Ok(Self::Failed),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

/// Lifecycle state of a single subtask node inside a Goal DAG.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum SubtaskStatus {
    #[default]
    Pending = 0,
    Ready = 1,
    Running = 2,
    InReview = 3,
    Done = 4,
    Failed = 5,
    /// Cooperatively yielded by its owner while awaiting an external async condition
    /// (such as CI builds, remote compilation, or an external callback) so the node
    /// releases its scheduling slot until `wait_until_ts` or an explicit resume.
    Waiting = 6,
    /// Paused at a peer-review round checkpoint awaiting human decision (continue with extra
    /// rounds + optional directive, accept as Done, or drop as Failed). Distinct from `Failed (5)`.
    NeedsDecision = 7,
}

impl TryFrom<u8> for SubtaskStatus {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Pending),
            1 => Ok(Self::Ready),
            2 => Ok(Self::Running),
            3 => Ok(Self::InReview),
            4 => Ok(Self::Done),
            5 => Ok(Self::Failed),
            6 => Ok(Self::Waiting),
            7 => Ok(Self::NeedsDecision),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

/// Panel-controlled reasoning effort tier (`0..=5`) translated to native provider / CLI controls.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum ReasoningEffort {
    #[default]
    Auto = 0,
    Off = 1,
    Low = 2,
    Medium = 3,
    High = 4,
    Max = 5,
}

impl ReasoningEffort {
    #[must_use]
    pub const fn default_thinking_budget_tokens(self) -> u32 {
        match self {
            Self::Auto | Self::Off => 0,
            Self::Low => 1_024,
            Self::Medium => 4_096,
            Self::High => 12_000,
            Self::Max => 24_576,
        }
    }
}

impl TryFrom<u8> for ReasoningEffort {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Auto),
            1 => Ok(Self::Off),
            2 => Ok(Self::Low),
            3 => Ok(Self::Medium),
            4 => Ok(Self::High),
            5 => Ok(Self::Max),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

/// Neutral sensory stimulus classification delivered via `POST /v1/world/stimulus` / `OpCode::WorldStimulus`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u8)]
pub enum StimulusKind {
    #[default]
    SpatialOccluded = 0,
    PeerEnteredRoom = 1,
    PeerActionNearby = 2,
    UserInteraction = 3,
    CustomEnv = 4,
}

impl TryFrom<u8> for StimulusKind {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::SpatialOccluded),
            1 => Ok(Self::PeerEnteredRoom),
            2 => Ok(Self::PeerActionNearby),
            3 => Ok(Self::UserInteraction),
            4 => Ok(Self::CustomEnv),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u16)]
pub enum OpCode {
    NodeRegister = 101,
    NodeWelcome = 102,
    NodeHeartbeat = 103,
    NodeStateChange = 104,
    NodeMetaSync = 105,
    NodeOffboard = 106,
    NodeControl = 107,

    ClientInput = 201,
    TurnDispatch = 202,
    TurnChunk = 203,
    TurnDone = 204,
    ToolMountReq = 205,
    ToolMountRes = 206,
    ToolExecReq = 207,
    ToolExecRes = 208,
    ApprovalDecision = 209,

    MemSearchReq = 301,
    MemSearchRes = 302,
    MemWriteReq = 303,
    MemWriteRes = 304,
    MemTierUpdateReq = 305,

    NodeStateBroadcast = 401,
    SpaceMemberBroadcast = 402,
    TurnStreamBroadcast = 403,
    ApprovalPendingBroadcast = 404,
    MetricDeltaBroadcast = 405,
    ExtDocBroadcast = 406,
    WorldStimulus = 407,

    Ack = 900,
    Error = 999,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize_repr, Deserialize_repr)]
#[repr(u16)]
pub enum ErrCode {
    AuthInvalid = 1001,
    ProtoVersionMismatch = 1002,
    InvalidPayload = 1003,
    MetaVersionStale = 1004,

    PermissionDenied = 2001,
    TokenBudgetExceeded = 2002,
    MaxTurnsExceeded = 2003,
    ApprovalPending = 2004,

    NodeNotFound = 3001,
    NodeUnavailable = 3002,
    SpaceNotFoundOrNotMember = 3003,

    MemScopeForbidden = 4001,
    MemCardNotFound = 4002,
    ExtDocNotFound = 4003,

    InternalError = 5000,
}

impl std::fmt::Display for ErrCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", *self as u16)
    }
}

impl std::error::Error for ErrCode {}

impl TryFrom<u8> for LifecycleState {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Unregistered),
            1 => Ok(Self::Offline),
            2 => Ok(Self::Idle),
            3 => Ok(Self::Busy),
            4 => Ok(Self::Blocked),
            5 => Ok(Self::Sleeping),
            6 => Ok(Self::Offboarded),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

impl TryFrom<u16> for ReasonCode {
    type Error = ErrCode;

    fn try_from(value: u16) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Normal),
            101 => Ok(Self::IdleTimeout),
            102 => Ok(Self::EventWake),
            201 => Ok(Self::QuotaExhausted),
            202 => Ok(Self::NodeOverloaded),
            203 => Ok(Self::BudgetOrStepCap),
            301 => Ok(Self::GracefulDisconnect),
            302 => Ok(Self::HeartbeatTimeout),
            401 => Ok(Self::ApprovalRequired),
            501 => Ok(Self::OffboardCommand),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

impl TryFrom<u8> for MemScope {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Private),
            1 => Ok(Self::SpaceShared),
            2 => Ok(Self::GlobalShared),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

impl TryFrom<u8> for MemTier {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Hot),
            1 => Ok(Self::Warm),
            2 => Ok(Self::ColdArchive),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

impl TryFrom<u8> for SpaceType {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Exclusive),
            1 => Ok(Self::DynamicGroup),
            2 => Ok(Self::GlobalPublic),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

impl TryFrom<u8> for GovPolicy {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::StrictFlow),
            1 => Ok(Self::SteppedTurn),
            2 => Ok(Self::Autonomous),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

impl TryFrom<u8> for OffboardMemPolicy {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::ColdSeal),
            1 => Ok(Self::DistillHandover),
            2 => Ok(Self::PurgePrivate),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

impl TryFrom<u8> for ApprovalDecision {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Reject),
            1 => Ok(Self::AllowOnce),
            2 => Ok(Self::AllowSpace),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

impl TryFrom<u8> for ProposalStatus {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::Pending),
            1 => Ok(Self::Accepted),
            2 => Ok(Self::Rejected),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

impl TryFrom<u8> for HistoryRole {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::User),
            1 => Ok(Self::Assistant),
            2 => Ok(Self::Tool),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

impl TryFrom<u8> for OrgRelCode {
    type Error = ErrCode;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0 => Ok(Self::ReportsTo),
            1 => Ok(Self::DelegatesTo),
            2 => Ok(Self::PeersWith),
            3 => Ok(Self::CanSummon),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

impl TryFrom<u16> for OpCode {
    type Error = ErrCode;

    fn try_from(value: u16) -> Result<Self, ErrCode> {
        match value {
            101 => Ok(Self::NodeRegister),
            102 => Ok(Self::NodeWelcome),
            103 => Ok(Self::NodeHeartbeat),
            104 => Ok(Self::NodeStateChange),
            105 => Ok(Self::NodeMetaSync),
            106 => Ok(Self::NodeOffboard),
            107 => Ok(Self::NodeControl),
            201 => Ok(Self::ClientInput),
            202 => Ok(Self::TurnDispatch),
            203 => Ok(Self::TurnChunk),
            204 => Ok(Self::TurnDone),
            205 => Ok(Self::ToolMountReq),
            206 => Ok(Self::ToolMountRes),
            207 => Ok(Self::ToolExecReq),
            208 => Ok(Self::ToolExecRes),
            209 => Ok(Self::ApprovalDecision),
            301 => Ok(Self::MemSearchReq),
            302 => Ok(Self::MemSearchRes),
            303 => Ok(Self::MemWriteReq),
            304 => Ok(Self::MemWriteRes),
            305 => Ok(Self::MemTierUpdateReq),
            401 => Ok(Self::NodeStateBroadcast),
            402 => Ok(Self::SpaceMemberBroadcast),
            403 => Ok(Self::TurnStreamBroadcast),
            404 => Ok(Self::ApprovalPendingBroadcast),
            405 => Ok(Self::MetricDeltaBroadcast),
            406 => Ok(Self::ExtDocBroadcast),
            407 => Ok(Self::WorldStimulus),
            900 => Ok(Self::Ack),
            999 => Ok(Self::Error),
            _ => Err(ErrCode::InvalidPayload),
        }
    }
}

bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub struct FeatureFlags: u64 {
        const METRIC_INJECTION = 1 << 0;
        const RELATION_IMPRESSION = 1 << 1;
        const PERSONA_EVOLUTION = 1 << 2;
        const AUTO_SLEEP = 1 << 3;
        const SLEEP_CONSOLIDATION = 1 << 4;
        const NODE_LOCAL_PRIVATE_MEM = 1 << 5;
        const GUEST_OWNED_CORE_PAYLOAD = 1 << 6;
        const WORLD_PERCEPTION = 1 << 7;
    }
}

impl Serialize for FeatureFlags {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_u64(self.bits())
    }
}

impl<'de> Deserialize<'de> for FeatureFlags {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let bits = u64::deserialize(deserializer)?;
        Ok(FeatureFlags::from_bits_truncate(bits))
    }
}
