// Strict External Presentation Dictionary for Khora's pure numeric protocol codes.
// All human-readable Chinese labels, colors, tones, and descriptions live strictly here.

export type Tone = 'neutral' | 'blue' | 'emerald' | 'amber' | 'rose' | 'violet' | 'slate';

export interface DictEntry {
  code: number;
  label: string;
  shortLabel?: string;
  desc: string;
  tone: Tone;
}

export interface FeatureFlagDef {
  bit: number;
  mask: number;
  key: string;
  label: string;
  desc: string;
}

export const LIFECYCLE_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: '未注册', shortLabel: 'UNREG', desc: '节点尚未完成 op=101 握手注册', tone: 'slate' },
  1: { code: 1, label: '已离线', shortLabel: 'OFFLINE', desc: '节点断开或因配额/心跳超时进入离线态', tone: 'rose' },
  2: { code: 2, label: '待命就绪', shortLabel: 'STANDBY', desc: '节点在线就绪，可立即承接任务', tone: 'emerald' },
  3: { code: 3, label: '执行中', shortLabel: 'ACTIVE', desc: '节点正在推理、调用工具或流式输出', tone: 'blue' },
  4: { code: 4, label: '等待审批', shortLabel: 'APPROVAL', desc: '触发高危工具硬拦截，挂起等待人类放行', tone: 'amber' },
  5: { code: 5, label: '休眠态', shortLabel: 'SLEEP · 0T', desc: '低功耗休眠并执行记忆沉淀，有事件即唤醒', tone: 'violet' },
  6: { code: 6, label: '已注销', shortLabel: 'OFFBOARD', desc: '永久离职终态，不再参与任何调度', tone: 'slate' },
};

export const REASON_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: '正常', desc: '常规状态流转', tone: 'neutral' },
  101: { code: 101, label: '空闲超时休眠', desc: '达到 idle_sleep_sec 自动休眠', tone: 'violet' },
  102: { code: 102, label: '事件唤醒', desc: '新对话或自动接力触发唤醒', tone: 'blue' },
  201: { code: 201, label: '配额耗尽', desc: '上游模型配额/余额耗尽，触发停损保护', tone: 'rose' },
  202: { code: 202, label: '算力过载', desc: '节点负载过高，暂缓派单', tone: 'amber' },
  203: { code: 203, label: '预算或轮次熔断', desc: '触发空间 max_turns 或 token_budget_cap 熔断', tone: 'amber' },
  301: { code: 301, label: '优雅下线', desc: '节点主动断开连接', tone: 'slate' },
  302: { code: 302, label: '心跳超时', desc: '看门狗检测到节点失联', tone: 'rose' },
  401: { code: 401, label: '需人工审批', desc: '工具位于 approval_required_tools 受控列表', tone: 'amber' },
  501: { code: 501, label: '管理员注销', desc: '执行离职交接与注销指令', tone: 'slate' },
};

export const SPACE_TYPE_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: '专属单人方盒', shortLabel: 'EXCLUSIVE', desc: '严格 1 位节点成员的私有工作空间', tone: 'violet' },
  1: { code: 1, label: '协作群组方盒', shortLabel: 'WAR ROOM', desc: '多节点成员共享记忆与接力协作方盒', tone: 'blue' },
  2: { code: 2, label: '全局公共空间', shortLabel: 'GLOBAL', desc: '所有在线节点默认可见的开放空间', tone: 'emerald' },
};

export const GOV_POLICY_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: '严格流水线', shortLabel: 'STRICT FLOW', desc: '按 FlowEdge 有向边严格串联交接', tone: 'violet' },
  1: { code: 1, label: '步进回合制', shortLabel: 'STEPPED', desc: '按轮次可控步进派发，防无限对话循环', tone: 'blue' },
  2: { code: 2, label: '自主协作态', shortLabel: 'AUTO', desc: '允许成员在预算熔断内自由响应', tone: 'emerald' },
};

