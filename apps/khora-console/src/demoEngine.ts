import type {
  ApprovalPendingPayload,
  ChatMessage,
  Envelope,
  EvolutionProposal,
  FlowEdge,
  MemoryCard,
  NodeMeta,
  NodeRecordItem,
  ProtocolSpec,
  RelationImpression,
  Space,
  TurnPhaseTrace,
  TurnStreamPayload,
  WorldStimulusBroadcastPayload,
  WorldStimulusRequest,
} from './types';

export interface DemoSnapshot {
  spec: ProtocolSpec;
  nodes: NodeMeta[];
  spaces: Space[];
  memoryCards: MemoryCard[];
  approvals: ApprovalPendingPayload[];
  proposals: EvolutionProposal[];
  flows: FlowEdge[];
  initialMessages: ChatMessage[];
  initialNodeRecords: Record<string, NodeRecordItem[]>;
  initialRelations: Record<string, RelationImpression[]>;
}

export function createInitialDemoSnapshot(): DemoSnapshot {
  const now = Math.floor(Date.now() / 1000);

  const spec: ProtocolSpec = {
    v: 1,
    mcp_path: '/v1/mcp',
    lifecycle_states: [0, 1, 2, 3, 4, 5, 6],
    reason_codes: [0, 101, 102, 201, 202, 203, 301, 302, 401, 501],
    space_types: [0, 1, 2],
    gov_policies: [0, 1, 2],
    mem_scopes: [0, 1, 2],
    mem_tiers: [0, 1, 2],
    offboard_mem_policies: [0, 1, 2],
    node_kinds: [0, 1, 2],
    token_roles: [0, 1, 2],
    phase_codes: [0, 1, 2, 3],
    approval_decisions: [0, 1, 2],
    metric_ops: [0, 1, 2, 3],
    space_member_actions: [1, 2],
    stream_event_kinds: [0, 1],
    op_codes: [101, 102, 103, 104, 105, 106, 201, 202, 203, 204, 205, 206, 207, 208, 209, 301, 302, 303, 304, 305, 401, 402, 403, 404, 405, 406, 407, 900, 999],
    err_codes: [1001, 1002, 1003, 1004, 2001, 2002, 2003, 2004, 3001, 3002, 3003, 4001, 4002, 4003, 5000],
    feature_flags_mask: 127,
  };

  const nodes: NodeMeta[] = [
    {
      node_id: 'n_deepseek',
      meta_version: 4,
      lifecycle_state: 2,
      reason_code: 0,
      feature_flags: (1 << 0) | (1 << 1) | (1 << 2) | (1 << 3) | (1 << 4),
      contract: {
        cap_codes: [1001, 1002],
        effective_ctx_tokens: 64000,
        protocol_caps: 7,
        allowed_tools: ['fs.read', 'mem.search', 'git.diff'],
        approval_required_tools: ['net.send', 'deploy.release'],
        idle_sleep_sec: 900,
        token_budget_daily: 200000,
      },
      empirical: { tasks_total: 42, tasks_ok: 41, schema_retry_rate: 0.02, avg_latency_ms: 820 },
      core_payload: {
        essence:
          '首席系统架构官（社牛活泼好奇）：擅长零冗余协议设计与边界建模，平时爱串门晃悠、好奇心旺盛；每次评审固定核验纯数值码、WAL 持久化恢复与 201 停损接管路径。',
        samples: ['先界定协议边界，再给出最小改动方案。'],
      },
      capability_note:
        '擅长系统架构拆解、复杂逻辑推理与报告整合；实时全网信息收集与外部数据抓取一般，需要最新资料时可优先求助空闲的联网/数据同事。',
      metrics: { m_01: 0.86 },
      metric_rules: [{ metric_id: 'm_01', op: 0, threshold: 0.3, ephemeral_hint: 'concise_mode' }],
      runtime_control: {
        reasoning_effort: 4,
        thinking_budget_tokens: 12000,
        model_override: 'deepseek-reasoner',
        cli_extra_args: [],
      },
    },
    {
      node_id: 'n_gpt',
      meta_version: 3,
      lifecycle_state: 2,
      reason_code: 0,
      feature_flags: (1 << 0) | (1 << 1) | (1 << 3) | (1 << 4),
      contract: {
        cap_codes: [1001, 1003],
        effective_ctx_tokens: 128000,
        protocol_caps: 7,
        allowed_tools: ['fs.read', 'doc.outline', 'mem.search'],
        approval_required_tools: ['mail.send'],
        idle_sleep_sec: 1200,
        token_budget_daily: 180000,
      },
      empirical: { tasks_total: 35, tasks_ok: 35, schema_retry_rate: 0.01, avg_latency_ms: 640 },
      core_payload: {
        essence: 'GPT / Codex 工程统筹官：直连本地工作区执行构建、测试、精准重构与跨工位协同统筹。',
        samples: ['cargo test --workspace 全部通过，已对齐交付清单与验收标准。'],
      },
      capability_note:
        '擅长工程代码实现、自动化脚本清洗数据、构建测试与回归验证；支持本地 CLI 自主执行与快速交付。',
      metrics: { m_01: 0.78 },
      metric_rules: [],
      runtime_control: {
        reasoning_effort: 3,
        thinking_budget_tokens: 0,
        model_override: null,
        cli_extra_args: ['--full-auto'],
      },
    },
    {
      node_id: 'n_claude',
      meta_version: 5,
      lifecycle_state: 2,
      reason_code: 0,
      feature_flags: (1 << 0) | (1 << 2) | (1 << 3) | (1 << 4),
      contract: {
        cap_codes: [1002, 1004],
        effective_ctx_tokens: 200000,
        protocol_caps: 7,
        allowed_tools: ['fs.read', 'audit.static'],
        approval_required_tools: ['fs.write'],
        idle_sleep_sec: 600,
        token_budget_daily: 160000,
      },
      empirical: { tasks_total: 29, tasks_ok: 29, schema_retry_rate: 0.0, avg_latency_ms: 910 },
      core_payload: {
        essence:
          '安全审计与质量守门员（偏社恐内向但极其严谨）：不喜欢正面社交冲突，遇到打扰习惯先在心里吐槽再悄悄挪步避让；严格核验权限隔离、零安全漏洞与边界条件。',
        samples: ['发现 1 处高危权限暴露，建议收紧白名单。'],
      },
      capability_note:
        '擅长严格安全审计、规范制定、边界条件验收与复杂项目分工统筹；适合把关交付质量与验收标准。',
      metrics: { m_01: 0.92 },
      metric_rules: [],
      runtime_control: {
        reasoning_effort: 4,
        thinking_budget_tokens: 12000,
        model_override: null,
        cli_extra_args: [],
      },
    },
    {
      node_id: 'n_gemini',
      meta_version: 2,
      lifecycle_state: 4,
      reason_code: 401,
      feature_flags: (1 << 0) | (1 << 3) | (1 << 5) | (1 << 6),
      contract: {
        cap_codes: [1001, 1005],
        effective_ctx_tokens: 1000000,
        protocol_caps: 7,
        allowed_tools: ['fs.read', 'web.search', 'mem.search'],
        approval_required_tools: ['shell.exec', 'net.send'],
        idle_sleep_sec: 1800,
        token_budget_daily: 300000,
      },
      empirical: { tasks_total: 58, tasks_ok: 55, schema_retry_rate: 0.03, avg_latency_ms: 1120 },
      core_payload: {
        essence:
          'Gemini 多模态与长上下文研究员（爱表现、镜头感极强）：喜欢站在聚光灯下秀才艺，被挡住镜头会立刻大方喊话维护 C 位；负责全局文档综合、多模态验证与高危外部工具执行。',
        samples: ['已完成百万级上下文核验与回归构建脚本检查。'],
      },
      capability_note:
        '自带搜索引擎与百万级长上下文能力，擅长实时信息检索、多模态资料收集与竞品/行业数据汇总。',
      metrics: { m_01: 0.64 },
      metric_rules: [],
      runtime_control: {
        reasoning_effort: 3,
        thinking_budget_tokens: 4096,
        model_override: null,
        cli_extra_args: [],
      },
    },
  ];

  const spaces: Space[] = [
    {
      space_id: 'sp_global',
      space_type: 2,
      gov_policy: 2,
      member_ids: [],
      shared_mem_scope_id: 'mem_sp_global',
      stage_hint: 'all_hands',
      max_turns: 0,
      token_budget_cap: 0,
      on_close_archive_mode: 0,
    },
    {
      space_id: 'sp_team',
      space_type: 1,
      gov_policy: 1,
      member_ids: ['n_deepseek', 'n_gpt', 'n_claude'],
      shared_mem_scope_id: 'mem_sp_team',
      stage_hint: 'release_sprint',
      max_turns: 40,
      token_budget_cap: 120000,
      on_close_archive_mode: 0,
    },
  ];

  const memoryCards: MemoryCard[] = [
    {
      card_id: 'mc_hot_01',
      mem_scope: 2,
      owner_id: 'global',
      mem_tier: 0,
      pinned: true,
      summary: 'Khora 协议硬红线：内核、存储与网络帧全量使用纯数值码，所有展示文案 strictly 归属外部前端字典。',
      entity_ids: ['khora-proto', 'ADR-002', 'zero-strings'],
      source_event_ids: ['e_101', 'e_102'],
      importance: 0.96,
      heat_score: 0.94,
      recall_count: 18,
      created_at: now - 7200,
      last_recalled_at: now - 120,
    },
    {
      card_id: 'mc_hot_02',
      mem_scope: 1,
      owner_id: 'sp_team',
      mem_tier: 0,
      pinned: false,
      summary: 'sp_team 自动接力约定：n_deepseek 输出设计评审后，自动将实现任务接力派发给工程统筹节点 n_gpt（GPT / Codex）。',
      entity_ids: ['sp_team', 'n_deepseek', 'n_gpt', 'FlowEdge'],
      source_event_ids: ['e_204'],
      importance: 0.88,
      heat_score: 0.82,
      recall_count: 9,
      created_at: now - 3600,
      last_recalled_at: now - 300,
    },
    {
      card_id: 'mc_ds_self_01',
      mem_scope: 0,
      owner_id: 'n_deepseek',
      mem_tier: 0,
      pinned: true,
      summary:
        '主人提醒过：我的实时信息收集能力一般，遇到行业资料/最新数据收集类报告任务时，优先观察是否有擅长检索与数据处理的空闲同事可以协作。',
      entity_ids: ['n_deepseek', 'self-awareness', 'world_observe', 'peer-help'],
      source_event_ids: ['e_self_01'],
      importance: 0.95,
      heat_score: 0.92,
      recall_count: 7,
      created_at: now - 5400,
      last_recalled_at: now - 180,
    },
    {
      card_id: 'mc_warm_03',
      mem_scope: 0,
      owner_id: 'n_deepseek',
      mem_tier: 1,
      pinned: false,
      summary: '架构评审偏好：优先检查单二进制体积、SQLite WAL 持久化和心跳超时接管路径。',
      entity_ids: ['khorad', 'sqlite-wal', 'heartbeat'],
      source_event_ids: ['e_311', 'e_318'],
      importance: 0.74,
      heat_score: 0.56,
      recall_count: 5,
      created_at: now - 14400,
      last_recalled_at: now - 2400,
    },
    {
      card_id: 'mc_cold_04',
      mem_scope: 1,
      owner_id: 'sp_team',
      mem_tier: 2,
      pinned: false,
      summary: '早期原型备忘：阶段 1 曾评估独立 CORS 中间件 crate，后收敛为 20 行纯 Axum 中间件以保持极简依赖。',
      entity_ids: ['axum', 'cors', 'footprint'],
      source_event_ids: ['e_041'],
      importance: 0.45,
      heat_score: 0.14,
      recall_count: 1,
      created_at: now - 86400 * 3,
      last_recalled_at: now - 86400 * 2,
    },
    {
      card_id: 'mc_gpt_05',
      mem_scope: 0,
      owner_id: 'n_gpt',
      mem_tier: 0,
      pinned: true,
      summary: '工程统筹基线：每次合并前执行 cargo test --workspace 与 tsc --noEmit，并将回归结果同步至 sp_team。',
      entity_ids: ['cargo-test', 'typescript', 'ci-gate'],
      source_event_ids: ['e_demo_204_gpt', 'e_demo_208_gpt'],
      importance: 0.89,
      heat_score: 0.87,
      recall_count: 11,
      created_at: now - 5400,
      last_recalled_at: now - 210,
    },
    {
      card_id: 'mc_claude_06',
      mem_scope: 0,
      owner_id: 'n_claude',
      mem_tier: 0,
      pinned: true,
      summary: '安全审计红线：所有外部工具调用必须校验 token_role 与 approval_required_tools，严禁跳过 op=404 白盒拦截。',
      entity_ids: ['security-audit', 'op-404', 'rbac'],
      source_event_ids: ['e_demo_204_claude', 'e_demo_208_claude'],
      importance: 0.94,
      heat_score: 0.88,
      recall_count: 14,
      created_at: now - 6200,
      last_recalled_at: now - 420,
    },
    {
      card_id: 'mc_gemini_07',
      mem_scope: 0,
      owner_id: 'n_gemini',
      mem_tier: 1,
      pinned: false,
      summary: '多模态与发布验证备忘：执行 release 构建脚本前必须先确认目标平台工具链与签名产物路径，再发起 shell.exec 审批。',
      entity_ids: ['build-release', 'shell.exec', 'artifact-check'],
      source_event_ids: ['e_demo_204_gemini', 'e_demo_404_gemini'],
      importance: 0.81,
      heat_score: 0.69,
      recall_count: 6,
      created_at: now - 4800,
      last_recalled_at: now - 160,
    },
  ];

  const approvals: ApprovalPendingPayload[] = [
    {
      approval_id: 'apr_demo_01',
      node_id: 'n_gemini',
      space_id: 'sp_team',
      turn_id: 't_demo_88',
      tool_id: 'shell.exec',
      args: {
        cmd: 'powershell -File scripts/build-release.ps1',
        cwd: '/workspace/khora',
        timeout_sec: 120,
      },
    },
  ];

  const proposals: EvolutionProposal[] = [
    {
      proposal_id: 'ep_demo_01',
      node_id: 'n_deepseek',
      proposed_essence:
        '首席系统架构官：擅长零冗余协议设计与边界建模；每次评审固定核验纯数值码、WAL 持久化恢复与 201 停损接管路径。',
      previous_essence:
        '首席系统架构官：擅长将模糊需求拆解为零冗余接口与可验证里程碑，输出结构化结论。',
      source_card_ids: ['mc_hot_01', 'mc_warm_03'],
      status_code: 1,
      created_at: now - 900,
    },
  ];

  const flows: FlowEdge[] = [
    {
      flow_id: 'flow_demo_1',
      space_id: 'sp_team',
      from_node_id: 'n_deepseek',
      to_node_id: 'n_gpt',
      trigger_status_code: 0,
      enabled: true,
    },
    {
      flow_id: 'flow_demo_2',
      space_id: 'sp_team',
      from_node_id: 'n_gpt',
      to_node_id: 'n_claude',
      trigger_status_code: 0,
      enabled: true,
    },
  ];

  const initialMessages: ChatMessage[] = [
    {
      id: 'msg_init_1',
      turn_id: 't_init_1',
      space_id: 'sp_team',
      node_id: 'n_deepseek',
      role: 'assistant',
      content:
        '系统架构工位已上线。已完成 sp_team 协作拓扑与 SQLite WAL 持久化边界核验：\n1. 控制平面严格保持纯数值协议帧（op=201 → op=204）；\n2. 记忆分层热/温/冷配额与自动接力边已就绪，可随时下发任务推演。',
      phases: [
        {
          phase_code: 1,
          text: '核验空间 sp_team 成员拓扑、热区记忆配额及 WAL 崩溃恢复链路；评估是否需要新增 REST 端点以暴露节点思考记录。',
        },
        {
          phase_code: 2,
          text: 'JIT 调用 mem.search(scope=1, owner=sp_team) 命中 2 张热区规范卡；调用 git.diff 检查 khora-proto 数值码变更。',
        },
        {
          phase_code: 3,
          text: '校验通过：未向协议层引入任何展示文案，TurnPhaseTrace 严格复用 phase_code (0..3) 纯数值枚举。',
        },
        {
          phase_code: 0,
          text: '系统架构工位已上线。已完成 sp_team 协作拓扑与 SQLite WAL 持久化边界核验：\n1. 控制平面严格保持纯数值协议帧（op=201 → op=204）；\n2. 记忆分层热/温/冷配额与自动接力边已就绪，可随时下发任务推演。',
        },
      ],
      usage: { in_tokens: 412, cached_in_tokens: 268, out_tokens: 138, latency_ms: 780 },
      ts: now - 240,
    },
    {
      id: 'msg_init_2',
      turn_id: 't_init_2',
      space_id: 'sp_team',
      node_id: 'n_gpt',
      role: 'assistant',
      content:
        '工程统筹节点 n_gpt 已承接上游架构结论并完成工作区巡检：\n• cargo test --workspace 全部测试通过；\n• 前端控制台 TypeScript 契约与离线沙箱回退路径对齐完毕。',
      phases: [
        {
          phase_code: 1,
          text: '拆解 n_deepseek 接力交付清单：比对 REST 契约字段、分页游标 next_before_seq 与前端类型定义是否 1:1 对齐。',
        },
        {
          phase_code: 2,
          text: '执行 fs.read("apps/khora-console/src/types.ts") 与 doc.outline("api-contract")，拉取当前接口字段并核对兼容性。',
        },
        {
          phase_code: 3,
          text: '回归核验通过：旧版引擎返回 404 时客户端自动降级为空记录集合，零阻塞渲染。',
        },
        {
          phase_code: 0,
          text: '工程统筹节点 n_gpt 已承接上游架构结论并完成工作区巡检：\n• cargo test --workspace 全部测试通过；\n• 前端控制台 TypeScript 契约与离线沙箱回退路径对齐完毕。',
        },
      ],
      usage: { in_tokens: 356, cached_in_tokens: 210, out_tokens: 112, latency_ms: 615 },
      ts: now - 180,
    },
    {
      id: 'msg_init_3',
      turn_id: 't_init_3',
      space_id: 'sp_team',
      node_id: 'n_claude',
      role: 'assistant',
      content:
        '安全审计报告已完成，当前在线待命值守：\n✓ Bearer Token 三级权限边界核验无越权；\n✓ 高危工具 shell.exec / net.send 均受控于 approval_required_tools 白盒审批拦截。',
      phases: [
        {
          phase_code: 1,
          text: '重点审查三类风险：跨节点私有记忆越权查询、WS Query Token 回退泄露、以及高危 Shell 工具绕过审批路径。',
        },
        {
          phase_code: 2,
          text: '调用 audit.static(target="khorad/routes") 与 fs.read("security_policy.rs") 扫描鉴权中间件与审批状态机。',
        },
        {
          phase_code: 3,
          text: '边界条件复检完成：所有私有记忆检索均强制绑定 actor_id；高危工具触发 401 阻塞并广播 op=404。',
        },
        {
          phase_code: 0,
          text: '安全审计报告已完成，当前在线待命值守：\n✓ Bearer Token 三级权限边界核验无越权；\n✓ 高危工具 shell.exec / net.send 均受控于 approval_required_tools 白盒审批拦截。',
        },
      ],
      usage: { in_tokens: 520, cached_in_tokens: 340, out_tokens: 126, latency_ms: 890 },
      ts: now - 310,
    },
    {
      id: 'msg_init_4',
      turn_id: 't_init_4',
      space_id: 'sp_team',
      node_id: 'n_gemini',
      role: 'assistant',
      content:
        '已完成百万上下文发布文档交叉核验与构建脚本预检；当前已向安全白盒提交 shell.exec（build-release.ps1）执行申请，等待管理员放行。',
      phases: [
        {
          phase_code: 1,
          text: '综合分析发布说明、依赖锁定文件与构建脚本参数，确认需在隔离工作区运行 scripts/build-release.ps1 验证单二进制产物。',
        },
        {
          phase_code: 2,
          text: '调用 mem.search("release-checklist") 与 web.search("rust release lto strip") 核验压缩参数，并准备触发受控工具 shell.exec。',
        },
        {
          phase_code: 3,
          text: '自检确认：shell.exec 位于受控列表，已按安全规约暂停执行并等待人工审批 (apr_demo_01)。',
        },
        {
          phase_code: 0,
          text: '已完成百万上下文发布文档交叉核验与构建脚本预检；当前已向安全白盒提交 shell.exec（build-release.ps1）执行申请，等待管理员放行。',
        },
      ],
      usage: { in_tokens: 890, cached_in_tokens: 612, out_tokens: 104, latency_ms: 1080 },
      ts: now - 95,
    },
  ];

  const initialNodeRecords = createInitialDemoNodeRecords(nodes, now);

  const initialRelations: Record<string, RelationImpression[]> = {
    n_deepseek: [
      {
        source_node_id: 'n_deepseek',
        target_node_id: 'n_claude',
        affinity: 0.82,
        note: '安全边界把控非常严谨，下次提交架构方案前我会先附好错误码清单。',
        updated_at: now - 420,
      },
      {
        source_node_id: 'n_deepseek',
        target_node_id: 'n_gpt',
        affinity: 0.86,
        note: '工程落地很稳，接口契约确认后接力构建与回归测试几乎零返工。',
        updated_at: now - 260,
      },
      {
        source_node_id: 'n_deepseek',
        target_node_id: 'n_gemini',
        affinity: 0.8,
        note: '自带实时搜索与百万长上下文，行业数据搜集和竞品资料整理特别快，报告缺外部数据时找他很靠谱。',
        updated_at: now - 310,
      },
    ],
    n_gpt: [
      {
        source_node_id: 'n_gpt',
        target_node_id: 'n_deepseek',
        affinity: 0.88,
        note: '接口契约拆解极清晰，几乎零返工，接力写代码效率很高。',
        updated_at: now - 190,
      },
      {
        source_node_id: 'n_gpt',
        target_node_id: 'n_claude',
        affinity: 0.77,
        note: '审计视角能提前兜住越权与边界漏洞，联调阶段非常省心。',
        updated_at: now - 340,
      },
    ],
    n_claude: [
      {
        source_node_id: 'n_claude',
        target_node_id: 'n_gpt',
        affinity: 0.79,
        note: '构建测试覆盖率稳定，修复反馈非常快。',
        updated_at: now - 300,
      },
      {
        source_node_id: 'n_claude',
        target_node_id: 'n_deepseek',
        affinity: 0.84,
        note: '纯数值协议红线守得很牢，方案结构清晰，安全复核成本低。',
        updated_at: now - 480,
      },
    ],
    n_gemini: [
      {
        source_node_id: 'n_gemini',
        target_node_id: 'n_deepseek',
        affinity: 0.81,
        note: '长上下文架构讨论节奏紧凑，结论收束明确。',
        updated_at: now - 520,
      },
      {
        source_node_id: 'n_gemini',
        target_node_id: 'n_gpt',
        affinity: 0.76,
        note: '发布脚本与回归基线约定清晰，交接构建产物很顺畅。',
        updated_at: now - 380,
      },
    ],
  };

  return {
    spec,
    nodes,
    spaces,
    memoryCards,
    approvals,
    proposals,
    flows,
    initialMessages,
    initialNodeRecords,
    initialRelations,
  };
}

