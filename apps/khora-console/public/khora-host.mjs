#!/usr/bin/env node
// Khora Single-Host Multi-Agent Daemon (macOS / Linux / Windows · Node 20+ · Zero Dependencies)
// Runs ONE background daemon per machine to host, multiplex, and hot-reload multiple local CLI agents
// (codex, claude, gemini, agy, dsh, aider, custom) connected to a central Khora Hub.
//
// Features:
//   - Single background process per machine with incremental hot-reload on ~/.khora/host.json
//   - Host capability advertisement (--caps "computer_use,browser") reported via op=101 local_tools
//   - Generic exclusive resource mutex queue (--exclusive-group desktop) + pause-group / resume-group
//   - Native CLI session continuity (--resume) across multi-turn / human-intervention pauses
//   - GUI-friendly OS service setup (macOS Aqua session, Linux DISPLAY/WAYLAND passthrough, Windows --interactive)
//   - Full child process-tree termination on abort/shutdown (no orphaned browser/GUI helper processes)

import { execFileSync, spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const PROTOCOL_VERSION = 1;
const KHORA_HOME = path.resolve(process.env.KHORA_HOME || path.join(os.homedir(), '.khora'));
const CONFIG_PATH = path.resolve(process.env.KHORA_HOST_CONFIG || path.join(KHORA_HOME, 'host.json'));
const PID_PATH = path.join(KHORA_HOME, 'host.pid');
const LOG_PATH = path.join(KHORA_HOME, 'host.log');
const STATE_PATH = path.join(KHORA_HOME, 'host-state.json');
const SESSIONS_PATH = path.join(KHORA_HOME, 'sessions.json');
const SCRIPT_PATH = fileURLToPath(import.meta.url);

function ensureHome() {
  fs.mkdirSync(KHORA_HOME, { recursive: true });
}

function nowSec() {
  return Math.floor(Date.now() / 1000);
}

function isoNow() {
  return new Date().toISOString().replace('T', ' ').slice(0, 19);
}

function normalizeWsUrl(raw) {
  let u = String(raw || '').trim().replace(/\/+$/, '');
  if (!u) return '';
  if (u.startsWith('http://')) u = 'ws://' + u.slice('http://'.length);
  else if (u.startsWith('https://')) u = 'wss://' + u.slice('https://'.length);
  if (!u.endsWith('/v1/ws/node')) u = `${u}/v1/ws/node`;
  return u;
}

function wsToMcpUrl(wsUrl) {
  const httpBase = wsUrl
    .replace(/\/v1\/ws\/node$/, '')
    .replace(/^ws:/i, 'http:')
    .replace(/^wss:/i, 'https:');
  return `${httpBase}/v1/mcp`;
}

function parseCapabilities(raw) {
  if (!raw) return [];
  const list = Array.isArray(raw) ? raw : String(raw).split(/[,;\s]+/);
  const seen = new Set();
  const out = [];
  for (const item of list) {
    const clean = String(item || '').trim().toLowerCase().replace(/[^a-z0-9_.:-]/g, '');
    if (clean && !seen.has(clean)) {
      seen.add(clean);
      out.push(clean);
    }
  }
  return out.slice(0, 24);
}

function detectHostSummary(workdir, capabilities = [], exclusiveGroup = '') {
  const platMap = { darwin: 'macOS', win32: 'Windows', linux: 'Linux' };
  const osName = platMap[os.platform()] || os.platform();
  const host = os.hostname();
  const dirName = path.basename(workdir || process.cwd());
  const extras = [];
  if (capabilities.length > 0) extras.push(`Caps: ${capabilities.join(',')}`);
  if (exclusiveGroup) extras.push(`Group: ${exclusiveGroup}`);
  return `[Host: ${osName}/${os.arch()} (${host}) · Workdir: ${dirName}${extras.length ? ' · ' + extras.join(' · ') : ''}]`;
}

function readConfig() {
  if (!fs.existsSync(CONFIG_PATH)) {
    return {
      version: 1,
      host_label: os.hostname(),
      hub_ws_url: '',
      paused_groups: [],
      agents: [],
    };
  }
  try {
    const parsed = JSON.parse(fs.readFileSync(CONFIG_PATH, 'utf8'));
    return {
      version: 1,
      host_label:
        typeof parsed.host_label === 'string' && parsed.host_label.trim()
          ? parsed.host_label.trim()
          : os.hostname(),
      hub_ws_url: typeof parsed.hub_ws_url === 'string' ? parsed.hub_ws_url.trim() : '',
      paused_groups: Array.isArray(parsed.paused_groups)
        ? Array.from(new Set(parsed.paused_groups.map((g) => String(g || '').trim()).filter(Boolean)))
        : [],
      agents: Array.isArray(parsed.agents) ? parsed.agents : [],
    };
  } catch (err) {
    throw new Error(`Invalid JSON in ${CONFIG_PATH}: ${err.message}`);
  }
}

function writeConfig(cfg) {
  ensureHome();
  const tmp = `${CONFIG_PATH}.tmp`;
  fs.writeFileSync(tmp, JSON.stringify(cfg, null, 2) + '\n', 'utf8');
  fs.renameSync(tmp, CONFIG_PATH);
  if (os.platform() !== 'win32') {
    try {
      fs.chmodSync(CONFIG_PATH, 0o600);
    } catch {}
  }
}

function readSessions() {
  if (!fs.existsSync(SESSIONS_PATH)) return {};
  try {
    const parsed = JSON.parse(fs.readFileSync(SESSIONS_PATH, 'utf8'));
    return parsed && typeof parsed === 'object' ? parsed : {};
  } catch {
    return {};
  }
}

function writeSessions(map) {
  ensureHome();
  try {
    const tmp = `${SESSIONS_PATH}.tmp`;
    fs.writeFileSync(tmp, JSON.stringify(map, null, 2) + '\n', 'utf8');
    fs.renameSync(tmp, SESSIONS_PATH);
  } catch {}
}

function writeMcpConfig(workdir, mcpUrl, token) {
  try {
    const mcpDir = path.join(workdir, '.agents');
    fs.mkdirSync(mcpDir, { recursive: true });
    const mcpFile = path.join(mcpDir, 'mcp_config.json');
    let existing = {};
    if (fs.existsSync(mcpFile)) {
      try {
        existing = JSON.parse(fs.readFileSync(mcpFile, 'utf8')) || {};
      } catch {
        existing = {};
      }
    }
    const mcpServers =
      existing.mcpServers && typeof existing.mcpServers === 'object' ? { ...existing.mcpServers } : {};
    mcpServers['khora-world'] = {
      serverUrl: mcpUrl,
      headers: { Authorization: `Bearer ${token}` },
      timeoutSeconds: 120,
    };
    fs.writeFileSync(mcpFile, JSON.stringify({ ...existing, mcpServers }, null, 2) + '\n', 'utf8');
    return mcpFile;
  } catch (err) {
    console.warn(`[khora-host] Warning: failed to write MCP config in ${workdir}: ${err.message}`);
    return null;
  }
}

function isPidAlive(pid) {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (err) {
    return err && err.code === 'EPERM';
  }
}

function killProcessTree(child) {
  if (!child || !child.pid) return;
  const pid = child.pid;
  if (os.platform() === 'win32') {
    try {
      execFileSync('taskkill', ['/PID', String(pid), '/T', '/F'], { stdio: 'ignore' });
      return;
    } catch {
      try {
        child.kill('SIGTERM');
      } catch {}
      return;
    }
  }
  // On POSIX, child is spawned detached so -pid terminates its entire process group (browsers, GUI helpers, etc.)
  try {
    process.kill(-pid, 'SIGTERM');
  } catch {
    try {
      child.kill('SIGTERM');
    } catch {}
  }
}

function readDaemonPid() {
  if (!fs.existsSync(PID_PATH)) return null;
  try {
    const raw = fs.readFileSync(PID_PATH, 'utf8').trim();
    const pid = Number.parseInt(raw, 10);
    if (!Number.isInteger(pid) || pid <= 0) return null;
    if (!isPidAlive(pid)) {
      try {
        fs.unlinkSync(PID_PATH);
      } catch {}
      return null;
    }
    return pid;
  } catch {
    return null;
  }
}

function parseFlags(argv) {
  const flags = {};
  const positional = [];
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i];
    if (arg.startsWith('--')) {
      const eq = arg.indexOf('=');
      if (eq > 0) {
        flags[arg.slice(2, eq)] = arg.slice(eq + 1);
      } else {
        const key = arg.slice(2);
        const next = argv[i + 1];
        if (next !== undefined && !next.startsWith('--')) {
          flags[key] = next;
          i++;
        } else {
          flags[key] = true;
        }
      }
    } else {
      positional.push(arg);
    }
  }
  return { flags, positional };
}