export const MEM_SCOPE_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: '节点私有', shortLabel: '私有', desc: '仅归属节点可见的私有记忆域', tone: 'violet' },
  1: { code: 1, label: '空间共享', shortLabel: '空间共享', desc: '同一方盒内成员共享的项目记忆', tone: 'blue' },
  2: { code: 2, label: '全局共享', shortLabel: '全局共享', desc: '全工作台通用的长期规范与共识', tone: 'emerald' },
};

export const MEM_TIER_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: '热区', desc: '高热度活跃记忆，优先注入上下文', tone: 'rose' },
  1: { code: 1, label: '温区', desc: '次高频记忆，按图谱关联按需召回', tone: 'amber' },
  2: { code: 2, label: '冷归档', desc: '0-Token 数学衰减归档，可随时一键解冻', tone: 'slate' },
};

export const OFFBOARD_POLICY_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: '冷封存私有记忆', desc: '保留审计记录，将所有私有记忆降级冷归档', tone: 'blue' },
  1: { code: 1, label: '提炼交接至接任节点', desc: '提炼关键经验转交至指定接任节点', tone: 'emerald' },
  2: { code: 2, label: '彻底清空私有记忆', desc: '立即销毁该节点的全部私有记忆卡片', tone: 'rose' },
};

export const PROPOSAL_STATUS_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: '待审批', desc: '历史待确认的演化草案', tone: 'amber' },
  1: { code: 1, label: '已自主生效', desc: '已按世界规则热推生效，支持一键回滚', tone: 'emerald' },
  2: { code: 2, label: '已驳回', desc: '保持原人设内核不变', tone: 'slate' },
};

export const APPROVAL_DECISION_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: '驳回', desc: '拒绝本次工具调用并返回拦截状态', tone: 'rose' },
  1: { code: 1, label: '单次放行', desc: '仅允许当前这一次工具执行', tone: 'blue' },
  2: { code: 2, label: '本空间放行', desc: '本空间内同类工具后续自动放行', tone: 'emerald' },
};

export const SECURITY_TIER_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: '要求审批', shortLabel: 'ASK', desc: '所有敏感工具均挂起等待人类放行', tone: 'amber' },
  1: { code: 1, label: '白名单放行', shortLabel: 'ALLOWLIST', desc: '白名单内的工具与命令自动放行，其余走审批', tone: 'blue' },
  2: { code: 2, label: '完全访问', shortLabel: 'FULL', desc: '节点已授权工具全自动放行并透传至原生 CLI', tone: 'emerald' },
};

export const APPROVAL_TIMEOUT_ACTION_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: '超时驳回继续', desc: '超时无人审批时自动驳回并解堵节点，不死等', tone: 'amber' },
  1: { code: 1, label: '超时白名单放行', desc: '超时时白名单工具自动放行，其余驳回', tone: 'blue' },
};

export const SYNC_MODE_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: 'Hub 主导', desc: '中枢为主源，本地自动拉取缓存', tone: 'blue' },
  1: { code: 1, label: 'Agent 本地主导', desc: '尊重本地 SOUL.md/CLAUDE.md 并上推留档', tone: 'emerald' },
  2: { code: 2, label: '双向协同', desc: '版本+哈希双向同步，并发冲突生成提案不覆写', tone: 'violet' },
};

export const PHASE_CODE_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: '流式输出', shortLabel: 'STREAM', desc: '最终正文流式增量输出', tone: 'emerald' },
  1: { code: 1, label: '思考阶段', shortLabel: 'THINK', desc: '模型内部推理与任务拆解阶段', tone: 'violet' },
  2: { code: 2, label: '工具调用', shortLabel: 'TOOL', desc: '两段式 JIT 工具挂载与执行阶段', tone: 'blue' },
  3: { code: 3, label: '结果校验', shortLabel: 'VERIFY', desc: '结果自检与约束核验阶段', tone: 'amber' },
};