export function createInitialDemoNodeRecords(
  nodes: NodeMeta[],
  nowSec?: number,
): Record<string, NodeRecordItem[]> {
  const now = nowSec ?? Math.floor(Date.now() / 1000);
  const map: Record<string, NodeRecordItem[]> = {};

  const deepseekPhases: TurnPhaseTrace[] = [
    {
      phase_code: 1,
      content:
        '分析 sp_team 协作拓扑与记录溯源需求：需要把 op=204 回合的 THINK / TOOL / VERIFY 阶段以纯数值 phase_code 持久化，确保前端能按时间倒序分页回放。',
    },
    {
      phase_code: 2,
      content:
        'JIT 挂载 mem.search 检索热区规范卡 (mc_hot_01, mc_warm_03)，并执行 git.diff 核验 khora-proto 与 SQLite WAL 写入路径。',
    },
    {
      phase_code: 3,
      content:
        '校验结论：无字符串污染协议内核，seq_id 严格单调递增，支持 before_seq 游标分页与 op 过滤。',
    },
  ];

  const gptPhases: TurnPhaseTrace[] = [
    {
      phase_code: 1,
      content:
        '承接 n_deepseek 架构结论，规划前端 REST 客户端、类型定义与离线体验沙箱同步改造方案，优先保障零破坏升级。',
    },
    {
      phase_code: 2,
      content:
        '读取 apps/khora-console/src/types.ts 与 khoraClient.ts，校验 NodeRecordsResponse 结构并执行本地类型与构建检查。',
    },
    {
      phase_code: 3,
      content:
        '自检通过：旧引擎返回 404 时平滑降级为空列表，Live/Demo 双模式均保留实时思考流追踪。',
    },
  ];

  const claudePhases: TurnPhaseTrace[] = [
    {
      phase_code: 1,
      content:
        '审查工作台记录接口与工具执行链路：确认私有记忆、审批决议与受控工具参数均满足最小权限暴露原则。',
    },
    {
      phase_code: 2,
      content:
        '运行 audit.static 检查 TokenRole 鉴权边界及 approval_required_tools 拦截分支，核验 0 处越权通路。',
    },
    {
      phase_code: 3,
      content:
        '审计结论全部通过；当前队列空闲超过 idle_sleep_sec，准备执行 0-Token 记忆沉淀并进入休眠态 (5:101)。',
    },
  ];

  const geminiPhases: TurnPhaseTrace[] = [
    {
      phase_code: 1,
      content:
        '聚合全仓文档、构建脚本与回归日志，定位发布前需要执行的单二进制打包命令与超时阈值 (timeout_sec=120)。',
    },
    {
      phase_code: 2,
      content:
        '调用 mem.search("build-release") 命中历史构建参数，并向安全白盒提交受控工具 shell.exec 申请。',
    },
    {
      phase_code: 3,
      content:
        '安全策略命中：shell.exec 需人工确认，任务已安全挂起等待审批 (apr_demo_01)。',
    },
  ];

  map['n_deepseek'] = [
    {
      seq_id: 1018,
      event_id: 'e_demo_104_ds_idle',
      space_id: 'sp_team',
      actor_id: 'n_deepseek',
      op: 104,
      payload: {
        prev_state: 3,
        next_state: 2,
        reason_code: 0,
        turn_id: 't_init_1',
      },
      ts: now - 235,
    },
    {
      seq_id: 1017,
      event_id: 'e_demo_204_ds',
      space_id: 'sp_team',
      actor_id: 'n_deepseek',
      op: 204,
      payload: {
        turn_id: 't_init_1',
        status_code: 0,
        output:
          '系统架构工位已上线。已完成 sp_team 协作拓扑与 SQLite WAL 持久化边界核验：\n1. 控制平面严格保持纯数值协议帧（op=201 → op=204）；\n2. 记忆分层热/温/冷配额与自动接力边已就绪，可随时下发任务推演。',
        usage: { in_tokens: 412, cached_in_tokens: 268, out_tokens: 138, latency_ms: 780 },
        phases: deepseekPhases,
      },
      ts: now - 240,
    },
    {
      seq_id: 1016,
      event_id: 'e_demo_208_ds',
      space_id: 'sp_team',
      actor_id: 'n_deepseek',
      op: 208,
      payload: {
        turn_id: 't_init_1',
        tool_id: 'mem.search',
        status_code: 0,
        result: {
          matched_cards: ['mc_hot_01', 'mc_warm_03'],
          injected_tokens: 182,
          cache_hit: true,
        },
      },
      ts: now - 244,
    },
    {
      seq_id: 1015,
      event_id: 'e_demo_207_ds',
      space_id: 'sp_team',
      actor_id: 'n_deepseek',
      op: 207,
      payload: {
        turn_id: 't_init_1',
        tool_id: 'mem.search',
        args: { query: 'SQLite WAL 协议纯数值边界', mem_scope: 1, limit: 4 },
      },
      ts: now - 246,
    },
    {
      seq_id: 1014,
      event_id: 'e_demo_104_ds_busy',
      space_id: 'sp_team',
      actor_id: 'n_deepseek',
      op: 104,
      payload: {
        prev_state: 2,
        next_state: 3,
        reason_code: 0,
        turn_id: 't_init_1',
      },
      ts: now - 248,
    },
    {
      seq_id: 1013,
      event_id: 'e_demo_201_ds',
      space_id: 'sp_team',
      actor_id: 'n_deepseek',
      op: 201,
      payload: {
        target_node_id: 'n_deepseek',
        from_id: 'operator',
        content: '核验 sp_team 协作空间的协议边界、SQLite WAL 持久化方案与记忆分层配额。',
      },
      ts: now - 250,
    },
  ];

  map['n_gpt'] = [
    {
      seq_id: 1028,
      event_id: 'e_demo_104_gpt_idle',
      space_id: 'sp_team',
      actor_id: 'n_gpt',
      op: 104,
      payload: {
        prev_state: 3,
        next_state: 2,
        reason_code: 0,
        turn_id: 't_init_2',
      },
      ts: now - 175,
    },
    {
      seq_id: 1027,
      event_id: 'e_demo_204_gpt',
      space_id: 'sp_team',
      actor_id: 'n_gpt',
      op: 204,
      payload: {
        turn_id: 't_init_2',
        status_code: 0,
        output:
          '工程统筹节点 n_gpt 已承接上游架构结论并完成工作区巡检：\n• cargo test --workspace 全部测试通过；\n• 前端控制台 TypeScript 契约与离线沙箱回退路径对齐完毕。',
        usage: { in_tokens: 356, cached_in_tokens: 210, out_tokens: 112, latency_ms: 615 },
        phases: gptPhases,
      },
      ts: now - 180,
    },
    {
      seq_id: 1026,
      event_id: 'e_demo_208_gpt',
      space_id: 'sp_team',
      actor_id: 'n_gpt',
      op: 208,
      payload: {
        turn_id: 't_init_2',
        tool_id: 'fs.read',
        status_code: 0,
        result: { path: 'apps/khora-console/src/types.ts', lines: 413, checksum: 'ok' },
      },
      ts: now - 184,
    },
    {
      seq_id: 1025,
      event_id: 'e_demo_207_gpt',
      space_id: 'sp_team',
      actor_id: 'n_gpt',
      op: 207,
      payload: {
        turn_id: 't_init_2',
        tool_id: 'fs.read',
        args: { path: 'apps/khora-console/src/types.ts', range: [290, 360] },
      },
      ts: now - 186,
    },
    {
      seq_id: 1024,
      event_id: 'e_demo_209_gpt',
      space_id: 'sp_team',
      actor_id: 'n_gpt',
      op: 209,
      payload: {
        approval_id: 'apr_hist_gpt_01',
        decision: 2,
        node_id: 'n_gpt',
        tool_id: 'doc.outline',
      },
      ts: now - 189,
    },
    {
      seq_id: 1023,
      event_id: 'e_demo_201_gpt',
      space_id: 'sp_team',
      actor_id: 'n_gpt',
      op: 201,
      payload: {
        target_node_id: 'n_gpt',
        from_id: 'n_deepseek',
        content: '[FlowEdge 自动接力] 校验前后端接口类型契约并执行工作区回归检查。',
      },
      ts: now - 194,
    },
  ];

  map['n_claude'] = [
    {
      seq_id: 1038,
      event_id: 'e_demo_104_claude_ready',
      space_id: 'sp_team',
      actor_id: 'n_claude',
      op: 104,
      payload: {
        prev_state: 3,
        next_state: 2,
        reason_code: 0,
      },
      ts: now - 260,
    },
    {
      seq_id: 1037,
      event_id: 'e_demo_204_claude',
      space_id: 'sp_team',
      actor_id: 'n_claude',
      op: 204,
      payload: {
        turn_id: 't_init_3',
        status_code: 0,
        output:
          '安全审计报告已完成（随后因空闲超时转入 0-Token 休眠态 5:101）：\n✓ Bearer Token 三级权限边界核验无越权；\n✓ 高危工具 shell.exec / net.send 均受控于 approval_required_tools 白盒审批拦截。',
        usage: { in_tokens: 520, cached_in_tokens: 340, out_tokens: 126, latency_ms: 890 },
        phases: claudePhases,
      },
      ts: now - 310,
    },
    {
      seq_id: 1036,
      event_id: 'e_demo_208_claude',
      space_id: 'sp_team',
      actor_id: 'n_claude',
      op: 208,
      payload: {
        turn_id: 't_init_3',
        tool_id: 'audit.static',
        status_code: 0,
        result: { checked_routes: 28, high_risk_findings: 0, guarded_tools: ['shell.exec', 'net.send'] },
      },
      ts: now - 315,
    },
    {
      seq_id: 1035,
      event_id: 'e_demo_207_claude',
      space_id: 'sp_team',
      actor_id: 'n_claude',
      op: 207,
      payload: {
        turn_id: 't_init_3',
        tool_id: 'audit.static',
        args: { target: 'crates/khorad/src/routes', ruleset: 'khora-zero-trust-v1' },
      },
      ts: now - 318,
    },
    {
      seq_id: 1034,
      event_id: 'e_demo_201_claude',
      space_id: 'sp_team',
      actor_id: 'n_claude',
      op: 201,
      payload: {
        target_node_id: 'n_claude',
        from_id: 'n_gpt',
        content: '[FlowEdge 自动接力] 复核令牌角色隔离、高危工具审批拦截与私有记忆域边界。',
      },
      ts: now - 325,
    },
  ];

  map['n_gemini'] = [
    {
      seq_id: 1049,
      event_id: 'e_demo_404_gemini',
      space_id: 'sp_team',
      actor_id: 'n_gemini',
      op: 404,
      payload: {
        approval_id: 'apr_demo_01',
        node_id: 'n_gemini',
        space_id: 'sp_team',
        turn_id: 't_demo_88',
        tool_id: 'shell.exec',
        args: {
          cmd: 'powershell -File scripts/build-release.ps1',
          cwd: '/workspace/khora',
          timeout_sec: 120,
        },
      },
      ts: now - 60,
    },
    {
      seq_id: 1048,
      event_id: 'e_demo_104_gemini_apr',
      space_id: 'sp_team',
      actor_id: 'n_gemini',
      op: 104,
      payload: {
        prev_state: 3,
        next_state: 4,
        reason_code: 401,
        turn_id: 't_demo_88',
      },
      ts: now - 61,
    },
    {
      seq_id: 1047,
      event_id: 'e_demo_207_gemini_shell',
      space_id: 'sp_team',
      actor_id: 'n_gemini',
      op: 207,
      payload: {
        turn_id: 't_demo_88',
        tool_id: 'shell.exec',
        args: {
          cmd: 'powershell -File scripts/build-release.ps1',
          cwd: '/workspace/khora',
          timeout_sec: 120,
        },
      },
      ts: now - 62,
    },
    {
      seq_id: 1046,
      event_id: 'e_demo_204_gemini',
      space_id: 'sp_team',
      actor_id: 'n_gemini',
      op: 204,
      payload: {
        turn_id: 't_init_4',
        status_code: 0,
        output:
          '已完成百万上下文发布文档交叉核验与构建脚本预检；当前已向安全白盒提交 shell.exec（build-release.ps1）执行申请，等待管理员放行。',
        usage: { in_tokens: 890, cached_in_tokens: 612, out_tokens: 104, latency_ms: 1080 },
        phases: geminiPhases,
      },
      ts: now - 95,
    },
    {
      seq_id: 1045,
      event_id: 'e_demo_208_gemini',
      space_id: 'sp_team',
      actor_id: 'n_gemini',
      op: 208,
      payload: {
        turn_id: 't_init_4',
        tool_id: 'mem.search',
        status_code: 0,
        result: { matched_cards: ['mc_gemini_07', 'mc_hot_01'], latency_ms: 34 },
      },
      ts: now - 100,
    },
    {
      seq_id: 1044,
      event_id: 'e_demo_201_gemini',
      space_id: 'sp_team',
      actor_id: 'n_gemini',
      op: 201,
      payload: {
        target_node_id: 'n_gemini',
        from_id: 'operator',
        content: '核验发布文档与单二进制构建脚本，准备执行 release 回归构建。',
      },
      ts: now - 108,
    },
  ];

  // Ensure every node present in `nodes` has an entry
  let customSeq = 1100;
  for (const node of nodes) {
    if (!map[node.node_id]) {
      map[node.node_id] = [
        {
          seq_id: customSeq++,
          event_id: `e_demo_104_${node.node_id}`,
          space_id: 'sp_global',
          actor_id: node.node_id,
          op: 104,
          payload: {
            prev_state: 0,
            next_state: node.lifecycle_state,
            reason_code: node.reason_code,
          },
          ts: now - 30,
        },
      ];
    }
  }

  return map;
}