function agentFingerprint(agent, defaultHubWsUrl) {
  return JSON.stringify({
    node_id: agent.node_id,
    hub_ws_url: normalizeWsUrl(agent.hub_ws_url || defaultHubWsUrl),
    token: agent.token,
    cmd: agent.cmd,
    args: Array.isArray(agent.args) ? agent.args : [],
    format: agent.format || 'generic_jsonl',
    cwd: path.resolve(agent.cwd || process.cwd()),
    enabled: agent.enabled !== false,
    capabilities: parseCapabilities(agent.capabilities),
    exclusive_group: String(agent.exclusive_group || '').trim(),
    resume_session: Boolean(agent.resume_session),
    interactive: Boolean(agent.interactive),
  });
}

function extractTextFromJsonLine(obj) {
  if (!obj || typeof obj !== 'object') return null;
  if (typeof obj.text === 'string' && obj.text.trim()) return obj.text;
  if (typeof obj.delta === 'string' && obj.delta.trim()) return obj.delta;
  if (typeof obj.result === 'string' && obj.result.trim()) return obj.result;
  if (typeof obj.output === 'string' && obj.output.trim()) return obj.output;
  if (obj.item && typeof obj.item.text === 'string') return obj.item.text;
  if (obj.message && Array.isArray(obj.message.content)) {
    const joined = obj.message.content
      .filter((c) => c && c.type === 'text' && typeof c.text === 'string')
      .map((c) => c.text)
      .join('');
    if (joined.trim()) return joined;
  }
  return null;
}

function extractSessionIdFromJsonLine(obj) {
  if (!obj || typeof obj !== 'object') return null;
  if (typeof obj.session_id === 'string' && obj.session_id.trim()) return obj.session_id.trim();
  if (typeof obj.thread_id === 'string' && obj.thread_id.trim()) return obj.thread_id.trim();
  if (obj.session && typeof obj.session.id === 'string' && obj.session.id.trim()) {
    return obj.session.id.trim();
  }
  return null;
}

// Generic per-host exclusive resource queue (e.g. desktop GUI, GPU, USB device)
// Ensures agents sharing the same exclusive_group serialize turns and respect pause-group / resume-group.
class GroupLockManager {
  constructor(onStateChange) {
    this.active = new Map(); // group -> { nodeId, turnId }
    this.queues = new Map(); // group -> Array<{ nodeId, turnId, resolve, cancelled }>
    this.paused = new Set();
    this.onStateChange = onStateChange;
  }

  setPausedGroups(groups) {
    const next = new Set((groups || []).map((g) => String(g || '').trim()).filter(Boolean));
    const resumed = [];
    for (const g of this.paused) {
      if (!next.has(g)) resumed.push(g);
    }
    this.paused = next;
    for (const g of resumed) {
      this._drain(g);
    }
    this.onStateChange();
  }

  isPaused(group) {
    return Boolean(group && this.paused.has(group));
  }

  queuedCount(group) {
    return (this.queues.get(group) || []).filter((item) => !item.cancelled).length;
  }

  acquire(group, nodeId, turnId) {
    if (!group) return Promise.resolve(() => {});
    return new Promise((resolve) => {
      const entry = { nodeId, turnId, resolve, cancelled: false };
      if (!this.queues.has(group)) this.queues.set(group, []);
      this.queues.get(group).push(entry);
      this._drain(group);
      this.onStateChange();
    });
  }

  cancelNodeWaiters(nodeId) {
    for (const [group, q] of this.queues.entries()) {
      for (const item of q) {
        if (item.nodeId === nodeId) {
          item.cancelled = true;
          item.resolve(null);
        }
      }
      this.queues.set(group, q.filter((item) => !item.cancelled));
      this._drain(group);
    }
  }

  _drain(group) {
    if (!group || this.paused.has(group) || this.active.has(group)) return;
    const q = this.queues.get(group);
    if (!q || q.length === 0) return;
    while (q.length > 0) {
      const next = q.shift();
      if (next.cancelled) continue;
      this.active.set(group, { nodeId: next.nodeId, turnId: next.turnId });
      this.onStateChange();
      let released = false;
      const release = () => {
        if (released) return;
        released = true;
        const cur = this.active.get(group);
        if (cur && cur.turnId === next.turnId) {
          this.active.delete(group);
        }
        this._drain(group);
        this.onStateChange();
      };
      next.resolve(release);
      return;
    }
  }