export const REASONING_EFFORT_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: '自动默认', shortLabel: 'AUTO', desc: '沿用模型或本地 CLI 默认推理策略', tone: 'slate' },
  1: { code: 1, label: '关闭思考', shortLabel: 'OFF', desc: '关闭扩展思考，最快响应、最省 Token', tone: 'neutral' },
  2: { code: 2, label: '轻度思考', shortLabel: 'LOW', desc: '轻量推理（约 1K 思考预算），适合日常问答与快速修改', tone: 'emerald' },
  3: { code: 3, label: '标准思考', shortLabel: 'MED', desc: '均衡深度推理（约 4K 思考预算），适合常规开发任务', tone: 'blue' },
  4: { code: 4, label: '深度思考', shortLabel: 'HIGH', desc: '高强度深度推演（约 12K 思考预算），适合架构设计与排错', tone: 'violet' },
  5: { code: 5, label: '极限思考', shortLabel: 'MAX', desc: '满档极限思考（约 24K 思考预算 / Codex xhigh / Claude max）', tone: 'rose' },
};

export const METRIC_OP_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: '小于', shortLabel: '<', desc: '指标值严格小于阈值时触发', tone: 'blue' },
  1: { code: 1, label: '小于等于', shortLabel: '<=', desc: '指标值小于或等于阈值时触发', tone: 'blue' },
  2: { code: 2, label: '大于', shortLabel: '>', desc: '指标值严格大于阈值时触发', tone: 'amber' },
  3: { code: 3, label: '大于等于', shortLabel: '>=', desc: '指标值大于或等于阈值时触发', tone: 'amber' },
};

export const FEATURE_FLAGS_DICT: FeatureFlagDef[] = [
  {
    bit: 0,
    mask: 1 << 0,
    key: 'METRIC_INJECTION',
    label: '状态指标自动感知',
    desc: '当电量/负载等指标触及阈值时，引擎自动向角色注入状态提示',
  },
  {
    bit: 1,
    mask: 1 << 1,
    key: 'RELATION_IMPRESSION',
    label: '合作自动印象总结',
    desc: '与其他角色协作/接力结束后，由引擎按世界规则自动通知双方总结合作印象',
  },
  {
    bit: 2,
    mask: 1 << 2,
    key: 'PERSONA_EVOLUTION',
    label: '记忆自主成长',
    desc: '从热区私有记忆按世界规则自动提炼成长并热推生效（全程留痕，随时可一键回滚，无需人工审批）',
  },
  {
    bit: 3,
    mask: 1 << 3,
    key: 'AUTO_SLEEP',
    label: '空闲自动休眠省电',
    desc: '空闲超过设定时长自动去茶水间休眠，有任务/接力自动唤醒',
  },
  {
    bit: 4,
    mask: 1 << 4,
    key: 'SLEEP_CONSOLIDATION',
    label: '休眠自动记忆沉淀',
    desc: '休眠时引擎自动将对话与协作流水沉淀为热/温/冷记忆卡片',
  },
  {
    bit: 5,
    mask: 1 << 5,
    key: 'NODE_LOCAL_PRIVATE_MEM',
    label: '优先本地私有记忆',
    desc: '允许外部强手优先读取本地私有记忆库，保护本地隐私',
  },
  {
    bit: 6,
    mask: 1 << 6,
    key: 'GUEST_OWNED_CORE_PAYLOAD',
    label: '尊重外部自有内核',
    desc: '接入 Codex / Claude Code 等外部强手时尊重其本地 SOUL.md / CLAUDE.md',
  },
];

export const GOAL_STATUS_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: '推进中', desc: 'GoalStatus::Active — DAG 调度运行中', tone: 'blue' },
  1: { code: 1, label: '已阻塞', desc: 'GoalStatus::Blocked — 等待依赖或人工介入', tone: 'amber' },
  2: { code: 2, label: '已完成', desc: 'GoalStatus::Completed — 全部子任务完成并已沉淀置顶知识卡', tone: 'emerald' },
  3: { code: 3, label: '已失败', desc: 'GoalStatus::Failed — 存在重试耗尽的失败子任务', tone: 'rose' },
};