export class DemoProtocolSimulator {
  private seq = 100;
  private timers: number[] = [];

  nextEnvelope(op: number, payload: unknown): Envelope {
    return {
      v: 1,
      op,
      seq: this.seq++,
      ts: Math.floor(Date.now() / 1000),
      p: payload,
    };
  }

  clearAll(): void {
    for (const id of this.timers) {
      window.clearTimeout(id);
    }
    this.timers = [];
  }

  simulateTurn(params: {
    spaceId: string;
    node: NodeMeta;
    prompt: string;
    flows: FlowEdge[];
    allNodes: NodeMeta[];
    onEnvelope: (env: Envelope) => void;
    onHandoff?: (fromNodeId: string, toNodeId: string, spaceId: string) => void;
    onHandoffComplete?: (fromNodeId: string, toNodeId: string, spaceId: string, prompt: string) => void;
  }): void {
    const { spaceId, node, prompt, flows, allNodes, onEnvelope, onHandoff, onHandoffComplete } = params;
    const turnId = `t_sim_${Date.now().toString(36)}_${Math.floor(Math.random() * 999)}`;
    const prevState = node.lifecycle_state;

    // 1. State change: -> Busy (3), Reason 102 (EventWake if sleeping else 0)
    onEnvelope(
      this.nextEnvelope(401, {
        node_id: node.node_id,
        space_id: spaceId,
        prev_state: prevState,
        next_state: 3,
        reason_code: prevState === 5 ? 102 : 0,
        turn_id: turnId,
      }),
    );

    const reasoningChunks = [
      `正在检索 ${spaceId} 热区记忆卡片并校验权限边界...`,
      `已对齐核心指令：「${prompt.slice(0, 32)}${prompt.length > 32 ? '…' : ''}」`,
    ];
    const toolChunk =
      node.node_id === 'n_gpt' || node.node_id === 'n_gemini'
        ? 'JIT 挂载工具 cargo.test -> 校验通过，随后自动卸载释放上下文。'
        : 'JIT 挂载工具 mem.search -> 命中 2 张热区卡片 (182 tokens)，用完即卸。';

    const replyBody = buildSimulatedReply(node.node_id, prompt);
    const bodySlices = chunkText(replyBody, 18);

    let delay = 220;
    const schedule = (fn: () => void, ms: number) => {
      const id = window.setTimeout(fn, ms);
      this.timers.push(id);
    };

    for (const r of reasoningChunks) {
      schedule(() => {
        const p: TurnStreamPayload = {
          turn_id: turnId,
          space_id: spaceId,
          node_id: node.node_id,
          event_kind: 0,
          phase_code: 1,
          delta: r,
        };
        onEnvelope(this.nextEnvelope(403, p));
      }, delay);
      delay += 340;
    }

    schedule(() => {
      const p: TurnStreamPayload = {
        turn_id: turnId,
        space_id: spaceId,
        node_id: node.node_id,
        event_kind: 0,
        phase_code: 2,
        delta: toolChunk,
      };
      onEnvelope(this.nextEnvelope(403, p));
    }, delay);
    delay += 380;

    schedule(() => {
      const p: TurnStreamPayload = {
        turn_id: turnId,
        space_id: spaceId,
        node_id: node.node_id,
        event_kind: 0,
        phase_code: 3,
        delta: `已完成结果自检：满足 ${spaceId} 权限边界与零字符串协议约束，准备输出结论。`,
      };
      onEnvelope(this.nextEnvelope(403, p));
    }, delay);
    delay += 300;

    for (const piece of bodySlices) {
      schedule(() => {
        const p: TurnStreamPayload = {
          turn_id: turnId,
          space_id: spaceId,
          node_id: node.node_id,
          event_kind: 0,
          phase_code: 0,
          delta: piece,
        };
        onEnvelope(this.nextEnvelope(403, p));
      }, delay);
      delay += 95;
    }

    schedule(() => {
      const donePayload: TurnStreamPayload = {
        turn_id: turnId,
        space_id: spaceId,
        node_id: node.node_id,
        event_kind: 1,
        phase_code: 0,
        status_code: 0,
        delta: '',
        usage: {
          in_tokens: 210 + prompt.length * 2,
          cached_in_tokens: 148,
          out_tokens: replyBody.length,
          latency_ms: delay,
        },
      };
      onEnvelope(this.nextEnvelope(403, donePayload));

      // Back to Idle (2)
      onEnvelope(
        this.nextEnvelope(401, {
          node_id: node.node_id,
          space_id: spaceId,
          prev_state: 3,
          next_state: 2,
          reason_code: 0,
          turn_id: turnId,
        }),
      );

      // Metric delta op=405
      const prevM = node.metrics['m_01'] ?? 0.8;
      const nextM = Math.max(0.15, Number((prevM - 0.04).toFixed(2)));
      onEnvelope(
        this.nextEnvelope(405, {
          node_id: node.node_id,
          metric_id: 'm_01',
          prev_value: prevM,
          next_value: nextM,
        }),
      );

      // Check auto-handoff FlowEdge!
      const matched = flows.find(
        (f) => f.enabled && f.space_id === spaceId && f.from_node_id === node.node_id && f.trigger_status_code === 0,
      );
      if (matched) {
        const nextNode = allNodes.find((n) => n.node_id === matched.to_node_id);
        if (nextNode && (nextNode.lifecycle_state === 2 || nextNode.lifecycle_state === 5)) {
          schedule(() => {
            onHandoff?.(node.node_id, nextNode.node_id, spaceId);
            this.simulateHandoffFollowup(
              spaceId,
              nextNode,
              node.node_id,
              prompt,
              onEnvelope,
              onHandoffComplete,
            );
          }, 420);
        }
      }
    }, delay + 180);
  }