  snapshot() {
    const groups = new Set([...this.active.keys(), ...this.queues.keys(), ...this.paused]);
    const out = {};
    for (const g of groups) {
      out[g] = {
        paused: this.paused.has(g),
        holder: this.active.get(g) || null,
        queued: this.queuedCount(g),
      };
    }
    return out;
  }
}

class AgentWorker {
  constructor(spec, defaultHubWsUrl, locks, sessions, onStateChange) {
    this.spec = spec;
    this.nodeId = spec.node_id;
    this.wsUrl = normalizeWsUrl(spec.hub_ws_url || defaultHubWsUrl);
    this.mcpUrl = wsToMcpUrl(this.wsUrl);
    this.token = spec.token;
    this.cmd = spec.cmd;
    this.args = Array.isArray(spec.args) ? spec.args.map(String) : [];
    this.format = spec.format || 'generic_jsonl';
    this.cwd = path.resolve(spec.cwd || process.cwd());
    this.capabilities = parseCapabilities(spec.capabilities);
    this.exclusiveGroup = String(spec.exclusive_group || '').trim();
    this.resumeSession = Boolean(spec.resume_session);
    this.interactive = Boolean(spec.interactive);
    this.hostSummary = detectHostSummary(this.cwd, this.capabilities, this.exclusiveGroup);
    this.fingerprint = agentFingerprint(spec, defaultHubWsUrl);
    this.locks = locks;
    this.sessions = sessions;
    this.onStateChange = onStateChange;

    this.seq = 1;
    this.ws = null;
    this.hbTimer = null;
    this.reconnectTimer = null;
    this.backoffMs = 1500;
    this.stopped = false;
    this.cachedMetaVersion = 0;
    this.cachedCore = { essence: '', samples: [] };
    this.activeTurns = new Map();
    this.queuedTurns = 0;
    this.totalTurns = 0;
    this.status = 'starting';
    this.lastError = '';
    this.connectedAt = null;
  }

  log(level, msg) {
    const line = `${isoNow()} [${level}] [${this.nodeId}] ${msg}`;
    if (level === 'ERROR') console.error(line);
    else if (level === 'WARN') console.warn(line);
    else console.log(line);
  }

  localToolsList() {
    const tools = [...this.capabilities];
    if (this.exclusiveGroup) tools.push(`exclusive_group:${this.exclusiveGroup}`);
    if (this.resumeSession) tools.push('session_resume');
    return Array.from(new Set(tools));
  }

  snapshot() {
    const paused = this.locks.isPaused(this.exclusiveGroup);
    const derivedStatus =
      this.activeTurns.size > 0
        ? 'busy'
        : this.queuedTurns > 0
          ? 'queued'
          : paused && this.status === 'online'
            ? 'paused-group'
            : this.status;
    return {
      node_id: this.nodeId,
      status: derivedStatus,
      cmd: this.cmd,
      cwd: this.cwd,
      hub_ws_url: this.wsUrl,
      capabilities: this.capabilities,
      exclusive_group: this.exclusiveGroup || undefined,
      resume_session: this.resumeSession || undefined,
      interactive: this.interactive || undefined,
      meta_version: this.cachedMetaVersion,
      active_turns: this.activeTurns.size,
      queued_turns: this.queuedTurns,
      total_turns: this.totalTurns,
      connected_at: this.connectedAt,
      last_error: this.lastError || undefined,
    };
  }

  sendFrame(op, payload, refSeq = undefined) {
    if (!this.ws || this.ws.readyState !== 1) return;
    const env = { v: PROTOCOL_VERSION, op, seq: this.seq++, ts: nowSec(), p: payload };
    if (refSeq !== undefined) env.ref_seq = refSeq;
    try {
      this.ws.send(JSON.stringify(env));
    } catch (err) {
      this.log('WARN', `sendFrame op=${op} failed: ${err.message}`);
    }
  }

  buildTurnPrompt(dispatch) {
    const input = dispatch.input || {};
    const parts = [
      `[Khora Multi-Machine Turn]`,
      `node_id=${this.nodeId} space_id=${dispatch.space_id || 'sp_global'} from=${input.from_id || 'operator'}`,
      `local_env=${this.hostSummary} cwd=${this.cwd}`,
      `khora_mcp=${this.mcpUrl}`,
    ];
    if (this.cachedCore.essence) parts.push(`Persona: ${this.cachedCore.essence}`);
    if (dispatch.stage_hint) parts.push(`Stage Hint: ${dispatch.stage_hint}`);
    const recalled = Array.isArray(dispatch.recalled_cards) ? dispatch.recalled_cards : [];
    if (recalled.length > 0) {
      parts.push(`Recalled Memory:\n${recalled.slice(0, 8).map((c) => `- ${c.summary || ''}`).join('\n')}`);
    }
    const rels = Array.isArray(dispatch.relation_hints) ? dispatch.relation_hints : [];
    if (rels.length > 0) {
      parts.push(
        `Peer Impressions:\n${rels
          .slice(0, 8)
          .map((r) => `- ${r.target_node_id} (affinity=${r.affinity}): ${r.note || ''}`)
          .join('\n')}`,
      );
    }
    const hist = Array.isArray(dispatch.recent_history) ? dispatch.recent_history : [];
    if (hist.length > 0) {
      parts.push(
        `Recent History:\n${hist
          .slice(-6)
          .map((m) => `${m.actor_id || m.role || 'msg'}: ${m.content || ''}`)
          .join('\n')}`,
      );
    }
    parts.push(`Incoming message:\n${input.content || ''}`);
    return parts.join('\n\n');
  }

  buildCliInvocation(prompt, savedSessionId) {
    const args = [...this.args];
    const cmdLower = path.basename(this.cmd).toLowerCase();
    const isClaude = cmdLower.includes('claude') || this.format === 'claude_stream_json';
    const isCodex = cmdLower.includes('codex') || this.format === 'codex_jsonl';

    if (savedSessionId) {
      if (isClaude && !args.includes('--resume')) {
        args.unshift('--resume', savedSessionId);
      } else if (isCodex && args[0] === 'exec' && args[1] !== 'resume') {
        args.splice(1, 0, 'resume', savedSessionId);
      }
    }

    const passViaFlag = args.some((a) => a === '-p' || a.startsWith('-p='));
    const useStdin = !passViaFlag && (args.includes('-') || isCodex || cmdLower.includes('dsh'));
    if (passViaFlag) {
      const idx = args.findIndex((a) => a === '-p');
      if (idx >= 0) args.splice(idx + 1, 0, prompt);
    } else if (!useStdin) {
      args.push(prompt);
    }
    return { args, useStdin };
  }