export const SUBTASK_STATUS_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: '待解锁', desc: 'SubtaskStatus::Pending — 等待前置 depends_on 完成', tone: 'slate' },
  1: { code: 1, label: '已就绪', desc: 'SubtaskStatus::Ready — 依赖满足，待派发执行者', tone: 'blue' },
  2: { code: 2, label: '执行中', desc: 'SubtaskStatus::Running — 执行者正在处理 turn', tone: 'blue' },
  3: { code: 3, label: '待验收', desc: 'SubtaskStatus::InReview — 已自动派发独立验收者复核', tone: 'amber' },
  4: { code: 4, label: '已完成', desc: 'SubtaskStatus::Done — 通过验收并解锁下游', tone: 'emerald' },
  5: { code: 5, label: '已失败', desc: 'SubtaskStatus::Failed — 执行异常且超过重试上限，或人工确认止损', tone: 'rose' },
  6: { code: 6, label: '异步等待中', desc: 'SubtaskStatus::Waiting — 已挂起等待外部构建/CI，释放节点调度权', tone: 'violet' },
  7: { code: 7, label: '评审待拍板', desc: 'SubtaskStatus::NeedsDecision — 达到自动评审轮次上限暂停，等待人类查看决策简报后决定继续/放行/终止', tone: 'amber' },
};

export const OP_CODE_DICT: Record<number, DictEntry> = {
  101: { code: 101, label: '节点注册握手', desc: 'NodeRegister', tone: 'blue' },
  102: { code: 102, label: '中枢欢迎回执', desc: 'NodeWelcome', tone: 'emerald' },
  103: { code: 103, label: '节点心跳上报', desc: 'NodeHeartbeat', tone: 'slate' },
  104: { code: 104, label: '节点状态上报', desc: 'NodeStateChange', tone: 'amber' },
  105: { code: 105, label: '内核热推同步', desc: 'NodeMetaSync', tone: 'violet' },
  106: { code: 106, label: '节点离职通知', desc: 'NodeOffboard', tone: 'rose' },
  201: { code: 201, label: '客户端指令下发', desc: 'ClientInput', tone: 'blue' },
  202: { code: 202, label: '增量回合派单', desc: 'TurnDispatch', tone: 'blue' },
  203: { code: 203, label: '流式分片回传', desc: 'TurnChunk', tone: 'emerald' },
  204: { code: 204, label: '回合完成回执', desc: 'TurnDone', tone: 'emerald' },
  205: { code: 205, label: '工具按需挂载请求', desc: 'ToolMountReq', tone: 'blue' },
  206: { code: 206, label: '工具 Schema 下发', desc: 'ToolMountRes', tone: 'blue' },
  207: { code: 207, label: '工具执行申请', desc: 'ToolExecReq', tone: 'amber' },
  208: { code: 208, label: '工具执行结果', desc: 'ToolExecRes', tone: 'emerald' },
  209: { code: 209, label: '人类审批决议', desc: 'ApprovalDecision', tone: 'emerald' },
  301: { code: 301, label: '记忆检索请求', desc: 'MemSearchReq', tone: 'violet' },
  302: { code: 302, label: '记忆检索结果', desc: 'MemSearchRes', tone: 'violet' },
  303: { code: 303, label: '记忆写入请求', desc: 'MemWriteReq', tone: 'violet' },
  304: { code: 304, label: '记忆写入回执', desc: 'MemWriteRes', tone: 'violet' },
  305: { code: 305, label: '记忆分层变更', desc: 'MemTierUpdateReq', tone: 'violet' },
  401: { code: 401, label: '节点状态广播', desc: 'NodeStateBroadcast', tone: 'blue' },
  402: { code: 402, label: '空间成员广播', desc: 'SpaceMemberBroadcast', tone: 'violet' },
  403: { code: 403, label: '对话流式广播', desc: 'TurnStreamBroadcast', tone: 'emerald' },
  404: { code: 404, label: '待审批告警广播', desc: 'ApprovalPendingBroadcast', tone: 'amber' },
  405: { code: 405, label: '指标波动广播', desc: 'MetricDeltaBroadcast', tone: 'blue' },
  406: { code: 406, label: '外部文档变更广播', desc: 'ExtDocBroadcast', tone: 'blue' },
  407: { code: 407, label: '感知与轨迹事件', desc: 'WorldStimulus / 生命轨迹事件', tone: 'violet' },
  900: { code: 900, label: '协议确认', desc: 'Ack', tone: 'emerald' },
  999: { code: 999, label: '协议错误', desc: 'Error', tone: 'rose' },
};

