import { useEffect, useState } from 'react';
import {
  Brain,
  Check,
  Flame,
  Pin,
  RotateCcw,
  Search,
  Snowflake,
  Sparkles,
  Trash2,
  X,
  Zap,
} from 'lucide-react';
import { KhoraRestClient } from '../khoraClient';
import type {
  DistillMemoryReq,
  EvolutionProposal,
  MemCardPatchPayload,
  MemScope,
  MemTier,
  MemoryCard,
  NodeMeta,
} from '../types';
import {
  MEM_SCOPE_DICT,
  MEM_TIER_DICT,
  PROPOSAL_STATUS_DICT,
  formatCodeLabel,
  lookupEntry,
} from '../dictionary';
import type { WorldSkillPlaybook } from '../worldSkins';

interface MemorySyncNodeStatus {
  node_id: string;
  last_sync_ts: number;
  sync_mode: string;
  source_host?: string | null;
  last_pushed: number;
  last_deduped: number;
  last_pulled: number;
  total_pushed: number;
  revoked_count: number;
}

interface MemoryViewProps {
  cards: MemoryCard[];
  proposals: EvolutionProposal[];
  nodes: NodeMeta[];
  showRawCodes: boolean;
  hubUrl?: string;
  token?: string;
  worldSkills?: WorldSkillPlaybook[];
  onDeleteSkill?: (skillId: string) => Promise<void>;
  onPatchCard: (cardId: string, patch: MemCardPatchPayload) => Promise<void>;
  onDeleteCard: (cardId: string) => Promise<void>;
  onProposeEvolution: (nodeId: string) => Promise<void>;
  onResolveProposal: (proposalId: string, decision: 0 | 1) => Promise<void>;
  onRollbackProposal?: (proposalId: string) => Promise<void>;
  onDeleteProposal?: (proposalId: string) => Promise<void>;
  onDistillKnowledge?: (req: DistillMemoryReq) => Promise<void>;
}