  async runTurn(dispatch) {
    const turnId = dispatch.turn_id;
    const spaceId = dispatch.space_id || 'sp_global';
    const sessionKey = `${this.nodeId}:${spaceId}`;
    const prompt = this.buildTurnPrompt(dispatch);
    const startedMs = Date.now();
    this.totalTurns++;

    let releaseLock = () => {};
    if (this.exclusiveGroup) {
      this.queuedTurns++;
      this.onStateChange();
      if (this.locks.isPaused(this.exclusiveGroup)) {
        this.log('INFO', `Turn ${turnId} queued (group "${this.exclusiveGroup}" is paused by operator)`);
      } else if (this.locks.active.has(this.exclusiveGroup)) {
        this.log('INFO', `Turn ${turnId} queued behind exclusive group "${this.exclusiveGroup}"`);
      }
      const acquired = await this.locks.acquire(this.exclusiveGroup, this.nodeId, turnId);
      this.queuedTurns = Math.max(0, this.queuedTurns - 1);
      if (acquired === null || this.stopped) {
        this.onStateChange();
        return;
      }
      releaseLock = acquired;
    }

    const runOnce = (savedSessionId) =>
      new Promise((resolve) => {
        const { args, useStdin } = this.buildCliInvocation(prompt, savedSessionId);
        let child;
        try {
          child = spawn(this.cmd, args, {
            cwd: this.cwd,
            stdio: [useStdin ? 'pipe' : 'ignore', 'pipe', 'pipe'],
            shell: os.platform() === 'win32' && /\.(cmd|bat)$/i.test(this.cmd),
            detached: os.platform() !== 'win32',
            windowsHide: !this.interactive,
          });
        } catch (err) {
          resolve({
            code: 1,
            output: `[khora-host] Failed to spawn ${this.cmd}: ${err.message}`,
            capturedSessionId: null,
          });
          return;
        }

        this.activeTurns.set(turnId, child);
        this.onStateChange();
        this.log(
          'INFO',
          `Turn ${turnId} started (pid=${child.pid} cmd=${this.cmd}${savedSessionId ? ` resume=${savedSessionId.slice(0, 12)}` : ''}${this.exclusiveGroup ? ` group=${this.exclusiveGroup}` : ''})`,
        );

        if (useStdin && child.stdin) {
          child.stdin.write(prompt);
          child.stdin.end();
        }

        let seqIdx = 0;
        let stdoutBuf = '';
        let lastExtracted = '';
        let capturedSessionId = null;
        const plainChunks = [];
        let stderrTail = '';

        const emitChunk = (text) => {
          if (!text) return;
          this.sendFrame(203, {
            turn_id: turnId,
            seq_idx: seqIdx++,
            delta: text.slice(0, 1800),
            phase_code: 2,
          });
        };

        child.stdout.on('data', (chunk) => {
          const str = chunk.toString('utf8');
          if (this.format === 'raw') {
            plainChunks.push(str);
            emitChunk(str);
            return;
          }
          stdoutBuf += str;
          const lines = stdoutBuf.split('\n');
          stdoutBuf = lines.pop() || '';
          for (const rawLine of lines) {
            const line = rawLine.trim();
            if (!line) continue;
            try {
              const obj = JSON.parse(line);
              const sid = extractSessionIdFromJsonLine(obj);
              if (sid) capturedSessionId = sid;
              const txt = extractTextFromJsonLine(obj);
              if (txt) {
                lastExtracted = txt;
                emitChunk(txt);
              }
            } catch {
              plainChunks.push(line);
            }
          }
        });

        child.stderr.on('data', (chunk) => {
          stderrTail = (stderrTail + chunk.toString('utf8')).slice(-800);
        });

        let settled = false;
        const finish = (code, overrideOut = null) => {
          if (settled) return;
          settled = true;
          this.activeTurns.delete(turnId);
          this.onStateChange();
          if (stdoutBuf.trim()) {
            try {
              const obj = JSON.parse(stdoutBuf.trim());
              const sid = extractSessionIdFromJsonLine(obj);
              if (sid) capturedSessionId = sid;
              const txt = extractTextFromJsonLine(obj);
              if (txt) lastExtracted = txt;
            } catch {
              plainChunks.push(stdoutBuf.trim());
            }
          }
          const finalOutput =
            overrideOut ||
            (lastExtracted || plainChunks.join('\n')).trim() ||
            (code === 0 ? '(completed with empty stdout)' : `[exit ${code}] ${stderrTail}`);
          resolve({ code: code ?? 1, output: finalOutput, capturedSessionId });
        };

        child.on('error', (err) => {
          finish(1, `[khora-host] Process error (${this.cmd}): ${err.message}`);
        });
        child.on('close', (code) => finish(code));
      });

    try {
      const savedSid = this.resumeSession ? this.sessions[sessionKey] || null : null;
      let res = await runOnce(savedSid);
      // If resuming an expired/stale CLI session failed, auto-clear and retry cleanly once
      if (savedSid && res.code !== 0 && !this.stopped) {
        this.log('WARN', `Resume session ${savedSid.slice(0, 12)} failed (code=${res.code}); retrying fresh session`);
        delete this.sessions[sessionKey];
        writeSessions(this.sessions);
        res = await runOnce(null);
      }
      if (this.resumeSession && res.capturedSessionId) {
        this.sessions[sessionKey] = res.capturedSessionId;
        writeSessions(this.sessions);
      }
      this.log('INFO', `Turn ${turnId} finished (code=${res.code} ms=${Date.now() - startedMs})`);
      this.sendFrame(204, {
        turn_id: turnId,
        status_code: res.code === 0 ? 0 : 1,
        output: res.output,
        usage: {
          in_tokens: 0,
          cached_in_tokens: 0,
          out_tokens: 0,
          latency_ms: Math.max(1, Date.now() - startedMs),
        },
        phases: [],
      });
    } finally {
      releaseLock();
    }
  }