export const STIMULUS_KIND_DICT: Record<number, DictEntry> = {
  0: { code: 0, label: '空间遮挡', desc: '被同伴身体遮挡视线/镜头', tone: 'amber' },
  1: { code: 1, label: '同伴入房', desc: '有同伴走进了当前房间', tone: 'blue' },
  2: { code: 2, label: '邻近动静', desc: '身边同伴发出了明显动作或声响', tone: 'violet' },
  3: { code: 3, label: '老板互动', desc: '受到人类老板轻戳或拖拽', tone: 'emerald' },
  4: { code: 4, label: '环境变化', desc: '通用空间环境刺激', tone: 'slate' },
};

export const ERR_CODE_DICT: Record<number, DictEntry> = {
  1001: { code: 1001, label: '身份令牌无效', desc: 'Bearer Token 缺失或校验失败', tone: 'rose' },
  1002: { code: 1002, label: '协议版本不匹配', desc: '客户端与引擎协议版本 v 不一致', tone: 'rose' },
  1003: { code: 1003, label: '载荷格式错误', desc: 'JSON 字段缺失或数值码越界', tone: 'amber' },
  1004: { code: 1004, label: '元数据版本过期', desc: '节点 meta_version 落后，需热推同步', tone: 'amber' },
  2001: { code: 2001, label: '权限不足', desc: '当前令牌角色或功能位开关不允许该操作', tone: 'rose' },
  2002: { code: 2002, label: 'Token 预算熔断', desc: '空间累计 Token 已达 token_budget_cap 上限', tone: 'amber' },
  2003: { code: 2003, label: '最大轮次熔断', desc: '空间对话轮次已达 max_turns 上限', tone: 'amber' },
  2004: { code: 2004, label: '等待人类审批', desc: '高危工具已挂起，请在审批面板中放行或驳回', tone: 'amber' },
  3001: { code: 3001, label: '节点不存在', desc: '目标 node_id 未注册或已永久离职', tone: 'rose' },
  3002: { code: 3002, label: '节点当前不可用', desc: '目标节点处于离线、配额耗尽或阻塞状态', tone: 'rose' },
  3003: { code: 3003, label: '空间不存在或非成员', desc: '节点未加入目标空间方盒', tone: 'amber' },
  4001: { code: 4001, label: '记忆域越权', desc: '禁止跨节点访问他人的私有记忆', tone: 'rose' },
  4002: { code: 4002, label: '记忆卡片不存在', desc: '指定 card_id 未找到或已被删除', tone: 'slate' },
  4003: { code: 4003, label: '外部文档不存在', desc: '指定 namespace/key 文档尚未初始化', tone: 'slate' },
  5000: { code: 5000, label: '内核内部异常', desc: '控制平面发生未预期错误', tone: 'rose' },
};

export function lookupEntry(dict: Record<number, DictEntry>, code: number, fallbackPrefix = '代码'): DictEntry {
  return (
    dict[code] ?? {
      code,
      label: `${fallbackPrefix} ${code}`,
      desc: `未收录协议数值码 ${code}`,
      tone: 'neutral',
    }
  );
}