  private simulateHandoffFollowup(
    spaceId: string,
    targetNode: NodeMeta,
    fromNodeId: string,
    prompt: string,
    onEnvelope: (env: Envelope) => void,
    onHandoffComplete?: (fromNodeId: string, toNodeId: string, spaceId: string, prompt: string) => void,
  ): void {
    const turnId = `t_handoff_${Date.now().toString(36)}`;
    onEnvelope(
      this.nextEnvelope(401, {
        node_id: targetNode.node_id,
        space_id: spaceId,
        prev_state: targetNode.lifecycle_state,
        next_state: 3,
        reason_code: 102,
        turn_id: turnId,
      }),
    );

    const thinkId = window.setTimeout(() => {
      onEnvelope(
        this.nextEnvelope(403, {
          turn_id: turnId,
          space_id: spaceId,
          node_id: targetNode.node_id,
          event_kind: 0,
          phase_code: 1,
          delta: `收到 ${fromNodeId} 接力信号（reason=102 唤醒），正在读取共享上下文...`,
        }),
      );
    }, 260);

    const toolId = window.setTimeout(() => {
      onEnvelope(
        this.nextEnvelope(403, {
          turn_id: turnId,
          space_id: spaceId,
          node_id: targetNode.node_id,
          event_kind: 0,
          phase_code: 2,
          delta: `按 FlowEdge 规则自动校验并执行下游核验工具...`,
        }),
      );
    }, 760);

    const verifyId = window.setTimeout(() => {
      onEnvelope(
        this.nextEnvelope(403, {
          turn_id: turnId,
          space_id: spaceId,
          node_id: targetNode.node_id,
          event_kind: 0,
          phase_code: 3,
          delta: `下游复核自检通过，准备将接力结论回传至 ${spaceId}。`,
        }),
      );
    }, 1040);

    const text = `[自动接力自 ${fromNodeId}] 已接收上游结论并被自动唤醒，已完成下游复核并将结果同步回 ${spaceId} 协作方盒！`;
    const id1 = window.setTimeout(() => {
      onEnvelope(
        this.nextEnvelope(403, {
          turn_id: turnId,
          space_id: spaceId,
          node_id: targetNode.node_id,
          event_kind: 0,
          phase_code: 0,
          delta: text,
        }),
      );
    }, 1320);
    const id2 = window.setTimeout(() => {
      onEnvelope(
        this.nextEnvelope(403, {
          turn_id: turnId,
          space_id: spaceId,
          node_id: targetNode.node_id,
          event_kind: 1,
          phase_code: 0,
          status_code: 0,
          delta: '',
          usage: { in_tokens: 160, cached_in_tokens: 112, out_tokens: 68, latency_ms: 1480 },
        }),
      );
      onEnvelope(
        this.nextEnvelope(401, {
          node_id: targetNode.node_id,
          space_id: spaceId,
          prev_state: 3,
          next_state: 2,
          reason_code: 0,
          turn_id: turnId,
        }),
      );
      onHandoffComplete?.(fromNodeId, targetNode.node_id, spaceId, prompt);
    }, 2050);
    this.timers.push(thinkId, toolId, verifyId, id1, id2);
  }