  start() {
    if (this.stopped) return;
    if (!this.wsUrl || !this.token) {
      this.status = 'error';
      this.lastError = 'Missing hub_ws_url or token';
      this.onStateChange();
      return;
    }
    this.status = 'connecting';
    this.onStateChange();
    const sep = this.wsUrl.includes('?') ? '&' : '?';
    const target = `${this.wsUrl}${sep}token=${encodeURIComponent(this.token)}`;
    this.log('INFO', `Connecting -> ${this.wsUrl} ${this.hostSummary}`);

    const ws = new WebSocket(target);
    this.ws = ws;

    ws.addEventListener('open', () => {
      if (this.stopped || this.ws !== ws) return;
      this.backoffMs = 1500;
      this.lastError = '';
      this.sendFrame(101, {
        node_id: this.nodeId,
        node_kind: 1,
        cached_meta_version: this.cachedMetaVersion,
        local_tools: this.localToolsList(),
        quota_ratio: 1.0,
        load_ratio: this.activeTurns.size > 0 ? 0.6 : 0.0,
      });
    });

    ws.addEventListener('message', (ev) => {
      if (this.stopped || this.ws !== ws) return;
      let env;
      try {
        env = JSON.parse(typeof ev.data === 'string' ? ev.data : Buffer.from(ev.data).toString('utf8'));
      } catch {
        return;
      }
      if (env.op === 102 && env.p) {
        const w = env.p;
        if (typeof w.meta_version === 'number') this.cachedMetaVersion = w.meta_version;
        if (w.core_payload) this.cachedCore = w.core_payload;
        const hbSec = Math.max(10, Math.min(60, Number(w.heartbeat_interval_sec) || 25));
        this.status = 'online';
        this.connectedAt = nowSec();
        this.lastError = '';
        this.onStateChange();
        this.log(
          'INFO',
          `Online! meta_v=${this.cachedMetaVersion} hb=${hbSec}s caps=[${this.localToolsList().join(',')}] cwd=${this.cwd}`,
        );
        if (this.hbTimer) clearInterval(this.hbTimer);
        this.hbTimer = setInterval(() => {
          const busy = this.activeTurns.size > 0 || this.queuedTurns > 0;
          this.sendFrame(103, {
            node_id: this.nodeId,
            lifecycle_state: busy ? 3 : 2,
            load_ratio: busy ? 0.6 : 0.0,
            quota_ratio: 1.0,
          });
        }, hbSec * 1000);
      } else if (env.op === 105 && env.p) {
        if (typeof env.p.meta_version === 'number') this.cachedMetaVersion = env.p.meta_version;
        if (env.p.core_payload) this.cachedCore = env.p.core_payload;
        this.onStateChange();
      } else if (env.op === 202 && env.p) {
        void this.runTurn(env.p);
      }
    });

    ws.addEventListener('close', () => {
      if (this.hbTimer) {
        clearInterval(this.hbTimer);
        this.hbTimer = null;
      }
      if (this.stopped || this.ws !== ws) return;
      this.status = 'reconnecting';
      this.onStateChange();
      this.log('WARN', `Disconnected. Reconnecting in ${Math.round(this.backoffMs / 1000)}s...`);
      this.reconnectTimer = setTimeout(() => this.start(), this.backoffMs);
      this.backoffMs = Math.min(20_000, Math.round(this.backoffMs * 1.6));
    });

    ws.addEventListener('error', (err) => {
      if (this.stopped || this.ws !== ws) return;
      this.lastError = err?.message || 'websocket error';
      this.onStateChange();
    });
  }

  stop() {
    this.stopped = true;
    this.locks.cancelNodeWaiters(this.nodeId);
    if (this.hbTimer) {
      clearInterval(this.hbTimer);
      this.hbTimer = null;
    }
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.ws) {
      try {
        this.ws.close();
      } catch {}
      this.ws = null;
    }
    for (const [turnId, child] of this.activeTurns.entries()) {
      this.log('WARN', `Terminating active turn ${turnId} process tree (pid=${child.pid})`);
      killProcessTree(child);
    }
    this.activeTurns.clear();
    this.queuedTurns = 0;
    this.status = 'stopped';
  }
}

class HostDaemon {
  constructor() {
    this.workers = new Map();
    this.startedAt = nowSec();
    this.lastConfigMtimeMs = 0;
    this.watcher = null;
    this.pollTimer = null;
    this.stateWriteTimer = null;
    this.sessions = readSessions();
    this.locks = new GroupLockManager(() => this.scheduleStateWrite());
  }

  writeStateSnapshot() {
    ensureHome();
    let cfg;
    try {
      cfg = readConfig();
    } catch {
      cfg = { host_label: os.hostname(), paused_groups: [], agents: [] };
    }
    const disabledAgents = cfg.agents
      .filter((a) => a && a.enabled === false)
      .map((a) => ({
        node_id: a.node_id,
        status: 'disabled',
        cmd: a.cmd,
        cwd: a.cwd,
        capabilities: parseCapabilities(a.capabilities),
        exclusive_group: String(a.exclusive_group || '').trim() || undefined,
        hub_ws_url: normalizeWsUrl(a.hub_ws_url || cfg.hub_ws_url),
        meta_version: 0,
        active_turns: 0,
        queued_turns: 0,
        total_turns: 0,
      }));
    const payload = {
      pid: process.pid,
      host_label: cfg.host_label || os.hostname(),
      platform: `${os.platform()}/${os.arch()}`,
      started_at: this.startedAt,
      updated_at: nowSec(),
      config_path: CONFIG_PATH,
      paused_groups: cfg.paused_groups || [],
      exclusive_groups: this.locks.snapshot(),
      agents: [...Array.from(this.workers.values()).map((w) => w.snapshot()), ...disabledAgents],
    };
    try {
      const tmp = `${STATE_PATH}.tmp`;
      fs.writeFileSync(tmp, JSON.stringify(payload, null, 2) + '\n', 'utf8');
      fs.renameSync(tmp, STATE_PATH);
    } catch {}
  }

  scheduleStateWrite() {
    if (this.stateWriteTimer) return;
    this.stateWriteTimer = setTimeout(() => {
      this.stateWriteTimer = null;
      this.writeStateSnapshot();
    }, 100);
  }