export function MemoryView({
  cards,
  proposals,
  nodes,
  showRawCodes,
  hubUrl,
  token,
  worldSkills = [],
  onDeleteSkill,
  onPatchCard,
  onDeleteCard,
  onProposeEvolution,
  onResolveProposal,
  onRollbackProposal,
  onDeleteProposal,
  onDistillKnowledge,
}: MemoryViewProps) {
  const [scopeFilter, setScopeFilter] = useState<'all' | MemScope>('all');
  const [tierFilter, setTierFilter] = useState<'all' | MemTier>('all');
  const [sourceFilter, setSourceFilter] = useState<'all' | 'engine' | 'local_sync'>('all');
  const [search, setSearch] = useState('');
  const [proposeNodeId, setProposeNodeId] = useState<string>(nodes[0]?.node_id ?? '');
  const [syncNodes, setSyncNodes] = useState<MemorySyncNodeStatus[]>([]);

  useEffect(() => {
    if (!hubUrl || !token) return;
    let alive = true;
    const client = new KhoraRestClient(hubUrl, token);
    void client
      .getMemorySyncStatus()
      .then((res) => {
        if (alive) setSyncNodes(res.nodes || []);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [hubUrl, token, cards.length]);

  const localSyncCount = cards.filter((c) => c.entity_ids.includes('local_sync')).length;

  const filteredCards = cards.filter((c) => {
    if (scopeFilter !== 'all' && c.mem_scope !== scopeFilter) return false;
    if (tierFilter !== 'all' && c.mem_tier !== tierFilter) return false;
    const isLocalSync = c.entity_ids.includes('local_sync');
    if (sourceFilter === 'local_sync' && !isLocalSync) return false;
    if (sourceFilter === 'engine' && isLocalSync) return false;
    if (search.trim()) {
      const q = search.trim().toLowerCase();
      const hay = `${c.summary} ${c.owner_id} ${c.card_id} ${c.entity_ids.join(' ')}`.toLowerCase();
      if (!hay.includes(q)) return false;
    }
    return true;
  });

  const resolvedProposeNode = nodes.some((n) => n.node_id === proposeNodeId)
    ? proposeNodeId
    : (nodes[0]?.node_id ?? '');

  return (
    <div className="page-stack">
      <div className="two-col">
        {/* Left: 海马体多域记忆卡片区 */}
        <section className="card">
          <div className="card-header">
            <div>
              <div className="card-title">
                <Brain size={16} color="var(--accent-violet)" />
                海马体多域记忆卡片
              </div>
              <div className="card-subtitle">
                三域权限隔离（私有/空间/全局）+ 0-Token 数学冷热衰减与一键解冻
              </div>
            </div>
            <div style={{ display: 'flex', gap: 6, alignItems: 'center' }}>
              {onDistillKnowledge && (
                <button
                  type="button"
                  className="btn btn-xs btn-primary"
                  onClick={() => void onDistillKnowledge({ promote_global: true })}
                  title="将高频高权卡片一键幂等沉淀为置顶全局长期知识卡"
                >
                  <Sparkles size={11} />
                  沉淀知识
                </button>
              )}
              <span className="badge tone-neutral mono">{filteredCards.length} cards</span>
            </div>
          </div>

          <div style={{ display: 'flex', flexDirection: 'column', gap: 10, marginBottom: 14 }}>
            <div className="pill-row">
              <button
                type="button"
                className={`filter-pill ${scopeFilter === 'all' ? 'active' : ''}`}
                onClick={() => setScopeFilter('all')}
              >
                全部域
              </button>
              {([0, 1, 2] as MemScope[]).map((sc) => (
                <button
                  key={sc}
                  type="button"
                  className={`filter-pill ${scopeFilter === sc ? 'active' : ''}`}
                  onClick={() => setScopeFilter(sc)}
                >
                  {formatCodeLabel(lookupEntry(MEM_SCOPE_DICT, sc), showRawCodes)}
                </button>
              ))}
            </div>

            <div className="pill-row">
              <button
                type="button"
                className={`filter-pill ${sourceFilter === 'all' ? 'active' : ''}`}
                onClick={() => setSourceFilter('all')}
              >
                全部来源 ({cards.length})
              </button>
              <button
                type="button"
                className={`filter-pill ${sourceFilter === 'engine' ? 'active' : ''}`}
                onClick={() => setSourceFilter('engine')}
              >
                ☁️ 引擎沉淀 ({cards.length - localSyncCount})
              </button>
              <button
                type="button"
                className={`filter-pill ${sourceFilter === 'local_sync' ? 'active' : ''}`}
                onClick={() => setSourceFilter('local_sync')}
                title="仅包含从节点本机额外文件（如手写 MEMORY.md）逆向推上云端的记忆；通过 MCP 写入的记忆归在「引擎沉淀」并已双向镜像至各节点本地"
              >
                💻 本机导入 ({localSyncCount})
              </button>
            </div>

            {syncNodes.length > 0 && (
              <div
                style={{
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 6,
                  padding: '8px 10px',
                  borderRadius: 10,
                  background: 'var(--bg-surface-subtle)',
                  border: '1px solid var(--border-subtle)',
                  fontSize: 11.5,
                }}
              >
                <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 6, flexWrap: 'wrap' }}>
                  <span style={{ fontWeight: 600, color: 'var(--text-secondary)' }}>🔄 节点周期记忆双向同步</span>
                  <span style={{ fontSize: 11, color: 'var(--text-muted)' }}>
                    云端 {cards.length} 条记忆会自动下发到节点本地；「本机导入」仅统计节点本地额外手写文件上云数
                  </span>
                </div>
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
                  {syncNodes.map((sn) => (
                    <span
                      key={sn.node_id}
                      className="badge tone-blue mono"
                      style={{ fontSize: 11 }}
                      title={`模式: ${sn.sync_mode} · 本机文件导入上云: ${sn.total_pushed} · 最近同步心跳: ${new Date(sn.last_sync_ts * 1000).toLocaleString()}`}
                    >
                      {sn.node_id}
                      {sn.source_host ? `@${sn.source_host}` : ''} · {sn.sync_mode === 'bidirectional' ? '双向同步中' : sn.sync_mode} · 本机导入 {sn.total_pushed}
                      {sn.revoked_count > 0 ? ` · 撤回 ${sn.revoked_count}` : ''} ·{' '}
                      {new Date(sn.last_sync_ts * 1000).toLocaleTimeString()}
                    </span>
                  ))}
                </div>
              </div>
            )}

            <div style={{ display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap' }}>
              <div className="pill-row">
                <button
                  type="button"
                  className={`filter-pill ${tierFilter === 'all' ? 'active' : ''}`}
                  onClick={() => setTierFilter('all')}
                >
                  全部层级
                </button>
                {([0, 1, 2] as MemTier[]).map((t) => (
                  <button
                    key={t}
                    type="button"
                    className={`filter-pill ${tierFilter === t ? 'active' : ''}`}
                    onClick={() => setTierFilter(t)}
                  >
                    {formatCodeLabel(lookupEntry(MEM_TIER_DICT, t), showRawCodes)}
                  </button>
                ))}
              </div>
              <div style={{ position: 'relative', flex: 1, minWidth: 180 }}>
                <Search
                  size={14}
                  style={{
                    position: 'absolute',
                    left: 10,
                    top: '50%',
                    transform: 'translateY(-50%)',
                    color: 'var(--text-muted)',
                  }}
                />
                <input
                  className="input"
                  style={{ width: '100%', paddingLeft: 30 }}
                  placeholder="搜索摘要 / 实体标签 / owner..."
                  value={search}
                  onChange={(e) => setSearch(e.target.value)}
                />
              </div>
            </div>
          </div>

          {filteredCards.length === 0 ? (
            <div style={{ color: 'var(--text-muted)', padding: '20px 0', textAlign: 'center' }}>
              当前筛选条件下暂无记忆卡片。
            </div>
          ) : (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
              {filteredCards.map((card) => {
                const scopeEntry = lookupEntry(MEM_SCOPE_DICT, card.mem_scope);
                const tierEntry = lookupEntry(MEM_TIER_DICT, card.mem_tier);
                const heatPct = Math.max(0, Math.min(100, Math.round(card.heat_score * 100)));

                return (
                  <div
                    key={card.card_id}
                    style={{
                      background: 'var(--bg-surface-subtle)',
                      border: '1px solid var(--border-subtle)',
                      borderRadius: 12,
                      padding: 13,
                      display: 'flex',
                      flexDirection: 'column',
                      gap: 9,
                    }}
                  >
                    <div
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        justifyContent: 'space-between',
                        gap: 8,
                        flexWrap: 'wrap',
                      }}
                    >
                      <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                        <span className={`badge tone-${scopeEntry.tone}`}>
                          {formatCodeLabel(scopeEntry, showRawCodes)}
                        </span>
                        <span className={`badge tone-${tierEntry.tone}`}>
                          {formatCodeLabel(tierEntry, showRawCodes)}
                        </span>
                        {card.pinned && (
                          <span className="badge tone-blue">
                            <Pin size={11} />
                            已置顶
                          </span>
                        )}
                        {card.entity_ids.includes('local_sync') && (
                          <span className="badge tone-amber">💻 本地同步</span>
                        )}
                        <span className="mono" style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                          {card.owner_id} · {card.card_id}
                        </span>
                      </div>
                      <span className="mono" style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>
                        召回 {card.recall_count} 次
                      </span>
                    </div>

                    <div style={{ fontSize: 13.5, color: 'var(--text-primary)' }}>{card.summary}</div>

                    {card.entity_ids.length > 0 && (
                      <div className="pill-row">
                        {card.entity_ids.map((ent) => (
                          <span key={ent} className="badge tone-neutral mono" style={{ fontSize: 11 }}>
                            #{ent}
                          </span>
                        ))}
                      </div>
                    )}

                    <div>
                      <div
                        style={{
                          display: 'flex',
                          justifyContent: 'space-between',
                          fontSize: 11.5,
                          color: 'var(--text-muted)',
                          marginBottom: 4,
                        }}
                      >
                        <span>记忆热度 (heat_score)</span>
                        <span className="mono">{heatPct}%</span>
                      </div>
                      <div className="progress-track">
                        <div
                          className="progress-fill"
                          style={{
                            width: `${heatPct}%`,
                            background:
                              card.mem_tier === 0
                                ? 'var(--accent-rose)'
                                : card.mem_tier === 1
                                  ? 'var(--accent-amber)'
                                  : 'var(--accent-slate)',
                          }}
                        />
                      </div>
                    </div>

                    <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', paddingTop: 2 }}>
                      <button
                        type="button"
                        className="btn btn-sm"
                        onClick={() => void onPatchCard(card.card_id, { pinned: !card.pinned })}
                      >
                        <Pin size={12} />
                        {card.pinned ? '取消置顶' : '置顶'}
                      </button>
                      {card.mem_tier !== 2 ? (
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={() => void onPatchCard(card.card_id, { mem_tier: 2 })}
                        >
                          <Snowflake size={12} />
                          标冷归档
                        </button>
                      ) : (
                        <button
                          type="button"
                          className="btn btn-sm btn-primary"
                          onClick={() => void onPatchCard(card.card_id, { mem_tier: 0 })}
                        >
                          <Flame size={12} />
                          解冻回热区 (2→0)
                        </button>
                      )}
                      <button
                        type="button"
                        className="btn btn-sm btn-rose"
                        onClick={() => void onDeleteCard(card.card_id)}
                      >
                        <Trash2 size={12} />
                        删除
                      </button>
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </section>

        {/* Right: 🌍 记忆自主成长记录（世界规则自动生效） */}
        <section className="card">
          <div className="card-header">
            <div>
              <div className="card-title">
                <Sparkles size={16} color="var(--accent-emerald)" />
                🌍 记忆自主成长记录（世界规则自动生效）
              </div>
              <div className="card-subtitle">
                从热区私有记忆按世界规则自动提炼成长并热推生效（op=105），全程留痕且随时支持一键回滚
              </div>
            </div>
          </div>

          <div style={{ display: 'flex', gap: 8, marginBottom: 14, flexWrap: 'wrap' }}>
            <select
              className="select mono"
              style={{ flex: 1 }}
              value={resolvedProposeNode}
              onChange={(e) => setProposeNodeId(e.target.value)}
            >
              {nodes.map((n) => (
                <option key={n.node_id} value={n.node_id}>
                  {n.node_id}
                </option>
              ))}
            </select>
            <button
              type="button"
              className="btn btn-primary"
              disabled={!resolvedProposeNode}
              onClick={() => void onProposeEvolution(resolvedProposeNode)}
            >
              <Zap size={14} />
              ⚡ 立即按记忆自主成长
            </button>
          </div>

          {proposals.length === 0 ? (
            <div style={{ color: 'var(--text-muted)', textAlign: 'center', padding: '20px 0' }}>
              暂无记忆自主成长记录。选择启用了「记忆自主成长」世界规则的节点点击上方按钮即可提炼并立即生效。
            </div>
          ) : (
            <div style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
              {proposals.map((ep) => {
                const st = lookupEntry(PROPOSAL_STATUS_DICT, ep.status_code);
                const isRolledBack = ep.status_code === 2 && Boolean(ep.previous_essence);
                const badgeText = isRolledBack
                  ? showRawCodes
                    ? '已回滚 · 2'
                    : '已回滚'
                  : formatCodeLabel(st, showRawCodes);
                return (
                  <div
                    key={ep.proposal_id}
                    style={{
                      background: 'var(--bg-surface-subtle)',
                      border: '1px solid var(--border-subtle)',
                      borderRadius: 12,
                      padding: 13,
                      display: 'flex',
                      flexDirection: 'column',
                      gap: 9,
                    }}
                  >
                    <div
                      style={{
                        display: 'flex',
                        alignItems: 'center',
                        justifyContent: 'space-between',
                        gap: 8,
                      }}
                    >
                      <span className="mono" style={{ fontWeight: 700, fontSize: 13 }}>
                        {ep.node_id} · {ep.proposal_id}
                      </span>
                      <span className={`badge tone-${st.tone}`}>{badgeText}</span>
                    </div>

                    <div
                      style={{
                        background: 'var(--bg-surface)',
                        border: '1px solid var(--border-subtle)',
                        borderRadius: 9,
                        padding: 10,
                        fontSize: 13,
                      }}
                    >
                      {ep.proposed_essence}
                    </div>

                    {ep.previous_essence && (
                      <div
                        style={{
                          fontSize: 11.5,
                          color: 'var(--text-muted)',
                          background: 'var(--bg-input)',
                          border: '1px dashed var(--border-subtle)',
                          borderRadius: 8,
                          padding: '6px 9px',
                        }}
                      >
                        <span style={{ fontWeight: 600 }}>成长前内核：</span>
                        {ep.previous_essence}
                      </div>
                    )}

                    {ep.source_card_ids.length > 0 && (
                      <div className="pill-row">
                        <span style={{ fontSize: 11.5, color: 'var(--text-muted)' }}>溯源卡片:</span>
                        {ep.source_card_ids.map((cid) => (
                          <span key={cid} className="badge tone-neutral mono" style={{ fontSize: 11 }}>
                            {cid}
                          </span>
                        ))}
                      </div>
                    )}

                    <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center' }}>
                      {ep.status_code === 1 && ep.previous_essence && onRollbackProposal && (
                        <button
                          type="button"
                          className="btn btn-sm"
                          onClick={() => void onRollbackProposal(ep.proposal_id)}
                          title="一键回滚至成长前的人设内核并热推 op=105"
                        >
                          <RotateCcw size={12} />
                          ↩ 撤回上一版
                        </button>
                      )}

                      {ep.status_code === 0 && (
                        <>
                          <button
                            type="button"
                            className="btn btn-emerald btn-sm"
                            onClick={() => void onResolveProposal(ep.proposal_id, 1)}
                          >
                            <Check size={13} />
                            批准热推 (1)
                          </button>
                          <button
                            type="button"
                            className="btn btn-rose btn-sm"
                            onClick={() => void onResolveProposal(ep.proposal_id, 0)}
                          >
                            <X size={13} />
                            驳回 (0)
                          </button>
                        </>
                      )}

                      {onDeleteProposal && (
                        <button
                          type="button"
                          className="btn btn-rose btn-sm"
                          style={{ marginLeft: 'auto' }}
                          onClick={() => void onDeleteProposal(ep.proposal_id)}
                          title="永久删除这条记忆自主成长记录"
                        >
                          <Trash2 size={12} />
                          删除
                        </button>
                      )}
                    </div>
                  </div>
                );
              })}
            </div>
          )}
        </section>
      </div>

      {/* Bottom: 自主沉淀的技能库（Playbooks） */}
      <section className="card">
        <div className="card-header">
          <div>
            <div className="card-title">
              <Sparkles size={16} color="var(--accent-cyan)" />
              📘 技能沉淀库（可复用 Playbooks）
            </div>
            <div className="card-subtitle">
              员工在完成任务或反思后通过 khora_skill_publish 提炼的结构化方法论，会自动关联召回并跨员工复用
            </div>
          </div>
          <span className="badge tone-neutral mono">{worldSkills.length} skills</span>
        </div>

        {worldSkills.length === 0 ? (
          <div style={{ fontSize: 12.5, color: 'var(--text-muted)', padding: '8px 2px' }}>
            暂无已沉淀的技能 Playbook。员工在任务完成自动反思或自主总结时调用 <code>khora_skill_publish</code> 后会实时出现在这里。
          </div>
        ) : (
          <div style={{ display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(300px, 1fr))', gap: 12 }}>
            {worldSkills.map((sk) => (
              <div
                key={sk.skill_id}
                style={{
                  border: '1px solid var(--border-subtle)',
                  borderRadius: 10,
                  padding: '12px 14px',
                  background: 'var(--bg-subtle)',
                  display: 'flex',
                  flexDirection: 'column',
                  gap: 8,
                }}
              >
                <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                  <div style={{ fontWeight: 700, fontSize: 13.5 }}>{sk.title}</div>
                  <div style={{ display: 'flex', gap: 5, alignItems: 'center', flexWrap: 'wrap' }}>
                    {sk.status === 'verified' ? (
                      <span className="badge tone-emerald mono" style={{ fontSize: 10.5 }}>
                        ✅ 已验证 {Math.round((sk.win_rate ?? 1) * 100)}% ({sk.recalled_count ?? 0})
                      </span>
                    ) : sk.status === 'needs_review' ? (
                      <span className="badge tone-rose mono" style={{ fontSize: 10.5 }}>
                        ⚠️ 待修订 {Math.round((sk.win_rate ?? 0) * 100)}% ({sk.recalled_count ?? 0})
                      </span>
                    ) : (
                      <span className="badge tone-neutral mono" style={{ fontSize: 10.5 }}>
                        🧪 观察中 ({sk.recalled_count ?? 0}次)
                      </span>
                    )}
                    <span className="badge tone-cyan mono" style={{ fontSize: 10.5 }}>
                      {sk.scope ?? 'global'}
                    </span>
                    {onDeleteSkill && (
                      <button
                        type="button"
                        className="btn btn-xs btn-rose"
                        onClick={() => void onDeleteSkill(sk.skill_id)}
                        title="删除此技能 Playbook"
                      >
                        <Trash2 size={11} />
                      </button>
                    )}
                  </div>
                </div>
                <div style={{ fontSize: 12, color: 'var(--text-secondary)' }}>
                  <strong>适用场景：</strong>
                  {sk.trigger_when}
                </div>
                {Array.isArray(sk.steps) && sk.steps.length > 0 && (
                  <ol style={{ margin: '0 0 0 18px', padding: 0, fontSize: 12, color: 'var(--text-primary)', display: 'flex', flexDirection: 'column', gap: 3 }}>
                    {sk.steps.map((step, i) => (
                      <li key={i}>{step}</li>
                    ))}
                  </ol>
                )}
                {Array.isArray(sk.pitfalls) && sk.pitfalls.length > 0 && (
                  <div style={{ fontSize: 11.5, color: 'var(--accent-amber)' }}>
                    <strong>避坑提示：</strong>
                    {sk.pitfalls.join('；')}
                  </div>
                )}
                {sk.verify_check && (
                  <div style={{ fontSize: 11.5, color: 'var(--accent-emerald)' }}>
                    <strong>验收标准：</strong>
                    {sk.verify_check}
                  </div>
                )}
                <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center', marginTop: 'auto' }}>
                  {sk.author_node_id && (
                    <span className="badge tone-neutral mono" style={{ fontSize: 10.5 }}>
                      by {sk.author_node_id}
                    </span>
                  )}
                  {(sk.tags ?? []).map((t) => (
                    <span key={t} className="badge tone-violet" style={{ fontSize: 10.5 }}>
                      #{t}
                    </span>
                  ))}
                </div>
              </div>
            ))}
          </div>
        )}
      </section>
    </div>
  );
}