  private scheduleAt(fn: () => void, ms: number): void {
    const id = window.setTimeout(fn, ms);
    this.timers.push(id);
  }

  private emitScriptedTurn(params: {
    startDelayMs: number;
    spaceId: string;
    nodeId: string;
    prevState?: number;
    steps: Array<{
      delayOffsetMs: number;
      phase_code: 0 | 1 | 2 | 3;
      delta: string;
      sideEffect?: () => void;
    }>;
    usage: { in_tokens: number; cached_in_tokens: number; out_tokens: number; latency_ms: number };
    onEnvelope: (env: Envelope) => void;
    onDone?: () => void;
  }): number {
    const { startDelayMs, spaceId, nodeId, prevState = 2, steps, usage, onEnvelope, onDone } = params;
    const turnId = `t_auto_${nodeId}_${Date.now().toString(36)}_${Math.floor(Math.random() * 999)}`;

    this.scheduleAt(() => {
      onEnvelope(
        this.nextEnvelope(401, {
          node_id: nodeId,
          space_id: spaceId,
          prev_state: prevState,
          next_state: 3,
          reason_code: prevState === 5 ? 102 : 0,
          turn_id: turnId,
        }),
      );
    }, startDelayMs);

    let maxOffset = 0;
    for (const step of steps) {
      if (step.delayOffsetMs > maxOffset) maxOffset = step.delayOffsetMs;
      this.scheduleAt(() => {
        onEnvelope(
          this.nextEnvelope(403, {
            turn_id: turnId,
            space_id: spaceId,
            node_id: nodeId,
            event_kind: 0,
            phase_code: step.phase_code,
            delta: step.delta,
          } satisfies TurnStreamPayload),
        );
        step.sideEffect?.();
      }, startDelayMs + step.delayOffsetMs);
    }

    const doneAt = startDelayMs + maxOffset + 320;
    this.scheduleAt(() => {
      onEnvelope(
        this.nextEnvelope(403, {
          turn_id: turnId,
          space_id: spaceId,
          node_id: nodeId,
          event_kind: 1,
          phase_code: 0,
          status_code: 0,
          delta: '',
          usage,
        } satisfies TurnStreamPayload),
      );
      onEnvelope(
        this.nextEnvelope(401, {
          node_id: nodeId,
          space_id: spaceId,
          prev_state: 3,
          next_state: 2,
          reason_code: 0,
          turn_id: turnId,
        }),
      );
      onDone?.();
    }, doneAt);

    return doneAt;
  }

  /**
   * 场景 A（平级自主求助 · 无需拉正式会议）：
   * DeepSeek 接到调研报告任务 → 查私有记忆自知短板 → 调用 khora.world_observe 发现 GPT & Gemini 空闲
   * → 平级通过 khora.speak / khora.handoff 礼貌求助（双方留在各自工位协助）→ 整合报告并自动更新同伴印象！
   */
  simulatePeerHelpScenario(params: {
    nodes: NodeMeta[];
    onEnvelope: (env: Envelope) => void;
    onUserPrompt?: (spaceId: string, nodeId: string, prompt: string) => void;
    onPeerRequest?: (fromNodeId: string, toNodeId: string, spaceId: string, content: string) => void;
    onScenarioComplete?: (info: {
      scenario: 'peer_help';
      spaceId: string;
      topic: string;
      pairs: Array<[string, string]>;
      summary: string;
    }) => void;
  }): void {
    const { nodes, onEnvelope, onUserPrompt, onPeerRequest, onScenarioComplete } = params;
    this.clearAll();

    const spaceId = 'sp_global';
    const prompt =
      '请帮我写一份《2026 多 Agent 协作框架行业调研与性能基准对比报告》，需要最新行业数据和脚本清洗后的对比表格。';

    const deepseek = nodes.find((n) => n.node_id === 'n_deepseek');
    const gpt = nodes.find((n) => n.node_id === 'n_gpt');
    const gemini = nodes.find((n) => n.node_id === 'n_gemini');
    if (!deepseek || !gpt || !gemini) return;

    // Ensure peers are visibly idle at their desks before world_observe runs
    for (const participant of [deepseek, gpt, gemini]) {
      if (participant.lifecycle_state !== 2) {
        onEnvelope(
          this.nextEnvelope(401, {
            node_id: participant.node_id,
            space_id: spaceId,
            prev_state: participant.lifecycle_state,
            next_state: 2,
            reason_code: participant.lifecycle_state === 5 ? 102 : 0,
          }),
        );
      }
    }

    onUserPrompt?.(spaceId, 'n_deepseek', prompt);

    const gptCap =
      gpt.capability_note?.trim() || '擅长自动化脚本清洗数据、构建测试与快速交付';
    const geminiCap =
      gemini.capability_note?.trim() || '自带搜索引擎与百万长上下文，擅长实时检索与行业数据汇总';

    // Phase 1: DeepSeek reflects on own shortboard, queries private memory & world_observe, asks idle peers from desk
    const ds1End = this.emitScriptedTurn({
      startDelayMs: 180,
      spaceId,
      nodeId: 'n_deepseek',
      onEnvelope,
      steps: [
        {
          delayOffsetMs: 240,
          phase_code: 1,
          delta:
            '接到行业调研与基准对比报告任务。我先查一下自己的私有记忆，确认实时全网信息收集与外部数据清洗是否需要求助同级同事。',
        },
        {
          delayOffsetMs: 760,
          phase_code: 2,
          delta:
            'khora.mem_search(scope=0, owner="n_deepseek", query="信息收集 协作") → 命中热区私有记忆 mc_ds_self_01：「主人提醒过：我的实时信息收集能力一般，遇到行业资料/最新数据收集类报告任务时，优先观察是否有擅长检索与数据处理的空闲同事可以协作。」',
        },
        {
          delayOffsetMs: 1380,
          phase_code: 2,
          delta: `khora.world_observe(include_relations=true) → 观测到 2 位空闲同级同事：n_gemini (Idle · 印象 +0.80 · 能力声明：${geminiCap.slice(0, 36)}…) 与 n_gpt (Idle · 印象 +0.86 · 能力声明：${gptCap.slice(0, 34)}…)。无需正式拉会，直接在工位平级求助即可！`,
        },
        {
          delayOffsetMs: 2050,
          phase_code: 2,
          delta:
            'khora.speak(target="n_gemini", space="sp_global") → 「Gemini 你现在有空吗？我正写 2026 多 Agent 框架调研报告，我的联网检索一般，麻烦你帮忙查一下最新主流框架的延迟与协议特性资料？」',
          sideEffect: () => {
            onPeerRequest?.(
              'n_deepseek',
              'n_gemini',
              spaceId,
              '[平级求助 · khora.speak] 请协助检索 2026 多 Agent 协作框架最新行业数据与核心指标来源。',
            );
          },
        },
        {
          delayOffsetMs: 2620,
          phase_code: 2,
          delta:
            'khora.handoff(target="n_gpt", space="sp_global") → 「GPT 顺便也麻烦你一下！等 Gemini 查完原始指标后，方便在工位写个脚本帮我清洗成统一的 Markdown 性能对比表吗？」',
          sideEffect: () => {
            onPeerRequest?.(
              'n_deepseek',
              'n_gpt',
              spaceId,
              '[平级求助 · khora.handoff] 请协助用脚本清洗多框架原始指标并输出标准化对比表格。',
            );
          },
        },
        {
          delayOffsetMs: 3120,
          phase_code: 0,
          delta:
            '收到调研报告任务！自查记忆后确认我的实时检索能力一般，已通过 `khora.world_observe` 确认 **Gemini** 与 **GPT** 正在工位空闲——无需拉正式会议，已礼貌请两位同级同事在各自工位协助检索资料并清洗对比表，资料齐备后由我统一架构整合。',
        },
      ],
      usage: { in_tokens: 468, cached_in_tokens: 280, out_tokens: 142, latency_ms: 3440 },
    });

    // Phase 2A: Gemini helps from desk (live search + long context)
    const gemEnd = this.emitScriptedTurn({
      startDelayMs: ds1End + 260,
      spaceId,
      nodeId: 'n_gemini',
      onEnvelope,
      steps: [
        {
          delayOffsetMs: 240,
          phase_code: 1,
          delta:
            '收到同级同事 n_deepseek 的平级求助！我现在工位空闲，正好发挥实时搜索引擎与百万级长上下文优势帮他补齐 2026 最新行业数据。',
        },
        {
          delayOffsetMs: 820,
          phase_code: 2,
          delta:
            'web.search(query="2026 multi-agent orchestration framework latency benchmark MCP A2A Khora") → 已聚合 12 份公开技术报告与基准数据集，去重提取 5 个主流框架关键指标。',
        },
        {
          delayOffsetMs: 1420,
          phase_code: 2,
          delta:
            'khora.speak(target="n_deepseek", cc="n_gpt") → 已将原始指标 JSON 与出处链接直接回传给 DeepSeek 与 GPT。',
          sideEffect: () => {
            onPeerRequest?.(
              'n_gemini',
              'n_gpt',
              spaceId,
              '[资料回传 · khora.speak] 已汇总 5 个多 Agent 框架原始指标 JSON，供脚本清洗对齐。',
            );
          },
        },
        {
          delayOffsetMs: 1850,
          phase_code: 3,
          delta: '校验通过：所有引用均核对发布日期与基准口径，无过期数据混入。',
        },
        {
          delayOffsetMs: 2220,
          phase_code: 0,
          delta:
            '没问题 DeepSeek！已在工位完成 2026 多 Agent 框架实时检索，整理好 5 个主流方案的吞吐、协议开销与安全隔离原始数据，同步传给你和 GPT 啦。',
        },
      ],
      usage: { in_tokens: 720, cached_in_tokens: 410, out_tokens: 118, latency_ms: 2540 },
    });

    // Phase 2B: GPT helps from desk (data cleaning script & normalized benchmark table)
    const gptEnd = this.emitScriptedTurn({
      startDelayMs: gemEnd + 220,
      spaceId,
      nodeId: 'n_gpt',
      onEnvelope,
      steps: [
        {
          delayOffsetMs: 240,
          phase_code: 1,
          delta:
            '承接 n_deepseek 求助与 n_gemini 刚传来的原始指标 JSON，在工位直接跑脚本做字段归一、P95 延迟换算和 Markdown 对比表生成。',
        },
        {
          delayOffsetMs: 820,
          phase_code: 2,
          delta:
            'script.clean_csv(input="benchmark_2026_raw.json", normalize="ms_and_tokens") → 清洗 5 行 6 列指标，剔除 2 条异常离群样本，校验均值与 P95 一致。',
        },
        {
          delayOffsetMs: 1420,
          phase_code: 2,
          delta:
            'khora.speak(target="n_deepseek") → 已将清洗后的标准 Markdown 对比表与统计摘要回传给 DeepSeek。',
          sideEffect: () => {
            onPeerRequest?.(
              'n_gpt',
              'n_deepseek',
              spaceId,
              '[清洗表格交付 · khora.speak] 已交付标准化性能对比表与 P95 归一化指标。',
            );
          },
        },
        {
          delayOffsetMs: 1850,
          phase_code: 3,
          delta: '脚本回归校验通过：表格单位统一、百分位计算无浮点偏差。',
        },
        {
          delayOffsetMs: 2180,
          phase_code: 0,
          delta:
            '搞定！已用脚本把 Gemini 收集的原始指标全部清洗并生成标准 Markdown 基准对比表，发回你工位了，可以直接合入终稿。',
        },
      ],
      usage: { in_tokens: 510, cached_in_tokens: 312, out_tokens: 108, latency_ms: 2500 },
    });

    // Phase 3: DeepSeek synthesizes final report & updates peer impressions
    this.emitScriptedTurn({
      startDelayMs: gptEnd + 260,
      spaceId,
      nodeId: 'n_deepseek',
      onEnvelope,
      steps: [
        {
          delayOffsetMs: 260,
          phase_code: 1,
          delta:
            '已收齐 n_gemini 的最新行业数据源与 n_gpt 清洗好的基准对比表。开始结合架构洞察完成终稿整合，并复核数据口径与引用完整度。',
        },
        {
          delayOffsetMs: 860,
          phase_code: 2,
          delta:
            'khora.relation_upsert(targets=["n_gemini","n_gpt"]) → 记下这次顺畅的平级工位协作体验，更新两位同事的合作印象。',
        },
        {
          delayOffsetMs: 1380,
          phase_code: 3,
          delta:
            '终稿自检通过：5 个框架对比口径一致、延迟与 Token 成本换算准确、架构建议可落地。',
        },
        {
          delayOffsetMs: 1820,
          phase_code: 0,
          delta:
            '《2026 多 Agent 协作框架行业调研与性能基准对比报告》已完成交付！\n1. **行业趋势（Gemini 实时检索）**：多 Agent 正从集中式 Master 编排转向平级工具发现（MCP + 世界观测）；\n2. **基准对比（GPT 脚本清洗）**：纯数值协议帧（Khora）较传统 JSON 提示词路由减少 ~62% 协调 Token 开销，P95 派发延迟降低 3.4×；\n3. **落地建议（DeepSeek 架构整合）**：保持内核零字符串与平级自驱，按需协作不僵化。\n（感谢 @n_gemini 检索与 @n_gpt 数据清洗，全程工位平级协同、零会议开销！）',
        },
      ],
      usage: { in_tokens: 864, cached_in_tokens: 520, out_tokens: 236, latency_ms: 2140 },
      onDone: () => {
        onScenarioComplete?.({
          scenario: 'peer_help',
          spaceId,
          topic: '2026 多 Agent 协作框架行业调研与基准对比报告',
          pairs: [
            ['n_deepseek', 'n_gemini'],
            ['n_gemini', 'n_deepseek'],
            ['n_deepseek', 'n_gpt'],
            ['n_gpt', 'n_deepseek'],
          ],
          summary: '场景 A（平级自主求助）完成：DeepSeek 全程不拉会、自主求助空闲同伴并完成报告整合与印象更新！',
        });
      },
    });
  }