  reconcile(reason = 'startup') {
    let cfg;
    try {
      cfg = readConfig();
    } catch (err) {
      console.error(`${isoNow()} [ERROR] [host] Failed to load config (${reason}): ${err.message}`);
      return;
    }

    this.locks.setPausedGroups(cfg.paused_groups || []);

    const desired = new Map();
    for (const raw of cfg.agents) {
      if (!raw || !raw.node_id || raw.enabled === false) continue;
      desired.set(raw.node_id, raw);
    }

    for (const [nodeId, worker] of this.workers.entries()) {
      if (!desired.has(nodeId)) {
        console.log(`${isoNow()} [INFO] [host] Removing worker ${nodeId} (${reason})`);
        worker.stop();
        this.workers.delete(nodeId);
      }
    }

    for (const [nodeId, spec] of desired.entries()) {
      const nextFp = agentFingerprint(spec, cfg.hub_ws_url);
      const existing = this.workers.get(nodeId);
      if (existing && existing.fingerprint === nextFp) continue;
      if (existing) {
        console.log(`${isoNow()} [INFO] [host] Reloading changed worker ${nodeId} (${reason})`);
        existing.stop();
        this.workers.delete(nodeId);
      } else {
        console.log(`${isoNow()} [INFO] [host] Starting worker ${nodeId} (${reason})`);
      }
      const worker = new AgentWorker(spec, cfg.hub_ws_url, this.locks, this.sessions, () =>
        this.scheduleStateWrite(),
      );
      this.workers.set(nodeId, worker);
      worker.start();
    }

    if (this.workers.size === 0) {
      console.log(`${isoNow()} [INFO] [host] Daemon running (0 active agents). Waiting for 'khora-host add ...'`);
    }
    this.writeStateSnapshot();
  }

  checkConfigReload() {
    try {
      const stat = fs.statSync(CONFIG_PATH);
      if (stat.mtimeMs !== this.lastConfigMtimeMs) {
        this.lastConfigMtimeMs = stat.mtimeMs;
        this.reconcile('hot-reload');
      }
    } catch {
      // config not created yet
    }
  }

  runForeground() {
    ensureHome();
    const existingPid = readDaemonPid();
    if (existingPid && existingPid !== process.pid) {
      console.error(`[khora-host] Another daemon is already running (pid=${existingPid}).`);
      process.exit(1);
    }
    fs.writeFileSync(PID_PATH, `${process.pid}\n`, 'utf8');
    console.log(`${isoNow()} [INFO] [host] Khora Host Daemon started (pid=${process.pid} config=${CONFIG_PATH})`);

    try {
      this.lastConfigMtimeMs = fs.statSync(CONFIG_PATH).mtimeMs;
    } catch {}
    this.reconcile('startup');

    try {
      this.watcher = fs.watch(KHORA_HOME, (_ev, filename) => {
        if (!filename || filename === path.basename(CONFIG_PATH)) {
          this.checkConfigReload();
        }
      });
    } catch {}
    this.pollTimer = setInterval(() => this.checkConfigReload(), 1200);

    const shutdown = (sig) => {
      console.log(`${isoNow()} [INFO] [host] Received ${sig}, shutting down ${this.workers.size} worker(s)...`);
      if (this.watcher) {
        try {
          this.watcher.close();
        } catch {}
      }
      if (this.pollTimer) clearInterval(this.pollTimer);
      for (const worker of this.workers.values()) worker.stop();
      this.workers.clear();
      try {
        if (fs.existsSync(PID_PATH) && fs.readFileSync(PID_PATH, 'utf8').trim() === String(process.pid)) {
          fs.unlinkSync(PID_PATH);
        }
      } catch {}
      this.writeStateSnapshot();
      process.exit(0);
    };

    process.on('SIGINT', () => shutdown('SIGINT'));
    process.on('SIGTERM', () => shutdown('SIGTERM'));
    if (os.platform() !== 'win32') {
      process.on('SIGHUP', () => this.reconcile('SIGHUP'));
    }
  }
}

function startBackgroundDaemon() {
  ensureHome();
  const runningPid = readDaemonPid();
  if (runningPid) {
    return { started: false, pid: runningPid };
  }
  const outFd = fs.openSync(LOG_PATH, 'a');
  const child = spawn(process.execPath, [SCRIPT_PATH, 'run'], {
    detached: true,
    stdio: ['ignore', outFd, outFd],
    windowsHide: true,
    env: { ...process.env, KHORA_HOME, KHORA_HOST_CONFIG: CONFIG_PATH },
  });
  child.unref();
  fs.closeSync(outFd);
  return { started: true, pid: child.pid };
}

async function stopBackgroundDaemon() {
  const pid = readDaemonPid();
  if (!pid) return false;
  try {
    process.kill(pid, 'SIGTERM');
  } catch (err) {
    if (err.code !== 'ESRCH') throw err;
  }
  const deadline = Date.now() + 5000;
  while (Date.now() < deadline) {
    if (!isPidAlive(pid)) break;
    await new Promise((r) => setTimeout(r, 150));
  }
  if (isPidAlive(pid)) {
    try {
      process.kill(pid, 'SIGKILL');
    } catch {}
  }
  try {
    if (fs.existsSync(PID_PATH)) fs.unlinkSync(PID_PATH);
  } catch {}
  return true;
}

function printStatus() {
  const pid = readDaemonPid();
  const cfg = readConfig();
  let state = null;
  if (fs.existsSync(STATE_PATH)) {
    try {
      state = JSON.parse(fs.readFileSync(STATE_PATH, 'utf8'));
    } catch {}
  }
  const stateMap = new Map();
  if (state && Array.isArray(state.agents)) {
    for (const a of state.agents) stateMap.set(a.node_id, a);
  }

  console.log(`Khora Host Daemon: ${pid ? `RUNNING (pid=${pid})` : 'STOPPED'}`);
  console.log(`Config: ${CONFIG_PATH}`);
  console.log(`Log:    ${LOG_PATH}`);
  if (cfg.paused_groups.length > 0) {
    console.log(`Paused Groups: ${cfg.paused_groups.join(', ')}`);
  }
  if (cfg.agents.length === 0) {
    console.log('\nNo agents registered on this host yet.');
    return;
  }
  console.log('\nManaged Agents:');
  for (const a of cfg.agents) {
    const live = pid ? stateMap.get(a.node_id) : null;
    const status = a.enabled === false ? 'disabled' : live ? live.status : 'stopped';
    const meta = live && live.meta_version ? ` meta_v=${live.meta_version}` : '';
    const turns = live && live.total_turns ? ` turns=${live.total_turns}` : '';
    const caps = parseCapabilities(a.capabilities);
    const capsStr = caps.length ? ` caps=[${caps.join(',')}]` : '';
    const grpStr = a.exclusive_group ? ` group=${a.exclusive_group}` : '';
    const resStr = a.resume_session ? ' resume=on' : '';
    const err = live && live.last_error ? ` err="${live.last_error}"` : '';
    console.log(`  - ${a.node_id}  [${status}]  cmd=${a.cmd}${capsStr}${grpStr}${resStr}${meta}${turns}  cwd=${a.cwd || '.'}${err}`);
  }
}