export function formatCodeLabel(entry: DictEntry, showRawCode: boolean): string {
  return showRawCode ? `${entry.label} · ${entry.code}` : entry.label;
}

export function formatLifecycleComposite(
  state: number,
  reason: number,
  showRawCode: boolean,
): { text: string; tone: Tone; title: string } {
  const s = lookupEntry(LIFECYCLE_DICT, state, '状态');
  const r = lookupEntry(REASON_DICT, reason, '原因');

  if (state === 1 && reason === 201) {
    return {
      text: showRawCode ? `${r.label} · ${state}:${reason}` : r.label,
      tone: 'rose',
      title: `${s.label} (${state}) / ${r.label} (${reason}) — ${r.desc}`,
    };
  }
  if (state === 4 && reason === 401) {
    return {
      text: showRawCode ? `${s.label} · ${state}:${reason}` : s.label,
      tone: 'amber',
      title: `${s.label} (${state}) / ${r.label} (${reason}) — ${r.desc}`,
    };
  }
  if (reason !== 0) {
    return {
      text: showRawCode ? `${s.label} · ${state}:${reason}` : `${s.label} (${r.label})`,
      tone: s.tone,
      title: `${s.label} (${state}) / ${r.label} (${reason}) — ${r.desc}`,
    };
  }
  return {
    text: showRawCode ? `${s.label} · ${state}` : s.label,
    tone: s.tone,
    title: `${s.label} (${state}) — ${s.desc}`,
  };
}

export type NodeArchetype = 'deepseek' | 'gpt' | 'claude' | 'codex' | 'gemini' | 'generic';

export interface NodeDisplayProfile {
  displayName: string;
  shortName: string;
  roleCode: string;
  subtitle: string;
  avatarText: string;
  accentColor: string;
  archetype: NodeArchetype;
}

export function getNodeDisplayProfile(nodeId: string, essence?: string): NodeDisplayProfile {
  const lower = nodeId.toLowerCase();
  if (lower.includes('deepseek')) {
    return {
      displayName: 'DeepSeek 架构官',
      shortName: 'DeepSeek',
      roleCode: 'SYS-ARCH',
      subtitle: essence || '深度推理与系统边界建模',
      avatarText: 'DS',
      accentColor: '#22D3EE',
      archetype: 'deepseek',
    };
  }
  if (lower.includes('gpt') || lower.includes('codex')) {
    return {
      displayName: 'GPT / Codex 工程师',
      shortName: 'GPT · Codex',
      roleCode: 'GPT-CODEX',
      subtitle: essence || 'OpenAI 统筹与本地工程构建执行',
      avatarText: 'GP',
      accentColor: '#34D399',
      archetype: 'gpt',
    };
  }
  if (lower.includes('claude')) {
    return {
      displayName: 'Claude 审计节点',
      shortName: 'Claude',
      roleCode: 'SEC-AUDIT',
      subtitle: essence || '安全边界核验与质量审计',
      avatarText: 'CL',
      accentColor: '#A78BFA',
      archetype: 'claude',
    };
  }
  if (lower.includes('gemini')) {
    return {
      displayName: 'Gemini 研究节点',
      shortName: 'Gemini',
      roleCode: 'RES-LAB',
      subtitle: essence || '长上下文检索与技术综合',
      avatarText: 'GM',
      accentColor: '#38BDF8',
      archetype: 'gemini',
    };
  }
  const clean = nodeId.replace(/^n_/, '').slice(0, 2).toUpperCase() || 'AG';
  return {
    displayName: nodeId,
    shortName: nodeId.replace(/^n_/, ''),
    roleCode: 'COMPUTE',
    subtitle: essence || '独立算力节点',
    avatarText: clean,
    accentColor: '#64748B',
    archetype: 'generic',
  };
}