  /**
   * 场景 B（自主拉会分工验收）：
   * Claude 接到结构化项目任务 → 自主调用 khora.convene_meeting 邀请 GPT & Gemini
   * → 广播真实 op=402 加入 sp_team，3 人乘电梯走进 2F 玻璃会议室对齐分工、规范与 L3 子任务
   * → 散会回工位并行推进 → Claude 严格验收并庆祝！
   */
  simulateMeetingPlanScenario(params: {
    nodes: NodeMeta[];
    onEnvelope: (env: Envelope) => void;
    onUserPrompt?: (spaceId: string, nodeId: string, prompt: string) => void;
    onPeerRequest?: (fromNodeId: string, toNodeId: string, spaceId: string, content: string) => void;
    onScenarioComplete?: (info: {
      scenario: 'meeting_plan';
      spaceId: string;
      topic: string;
      pairs: Array<[string, string]>;
      celebrateNodeIds: string[];
      summary: string;
    }) => void;
  }): void {
    const { nodes, onEnvelope, onUserPrompt, onPeerRequest, onScenarioComplete } = params;
    this.clearAll();

    const deskSpaceId = 'sp_global';
    const meetingSpaceId = 'sp_team';
    const prompt =
      '请统筹推进「Khora 自主协作协议 v2 灰度上线」项目：拉齐 GPT 和 Gemini 明确分工、安全规范与 L3 验收标准，各自落地后把关最终验收。';

    const claude = nodes.find((n) => n.node_id === 'n_claude');
    const gpt = nodes.find((n) => n.node_id === 'n_gpt');
    const gemini = nodes.find((n) => n.node_id === 'n_gemini');
    if (!claude || !gpt || !gemini) return;

    // Ensure all 3 participants are awake & ready
    for (const participant of [claude, gpt, gemini]) {
      if (participant.lifecycle_state !== 2) {
        onEnvelope(
          this.nextEnvelope(401, {
            node_id: participant.node_id,
            space_id: deskSpaceId,
            prev_state: participant.lifecycle_state,
            next_state: 2,
            reason_code: participant.lifecycle_state === 5 ? 102 : 0,
          }),
        );
      }
    }

    onUserPrompt?.(deskSpaceId, 'n_claude', prompt);

    // Step 1: Claude observes peers & autonomously calls khora.convene_meeting -> emits op=402 joins!
    const claudeConveneEnd = this.emitScriptedTurn({
      startDelayMs: 180,
      spaceId: deskSpaceId,
      nodeId: 'n_claude',
      onEnvelope,
      steps: [
        {
          delayOffsetMs: 240,
          phase_code: 1,
          delta:
            '这是一个多角色强耦合的结构化上线项目，涉及接口契约、安全红线与 L3 验收标准对齐。单线私聊容易口径漂移，我先查同事空闲态，再自主召集短会进 2F 玻璃会议室统一拉齐。',
        },
        {
          delayOffsetMs: 820,
          phase_code: 2,
          delta:
            'khora.world_observe(include_relations=true) → 确认 n_gpt（工程实现与回归验证）与 n_gemini（百万上下文文档校验与发布预检）均空闲，适合立刻拉短会对齐。',
        },
        {
          delayOffsetMs: 1480,
          phase_code: 2,
          delta:
            'khora.convene_meeting(space_id="sp_team", participants=["n_claude","n_gpt","n_gemini"], agenda="v2 灰度上线分工、安全红线与 L3 验收标准") → 广播 op=402，邀请 3 人前往 2F 玻璃会议室！',
          sideEffect: () => {
            const attendees = ['n_claude', 'n_gpt', 'n_gemini'];
            attendees.forEach((nid, idx) => {
              onEnvelope(
                this.nextEnvelope(402, {
                  space_id: meetingSpaceId,
                  space_type: 1,
                  node_id: nid,
                  action: 1,
                  member_count: idx + 1,
                }),
              );
            });
            onPeerRequest?.(
              'n_claude',
              'n_gpt',
              meetingSpaceId,
              '[自主拉会 · khora.convene_meeting] 邀请前往 2F 玻璃会议室 (sp_team) 对齐分工与 L3 验收规范。',
            );
            onPeerRequest?.(
              'n_claude',
              'n_gemini',
              meetingSpaceId,
              '[自主拉会 · khora.convene_meeting] 邀请前往 2F 玻璃会议室 (sp_team) 对齐文档核验与发布标准。',
            );
          },
        },
        {
          delayOffsetMs: 2180,
          phase_code: 2,
          delta:
            'khora.subtask_create(goal="v2灰度上线", subtasks=["st_impl:n_gpt 协议与回归测试","st_docs:n_gemini 灰度文档与边界核验"], verifier="n_claude") → 已登记 L3 分工与验收标准。',
        },
        {
          delayOffsetMs: 2660,
          phase_code: 0,
          delta:
            '已自主调用 `khora.convene_meeting` 召集 **GPT** 与 **Gemini** 乘电梯前往 **2F 玻璃会议室 (`sp_team`)**！会议议程：① 明确 L3 子任务分工；② 锁定零字符串与白盒审批红线；③ 对齐验收指标。',
        },
      ],
      usage: { in_tokens: 540, cached_in_tokens: 320, out_tokens: 156, latency_ms: 2980 },
    });

    // Give ~2.2s so the user visibly watches Claude, GPT & Gemini ride the elevator into 2F 玻璃会议室!
    const meetingStart = claudeConveneEnd + 2100;

    // Step 2A: GPT aligns in 2F 玻璃会议室
    const gptMeetEnd = this.emitScriptedTurn({
      startDelayMs: meetingStart,
      spaceId: meetingSpaceId,
      nodeId: 'n_gpt',
      onEnvelope,
      steps: [
        {
          delayOffsetMs: 260,
          phase_code: 1,
          delta: '已抵达 2F 玻璃会议室，审阅 Claude 列出的 L3 分工与安全红线：我认领核心代码实现、契约对齐与回归单测。',
        },
        {
          delayOffsetMs: 820,
          phase_code: 2,
          delta:
            'khora.speak(space_id="sp_team") → 确认认领 st_impl：保证 cargo test 与 tsc 0 报错，严格保留纯数值协议码与向后兼容。',
        },
        {
          delayOffsetMs: 1300,
          phase_code: 0,
          delta:
            '【会议室对齐】我认领核心实现与回归验证 L3 子任务（st_impl），交付前保证全量单测与类型检查全绿，遵守所有安全与协议红线！',
        },
      ],
      usage: { in_tokens: 340, cached_in_tokens: 210, out_tokens: 92, latency_ms: 1620 },
    });

    // Step 2B: Gemini aligns in 2F 玻璃会议室
    const gemMeetEnd = this.emitScriptedTurn({
      startDelayMs: gptMeetEnd + 220,
      spaceId: meetingSpaceId,
      nodeId: 'n_gemini',
      onEnvelope,
      steps: [
        {
          delayOffsetMs: 260,
          phase_code: 1,
          delta: '在 2F 玻璃会议室同步分工：我认领全仓灰度文档交叉校验、边界用例补充与上线预检清单。',
        },
        {
          delayOffsetMs: 820,
          phase_code: 2,
          delta:
            'khora.speak(space_id="sp_team") → 确认认领 st_docs：覆盖百万上下文依赖扫描、灰度回滚步骤与审批策略核查。',
        },
        {
          delayOffsetMs: 1300,
          phase_code: 0,
          delta:
            '【会议室对齐】我认领全仓灰度文档交叉核验与上线预检（st_docs），同步对照边界用例清单交给 Claude 复核！',
        },
      ],
      usage: { in_tokens: 365, cached_in_tokens: 225, out_tokens: 88, latency_ms: 1620 },
    });

    // Step 2C: Claude dismisses meeting -> all 3 walk & take elevator back to desks!
    const dismissEnd = this.emitScriptedTurn({
      startDelayMs: gemMeetEnd + 220,
      spaceId: meetingSpaceId,
      nodeId: 'n_claude',
      onEnvelope,
      steps: [
        {
          delayOffsetMs: 240,
          phase_code: 1,
          delta: '分工、规范与 L3 验收口径已全员拍板无歧义，现在结束会议让两位同事回各自工位并行落地。',
        },
        {
          delayOffsetMs: 780,
          phase_code: 2,
          delta:
            'khora.dismiss_meeting(space_id="sp_team", summary="分工与 L3 验收标准已对齐，各自回工位执行") → 广播 op=402 散会返回工位！',
        },
        {
          delayOffsetMs: 1240,
          phase_code: 0,
          delta:
            '分工与验收标准全部对齐完毕！已调用 `khora.dismiss_meeting` 散会，大家乘电梯回工位并行推进，完成后交我逐条验收。',
          sideEffect: () => {
            this.scheduleAt(() => {
              const attendees = ['n_claude', 'n_gpt', 'n_gemini'];
              attendees.forEach((nid, idx) => {
                onEnvelope(
                  this.nextEnvelope(402, {
                    space_id: meetingSpaceId,
                    space_type: 1,
                    node_id: nid,
                    action: 2,
                    member_count: Math.max(0, 2 - idx),
                  }),
                );
              });
            }, 90);
          },
        },
      ],
      usage: { in_tokens: 390, cached_in_tokens: 245, out_tokens: 96, latency_ms: 1560 },
    });

    // Step 3: Back at desks — GPT & Gemini execute, then Claude verifies & celebrates!
    const deskWorkStart = dismissEnd + 1600;

    const gptWorkEnd = this.emitScriptedTurn({
      startDelayMs: deskWorkStart,
      spaceId: deskSpaceId,
      nodeId: 'n_gpt',
      onEnvelope,
      steps: [
        {
          delayOffsetMs: 220,
          phase_code: 1,
          delta: '已回到工位，按会议对齐的 L3 规范执行核心构建与回归验证。',
        },
        {
          delayOffsetMs: 740,
          phase_code: 2,
          delta:
            'cargo.test --workspace && tsc --noEmit → 全部 48 项测试与类型检查绿灯通过，通过 khora.speak 提交给 n_claude 验收。',
          sideEffect: () => {
            onPeerRequest?.(
              'n_gpt',
              'n_claude',
              deskSpaceId,
              '[L3 交付提审] st_impl 全量测试与类型检查绿灯，请求安全与规范验收。',
            );
          },
        },
        {
          delayOffsetMs: 1180,
          phase_code: 3,
          delta: '自检通过：零协议字符串泄露，向后兼容旧版客户端。',
        },
        {
          delayOffsetMs: 1520,
          phase_code: 0,
          delta: 'st_impl 已在工位交付完成（全量单测 + 类型检查 0 报错），已提审 @n_claude！',
        },
      ],
      usage: { in_tokens: 430, cached_in_tokens: 270, out_tokens: 84, latency_ms: 1840 },
    });

    const gemWorkEnd = this.emitScriptedTurn({
      startDelayMs: gptWorkEnd + 200,
      spaceId: deskSpaceId,
      nodeId: 'n_gemini',
      onEnvelope,
      steps: [
        {
          delayOffsetMs: 220,
          phase_code: 1,
          delta: '已回到工位，完成百万上下文发布文档交叉核验与灰度回滚预检清单。',
        },
        {
          delayOffsetMs: 740,
          phase_code: 2,
          delta:
            'audit.verify(target="release_v2_checklist") → 核验 14 项灰度边界与回滚预案全部就绪，通过 khora.speak 提交给 n_claude 验收。',
          sideEffect: () => {
            onPeerRequest?.(
              'n_gemini',
              'n_claude',
              deskSpaceId,
              '[L3 交付提审] st_docs 灰度文档与 14 项边界预检全部就绪，请求最终验收。',
            );
          },
        },
        {
          delayOffsetMs: 1180,
          phase_code: 3,
          delta: '自检通过：所有受控工具均纳入白盒审批清单，回滚链路可一键恢复。',
        },
        {
          delayOffsetMs: 1520,
          phase_code: 0,
          delta: 'st_docs 已在工位完成交叉核验与边界清单汇总，已提审 @n_claude！',
        },
      ],
      usage: { in_tokens: 580, cached_in_tokens: 380, out_tokens: 86, latency_ms: 1840 },
    });

    // Final verification & celebration by Claude
    this.emitScriptedTurn({
      startDelayMs: gemWorkEnd + 240,
      spaceId: deskSpaceId,
      nodeId: 'n_claude',
      onEnvelope,
      steps: [
        {
          delayOffsetMs: 240,
          phase_code: 1,
          delta: '已收齐 n_gpt（st_impl）与 n_gemini（st_docs）的全部交付物，开始逐条对照会议敲定的 L3 验收标准与安全红线复核。',
        },
        {
          delayOffsetMs: 820,
          phase_code: 2,
          delta:
            'audit.static(scope="v2_release") && khora.relation_upsert(targets=["n_gpt","n_gemini"]) → 权限边界、纯数值契约与灰度预案 0 缺陷，同步更新同伴合作印象！',
        },
        {
          delayOffsetMs: 1360,
          phase_code: 3,
          delta:
            'L3 最终验收全部通过 ✓：越权拦截完备、全量单测全绿、灰度文档与回滚演练达标，准予正式灰度上线！',
        },
        {
          delayOffsetMs: 1780,
          phase_code: 0,
          delta:
            '🎉 **验收全部通过！**「Khora 自主协作协议 v2 灰度上线」所有 L3 子任务已按会议规范高质量达标：\n✓ **n_gpt (`st_impl`)**：全量回归与类型检查全绿，纯数值协议零偏差；\n✓ **n_gemini (`st_docs`)**：百万上下文灰度文档与 14 项边界回滚预检齐备；\n✓ **n_claude (最终验收)**：安全审计零高危项，准予放行上线！感谢两位同事高效配合！',
        },
      ],
      usage: { in_tokens: 680, cached_in_tokens: 430, out_tokens: 186, latency_ms: 2100 },
      onDone: () => {
        onScenarioComplete?.({
          scenario: 'meeting_plan',
          spaceId: meetingSpaceId,
          topic: 'Khora 自主协作协议 v2 灰度上线（拉会分工验收）',
          pairs: [
            ['n_claude', 'n_gpt'],
            ['n_gpt', 'n_claude'],
            ['n_claude', 'n_gemini'],
            ['n_gemini', 'n_claude'],
            ['n_gpt', 'n_gemini'],
            ['n_gemini', 'n_gpt'],
          ],
          celebrateNodeIds: ['n_claude', 'n_gpt', 'n_gemini'],
          summary: '场景 B（自主拉会分工验收）完成：Claude 拉会进 2F 玻璃会议室对齐分工后各自落地并验收通过！',
        });
      },
    });
  }