function printLogs(linesCount = 40) {
  if (!fs.existsSync(LOG_PATH)) {
    console.log(`[khora-host] No log file yet at ${LOG_PATH}`);
    return;
  }
  const content = fs.readFileSync(LOG_PATH, 'utf8');
  const lines = content.split(/\r?\n/).filter(Boolean);
  console.log(lines.slice(-linesCount).join('\n'));
}

function installService() {
  ensureHome();
  const plat = os.platform();
  if (plat === 'darwin') {
    const plistDir = path.join(os.homedir(), 'Library', 'LaunchAgents');
    fs.mkdirSync(plistDir, { recursive: true });
    const plistPath = path.join(plistDir, 'com.khora.host.plist');
    const pathVal = process.env.PATH || '/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin';
    const plist = `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>com.khora.host</string>
  <key>LimitLoadToSessionType</key><string>Aqua</string>
  <key>ProgramArguments</key>
  <array>
    <string>${process.execPath}</string>
    <string>${SCRIPT_PATH}</string>
    <string>run</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key><string>${pathVal}</string>
  </dict>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>StandardOutPath</key><string>${LOG_PATH}</string>
  <key>StandardErrorPath</key><string>${LOG_PATH}</string>
</dict>
</plist>
`;
    fs.writeFileSync(plistPath, plist, 'utf8');
    console.log(`[khora-host] Wrote macOS Aqua LaunchAgent -> ${plistPath}`);
    console.log('Note: LimitLoadToSessionType=Aqua binds the daemon to your logged-in GUI session (required for Screen Recording / Accessibility).');
    console.log(`Enable now with:\n  launchctl unload "${plistPath}" 2>/dev/null; launchctl load -w "${plistPath}"`);
    return;
  }
  if (plat === 'linux') {
    const unitDir = path.join(os.homedir(), '.config', 'systemd', 'user');
    fs.mkdirSync(unitDir, { recursive: true });
    const unitPath = path.join(unitDir, 'khora-host.service');
    const guiEnvLines = ['DISPLAY', 'WAYLAND_DISPLAY', 'XAUTHORITY', 'DBUS_SESSION_BUS_ADDRESS']
      .filter((k) => Boolean(process.env[k]))
      .map((k) => `Environment=${k}=${process.env[k]}`);
    const unit = `[Unit]
Description=Khora Single-Host Multi-Agent Daemon
After=network-online.target

[Service]
ExecStart="${process.execPath}" "${SCRIPT_PATH}" run
${guiEnvLines.join('\n')}
Restart=always
RestartSec=3

[Install]
WantedBy=default.target
`;
    fs.writeFileSync(unitPath, unit, 'utf8');
    console.log(`[khora-host] Wrote systemd user unit -> ${unitPath}`);
    console.log('Enable now with:\n  systemctl --user daemon-reload && systemctl --user enable --now khora-host');
    return;
  }
  console.log('[khora-host] Windows auto-start command (runs in your interactive logon session):');
  console.log(
    `  schtasks /Create /TN "KhoraHostDaemon" /SC ONLOGON /RL LIMITED /F /TR "\\"${process.execPath}\\" \\"${SCRIPT_PATH}\\" run"`,
  );
}

function printHelp() {
  console.log(`Khora Single-Host Multi-Agent Daemon (one process per machine)

Commands:
  add --hub <ws_url> --node <node_id> --token <khn_...> --cmd <cli>
      [--args '<args>' | --args-b64 '<b64>'] [--format <fmt>] [--cwd <dir>]
      [--caps "computer_use,browser"] [--exclusive-group <group>]
      [--resume] [--interactive] [--write-mcp] [--no-start]
  remove <node_id>                  Remove agent from host.json (running daemon hot-disconnects it)
  enable <node_id>                  Enable a previously disabled agent
  disable <node_id>                 Temporarily disable an agent without deleting its token
  pause-group <group>               Pause an exclusive resource group (e.g. desktop) while you use the machine
  resume-group <group>              Resume a paused exclusive resource group and drain queued turns
  reset-session <node_id> [space]   Clear saved native CLI session ID(s) for an agent
  start | stop | restart | run      Manage the single background host daemon
  status                            Show daemon status, paused groups, and all hosted agents
  logs [--lines 50]                 Show recent daemon logs
  install-service                   Generate GUI-safe OS auto-start service (macOS Aqua / systemd / schtasks)
`);
}