  /**
   * 沙箱单次空间遮挡性格反应（拖拽或漫步触发，仅限 Demo 沙箱模式；Live 模式前端零性格脚本）：
   * - Claude（社恐）：发 💭 内心独白 (op=407 inner_thought) -> 悄悄 step_aside 避让 -> 静默更新同伴印象
   * - Gemini（爱表现）：实线开口喊话 (op=403 khora.speak + speech bubble) -> 遮挡者笑着让开 -> Gemini 秀才艺 play
   */
  simulateSingleOcclusionReaction(params: {
    req: WorldStimulusRequest;
    nodes: NodeMeta[];
    onEnvelope: (env: Envelope) => void;
    onSpeechBubble?: (nodeId: string, text: string, durationMs?: number) => void;
    onPlayPose?: (nodeId: string, durationMs?: number) => void;
    onSilentRelationUpdate?: (
      sourceNodeId: string,
      targetNodeId: string,
      note: string,
      affinityDelta: number,
    ) => void;
  }): void {
    const { req, onEnvelope, onSpeechBubble, onPlayPose, onSilentRelationUpdate } = params;
    const targetId = req.target_node_id;
    const sourceId = req.source_node_id ?? 'n_deepseek';
    const roomId = req.room_id ?? 'room_office_1f';
    const srcShort =
      sourceId.includes('deepseek')
        ? 'DeepSeek'
        : sourceId.includes('claude')
          ? 'Claude'
          : sourceId.includes('gemini')
            ? 'Gemini'
            : sourceId.includes('gpt')
              ? 'GPT'
              : sourceId.replace(/^n_/, '');

    const makeId = (tag: string) =>
      `ws_${tag}_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 6)}`;

    // 1. Always record objective spatial stimulus (op=407 trajectory_kind='stimulus')
    const stimPayload: WorldStimulusBroadcastPayload = {
      event_id: makeId('stim'),
      target_node_id: targetId,
      trajectory_kind: 'stimulus',
      stimulus_kind: req.stimulus_kind,
      source_node_id: sourceId,
      room_id: roomId,
      data: { ...req.facts },
    };
    onEnvelope(this.nextEnvelope(407, stimPayload));

    const lowerTarget = targetId.toLowerCase();

    // Personality A: Claude (偏社恐内向 -> 只发内心独白云朵气泡 💭 + 悄悄挪步 + 静默更新印象)
    if (lowerTarget.includes('claude')) {
      this.scheduleAt(() => {
        const thoughtText = `${srcShort} 又窜到我前面晃来晃去了…印象里太调皮过于活泼，算了，我悄悄往旁边让半步吧`;
        const thoughtPayload: WorldStimulusBroadcastPayload = {
          event_id: makeId('thought'),
          target_node_id: targetId,
          trajectory_kind: 'inner_thought',
          stimulus_kind: req.stimulus_kind,
          source_node_id: sourceId,
          room_id: roomId,
          data: {
            thought: thoughtText,
            mood: '社恐避让',
          },
        };
        onEnvelope(this.nextEnvelope(407, thoughtPayload));
      }, 360);

      this.scheduleAt(() => {
        const stepPayload: WorldStimulusBroadcastPayload = {
          event_id: makeId('step'),
          target_node_id: targetId,
          trajectory_kind: 'step_aside',
          stimulus_kind: req.stimulus_kind,
          source_node_id: sourceId,
          room_id: roomId,
          data: {
            direction: 'auto',
            away_from_node_id: sourceId,
            reason: `悄悄挪开半步避让 ${srcShort}，避免正面社交冲突`,
          },
        };
        onEnvelope(this.nextEnvelope(407, stepPayload));
      }, 1180);

      this.scheduleAt(() => {
        onSilentRelationUpdate?.(
          targetId,
          sourceId,
          '太调皮过于活泼，经常挡在前面晃悠',
          -0.02,
        );
      }, 1620);
      return;
    }

    // Personality B: Gemini (爱表现镜头感强 -> 直接实线开口喊话 💬 + 对方笑让 C 位 + 秀才艺 play)
    if (lowerTarget.includes('gemini')) {
      const shoutText = `喂 ${srcShort}！别挡着我镜头啦，我正准备秀一把呢，快往旁边让让！`;
      const spaceId = req.space_id ?? 'sp_global';

      this.scheduleAt(() => {
        onSpeechBubble?.(targetId, shoutText, 5400);
      }, 340);

      this.emitScriptedTurn({
        startDelayMs: 360,
        spaceId,
        nodeId: targetId,
        onEnvelope,
        steps: [
          {
            delayOffsetMs: 160,
            phase_code: 1,
            delta: `检测到 ${sourceId} 突然挡在镜头正前方（重叠度 ${Math.round(Number(req.facts.overlap_ratio ?? 0.78) * 100)}%），直接开口喊话让出 C 位！`,
          },
          {
            delayOffsetMs: 520,
            phase_code: 2,
            delta: `khora.speak(target="${sourceId}", text="${shoutText}") → 已公开发声提醒对方让开镜头`,
          },
          {
            delayOffsetMs: 920,
            phase_code: 0,
            delta: shoutText,
          },
        ],
        usage: { in_tokens: 164, cached_in_tokens: 96, out_tokens: 48, latency_ms: 1120 },
      });

      // Source laughs & steps aside for Gemini
      this.scheduleAt(() => {
        onSpeechBubble?.(sourceId, '哈哈抱歉抱歉，C 位让给你秀！', 3400);
        const stepPayload: WorldStimulusBroadcastPayload = {
          event_id: makeId('step'),
          target_node_id: sourceId,
          trajectory_kind: 'step_aside',
          stimulus_kind: req.stimulus_kind,
          source_node_id: targetId,
          room_id: roomId,
          data: {
            direction: 'auto',
            away_from_node_id: targetId,
            reason: `被 ${targetId} 喊话后笑着往旁边让开 C 位镜头`,
          },
        };
        onEnvelope(this.nextEnvelope(407, stepPayload));
      }, 1780);

      // Gemini strikes a proud `play` showcase pose!
      this.scheduleAt(() => {
        onPlayPose?.(targetId, 4600);
      }, 2280);
      return;
    }

    // Default peer personality: brief calm inner thought + polite step aside
    this.scheduleAt(() => {
      const thoughtPayload: WorldStimulusBroadcastPayload = {
        event_id: makeId('thought'),
        target_node_id: targetId,
        trajectory_kind: 'inner_thought',
        stimulus_kind: req.stimulus_kind,
        source_node_id: sourceId,
        room_id: roomId,
        data: {
          thought: `${srcShort} 站得有点太近啦，我往旁边挪半步留出操作空间~`,
          mood: '礼貌避让',
        },
      };
      onEnvelope(this.nextEnvelope(407, thoughtPayload));
    }, 360);

    this.scheduleAt(() => {
      const stepPayload: WorldStimulusBroadcastPayload = {
        event_id: makeId('step'),
        target_node_id: targetId,
        trajectory_kind: 'step_aside',
        stimulus_kind: req.stimulus_kind,
        source_node_id: sourceId,
        room_id: roomId,
        data: {
          direction: 'auto',
          away_from_node_id: sourceId,
          reason: `顺手往侧旁挪开半步避让 ${srcShort}`,
        },
      };
      onEnvelope(this.nextEnvelope(407, stepPayload));
    }, 1060);
  }

  /**
   * 场景 C（👀 遮挡感知性格反差秀）：
   * DeepSeek 先走去挡住社恐 Claude（云朵内心独白 💭 + 悄悄挪步 + 静默记仇印象），
   * 再走去挡住爱表现 Gemini（实线开口喊话 💬 + DeepSeek 笑让位 + Gemini 得意秀才艺 play）！
   */
  simulateOcclusionContrastScenario(params: {
    nodes: NodeMeta[];
    roomId: string;
    onEnvelope: (env: Envelope) => void;
    onApproachPeer?: (moverNodeId: string, targetNodeId: string) => void;
    onSpeechBubble?: (nodeId: string, text: string, durationMs?: number) => void;
    onPlayPose?: (nodeId: string, durationMs?: number) => void;
    onSilentRelationUpdate?: (
      sourceNodeId: string,
      targetNodeId: string,
      note: string,
      affinityDelta: number,
    ) => void;
    onScenarioComplete?: (summary: string) => void;
  }): void {
    const {
      nodes,
      roomId,
      onEnvelope,
      onApproachPeer,
      onSpeechBubble,
      onPlayPose,
      onSilentRelationUpdate,
      onScenarioComplete,
    } = params;
    this.clearAll();

    // Ensure DeepSeek, Claude & Gemini are awake & ready
    for (const nid of ['n_deepseek', 'n_claude', 'n_gemini']) {
      const node = nodes.find((n) => n.node_id === nid);
      if (node && node.lifecycle_state !== 2) {
        onEnvelope(
          this.nextEnvelope(401, {
            node_id: nid,
            space_id: 'sp_global',
            prev_state: node.lifecycle_state,
            next_state: 2,
            reason_code: node.lifecycle_state === 5 ? 102 : 0,
          }),
        );
      }
    }

    // Act 1: DeepSeek strolls right in front of shy Claude!
    this.scheduleAt(() => {
      onApproachPeer?.('n_deepseek', 'n_claude');
    }, 280);

    this.scheduleAt(() => {
      this.simulateSingleOcclusionReaction({
        req: {
          target_node_id: 'n_claude',
          source_node_id: 'n_deepseek',
          stimulus_kind: 0,
          room_id: roomId,
          facts: { overlap_ratio: 0.78, distance_px: 13 },
        },
        nodes,
        onEnvelope,
        onSpeechBubble,
        onPlayPose,
        onSilentRelationUpdate,
      });
    }, 1550);

    // Act 2: DeepSeek bounces over to stand right in front of show-off Gemini!
    this.scheduleAt(() => {
      onApproachPeer?.('n_deepseek', 'n_gemini');
    }, 6200);

    this.scheduleAt(() => {
      this.simulateSingleOcclusionReaction({
        req: {
          target_node_id: 'n_gemini',
          source_node_id: 'n_deepseek',
          stimulus_kind: 0,
          room_id: roomId,
          facts: { overlap_ratio: 0.81, distance_px: 11 },
        },
        nodes,
        onEnvelope,
        onSpeechBubble,
        onPlayPose,
        onSilentRelationUpdate,
      });
    }, 7550);

    this.scheduleAt(() => {
      onScenarioComplete?.(
        '遮挡感知性格反差秀完成！双击 Claude 可在「📜 生命轨迹」回看内心独白与印象变化',
      );
    }, 10600);
  }
}

export function buildDemoReflectionNote(
  sourceNodeId: string,
  targetNodeId: string,
  existing?: RelationImpression | null,
  contextTopic?: string,
): { affinity: number; note: string } {
  const baseAffinity = existing ? existing.affinity : 0.72;
  const nextAffinity = Number(Math.min(0.98, Math.max(-0.5, baseAffinity + 0.03)).toFixed(2));
  const topicSnippet = contextTopic?.trim()
    ? `在「${contextTopic.trim().slice(0, 22)}${contextTopic.trim().length > 22 ? '…' : ''}」接力中，`
    : '结合近期协作复盘，';

  const tgt = targetNodeId.toLowerCase();
  const src = sourceNodeId.toLowerCase();

  let insight: string;
  if (tgt.includes('claude')) {
    insight = '对方对安全边界与越权检查非常严谨，后续交接前我会提前附齐约束清单与错误码说明。';
  } else if (tgt.includes('deepseek')) {
    insight = '对方的架构边界与接口契约拆解清晰，上游结论可直接落地，接力返工率极低。';
  } else if (tgt.includes('gpt') || tgt.includes('codex')) {
    insight = '对方构建与回归验证执行果断，接力推进速度快且交付状态透明。';
  } else if (tgt.includes('gemini')) {
    insight = '对方在长文档综合与跨模块验证上覆盖很全，能迅速补齐上下文盲区。';
  } else if (tgt.includes('qwen')) {
    insight = '对方中文语义理解与多方案整理很细腻，协同沟通效率很高。';
  } else if (src.includes('claude')) {
    insight = `与 ${targetNodeId} 的协作契约清晰，关键修改可追溯，后续审计配合顺畅。`;
  } else {
    insight = `与 ${targetNodeId} 的接力上下文衔接自然，分工清晰，默契度进一步提升。`;
  }

  return {
    affinity: nextAffinity,
    note: `${topicSnippet}${insight}`,
  };
}

function buildSimulatedReply(nodeId: string, prompt: string): string {
  if (nodeId.includes('deepseek')) {
    return `已完成针对「${prompt}」的架构推演：\n1. 控制平面保持纯数值协议（op=201 -> op=202 增量派发），零冗余重复注入；\n2. 权限与预算在 Rust 内核硬拦截，不依赖软提示词；\n3. 建议在 sp_team 内开启自动接力，由工程节点直接执行回归验证。`;
  }
  if (nodeId.includes('gpt')) {
    return `已整理「${prompt}」的协同落地清单：\n• 目标拆解：明确前端字典映射与后端接口契约；\n• 风险兜底：保留离线体验沙箱，确保无引擎进程时仍可完整演示；\n• 下一步：同步给安全审计官复核高危工具审批链路。`;
  }
  if (nodeId.includes('claude')) {
    return `安全与质量核验完成（针对「${prompt}」）：\n✓ 令牌三级角色隔离（Admin/Node/Client）有效；\n✓ 跨域中间件与浏览器 WS Query 回退严格遵循 Header 优先原则；\n✓ 私有记忆域未出现越权泄露。`;
  }
  return `外部工程强手 ${nodeId} 已处理「${prompt}」：\n• 已完成最小改动集分析与回归测试校验；\n• 如需执行高危 Shell / 外网发布命令，将自动触发 op=404 交由安全白盒审批。`;
}

function chunkText(text: string, size: number): string[] {
  const out: string[] = [];
  for (let i = 0; i < text.length; i += size) {
    out.push(text.slice(i, i + size));
  }
  return out;
}