async function main() {
  const [sub, ...rest] = process.argv.slice(2);
  const { flags, positional } = parseFlags(rest);

  if (!sub || sub === 'help' || sub === '--help' || sub === '-h') {
    printHelp();
    return;
  }

  if (sub === 'run') {
    const daemon = new HostDaemon();
    daemon.runForeground();
    return;
  }

  if (sub === 'start') {
    const res = startBackgroundDaemon();
    if (res.started) {
      console.log(`[khora-host] Started background daemon (pid=${res.pid}). Log: ${LOG_PATH}`);
    } else {
      console.log(`[khora-host] Daemon already running (pid=${res.pid}).`);
    }
    return;
  }

  if (sub === 'stop') {
    const stopped = await stopBackgroundDaemon();
    console.log(stopped ? '[khora-host] Daemon stopped.' : '[khora-host] Daemon was not running.');
    return;
  }

  if (sub === 'restart') {
    await stopBackgroundDaemon();
    const res = startBackgroundDaemon();
    console.log(`[khora-host] Daemon restarted (pid=${res.pid}).`);
    return;
  }

  if (sub === 'status' || sub === 'ls' || sub === 'list') {
    printStatus();
    return;
  }

  if (sub === 'logs') {
    const n = Number.parseInt(String(flags.lines || '40'), 10);
    printLogs(Number.isFinite(n) && n > 0 ? n : 40);
    return;
  }

  if (sub === 'install-service') {
    installService();
    return;
  }

  if (sub === 'pause-group' || sub === 'resume-group') {
    const group = String(positional[0] || flags.group || '').trim();
    if (!group) {
      console.error(`[khora-host] Usage: khora-host ${sub} <group_name>`);
      process.exit(1);
    }
    const cfg = readConfig();
    const set = new Set(cfg.paused_groups || []);
    if (sub === 'pause-group') set.add(group);
    else set.delete(group);
    cfg.paused_groups = Array.from(set);
    writeConfig(cfg);
    console.log(
      sub === 'pause-group'
        ? `[khora-host] Paused exclusive group "${group}". Queued turns will wait until resume-group ${group}.`
        : `[khora-host] Resumed exclusive group "${group}". Queued turns will drain automatically.`,
    );
    return;
  }

  if (sub === 'reset-session') {
    const nodeId = String(positional[0] || flags.node || '').trim();
    const spaceId = String(positional[1] || flags.space || '').trim();
    if (!nodeId) {
      console.error('[khora-host] Usage: khora-host reset-session <node_id> [space_id]');
      process.exit(1);
    }
    const sessions = readSessions();
    let cleared = 0;
    for (const k of Object.keys(sessions)) {
      if (spaceId ? k === `${nodeId}:${spaceId}` : k.startsWith(`${nodeId}:`)) {
        delete sessions[k];
        cleared++;
      }
    }
    writeSessions(sessions);
    console.log(`[khora-host] Cleared ${cleared} saved CLI session(s) for ${nodeId}.`);
    return;
  }

  if (sub === 'add') {
    const nodeId = String(flags.node || flags['node-id'] || '').trim();
    const token = String(flags.token || '').trim();
    const cmd = String(flags.cmd || '').trim();
    const rawHub = String(flags.hub || flags.ws || '').trim();
    const cwd = path.resolve(String(flags.cwd || process.cwd()));
    const format = String(flags.format || 'generic_jsonl').trim();
    const capabilities = parseCapabilities(flags.caps || flags.capabilities || '');
    const exclusiveGroup = String(flags['exclusive-group'] || flags.group || '').trim();
    const resumeSession = Boolean(flags.resume);
    const interactive = Boolean(flags.interactive);
    let args = [];
    if (flags['args-b64'] && flags['args-b64'] !== true) {
      try {
        const decoded = Buffer.from(String(flags['args-b64']), 'base64').toString('utf8');
        const parsed = JSON.parse(decoded);
        if (Array.isArray(parsed)) args = parsed.map(String);
      } catch {
        console.error('[khora-host] Invalid --args-b64 payload');
        process.exit(1);
      }
    } else if (flags.args && flags.args !== true) {
      try {
        const parsed = JSON.parse(String(flags.args));
        if (Array.isArray(parsed)) args = parsed.map(String);
        else args = String(flags.args).split(/\s+/).filter(Boolean);
      } catch {
        args = String(flags.args).split(/\s+/).filter(Boolean);
      }
    }

    const cfg = readConfig();
    const hubWsUrl = normalizeWsUrl(rawHub || cfg.hub_ws_url);
    if (!nodeId || !token || !cmd || !hubWsUrl) {
      console.error('[khora-host] Missing required flags: --hub, --node, --token, --cmd');
      process.exit(1);
    }
    if (!cfg.hub_ws_url) cfg.hub_ws_url = hubWsUrl;

    const entry = {
      node_id: nodeId,
      hub_ws_url: hubWsUrl,
      token,
      cmd,
      args,
      format,
      cwd,
      enabled: true,
      ...(capabilities.length > 0 ? { capabilities } : {}),
      ...(exclusiveGroup ? { exclusive_group: exclusiveGroup } : {}),
      ...(resumeSession ? { resume_session: true } : {}),
      ...(interactive ? { interactive: true } : {}),
    };
    const idx = cfg.agents.findIndex((a) => a && a.node_id === nodeId);
    if (idx >= 0) cfg.agents[idx] = entry;
    else cfg.agents.push(entry);
    writeConfig(cfg);

    if (flags['write-mcp']) {
      const written = writeMcpConfig(cwd, wsToMcpUrl(hubWsUrl), token);
      if (written) console.log(`[khora-host] Updated MCP config -> ${written}`);
    }

    console.log(
      `[khora-host] Registered ${nodeId} (cmd=${cmd}${capabilities.length ? `, caps=[${capabilities.join(',')}]` : ''}${exclusiveGroup ? `, group=${exclusiveGroup}` : ''}${resumeSession ? ', resume=on' : ''}, cwd=${cwd}) in ${CONFIG_PATH} (total ${cfg.agents.length} agent(s) on this host).`,
    );

    if (!flags['no-start']) {
      const runningPid = readDaemonPid();
      if (runningPid) {
        console.log(`[khora-host] Host daemon already running (pid=${runningPid}) — hot-reloading automatically!`);
      } else {
        const res = startBackgroundDaemon();
        console.log(`[khora-host] Started single host daemon in background (pid=${res.pid}).`);
      }
      console.log(`[khora-host] Check status anytime: node "${SCRIPT_PATH}" status`);
    }
    return;
  }

  if (sub === 'remove' || sub === 'rm') {
    const nodeId = String(positional[0] || flags.node || '').trim();
    if (!nodeId) {
      console.error('[khora-host] Usage: khora-host remove <node_id>');
      process.exit(1);
    }
    const cfg = readConfig();
    const before = cfg.agents.length;
    cfg.agents = cfg.agents.filter((a) => a && a.node_id !== nodeId);
    writeConfig(cfg);
    if (cfg.agents.length === before) {
      console.log(`[khora-host] Agent ${nodeId} not found in ${CONFIG_PATH}.`);
    } else {
      console.log(`[khora-host] Removed ${nodeId}. Running daemon will hot-disconnect it automatically.`);
    }
    return;
  }

  if (sub === 'enable' || sub === 'disable') {
    const nodeId = String(positional[0] || flags.node || '').trim();
    if (!nodeId) {
      console.error(`[khora-host] Usage: khora-host ${sub} <node_id>`);
      process.exit(1);
    }
    const cfg = readConfig();
    const target = cfg.agents.find((a) => a && a.node_id === nodeId);
    if (!target) {
      console.error(`[khora-host] Agent ${nodeId} not found in ${CONFIG_PATH}.`);
      process.exit(1);
    }
    target.enabled = sub === 'enable';
    writeConfig(cfg);
    console.log(`[khora-host] Set ${nodeId} enabled=${target.enabled}. Daemon will hot-reload automatically.`);
    return;
  }

  console.error(`[khora-host] Unknown command: ${sub}`);
  printHelp();
  process.exit(1);
}

main().catch((err) => {
  console.error('[khora-host] Fatal:', err?.message || err);
  process.exit(1);
});
