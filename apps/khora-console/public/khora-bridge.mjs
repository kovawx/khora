#!/usr/bin/env node
// Khora Zero-Compile Cross-Platform Agent Bridge (macOS / Linux / Windows · Node 20+)
// Connects any local CLI agent (codex, claude, gemini, agy, dsh, aider, custom) to khorad over /v1/ws/node.
//
// Quick start (run in your workspace directory on Mac, Linux, or Windows):
//   KHORA_HUB_WS_URL="ws://127.0.0.1:18790/v1/ws/node" \
//   KHORA_NODE_ID="n_codex_mac" \
//   KHORA_TOKEN="khn_..." \
//   KHORA_BACKEND_CMD="codex" \
//   KHORA_BACKEND_ARGS='["exec","--json","-"]' \
//   node ~/.khora-bridge.mjs

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const PROTOCOL_VERSION = 1;
const NODE_ID = (process.env.KHORA_NODE_ID || '').trim();
const TOKEN = (process.env.KHORA_TOKEN || '').trim();
const RAW_WS_URL = (process.env.KHORA_HUB_WS_URL || '').trim();
const RAW_HTTP_URL = (process.env.KHORA_HUB_URL || '').trim();
const BACKEND_CMD = (process.env.KHORA_BACKEND_CMD || '').trim();
const BACKEND_ARGS_RAW = (process.env.KHORA_BACKEND_ARGS || '[]').trim();
const BACKEND_FORMAT = (process.env.KHORA_BACKEND_FORMAT || 'generic_jsonl').trim();
const WORKDIR = path.resolve(process.env.KHORA_WORKDIR || process.cwd());
const WRITE_MCP = process.env.KHORA_WRITE_MCP === '1' || process.argv.includes('--write-mcp');

if (!NODE_ID || !TOKEN || (!RAW_WS_URL && !RAW_HTTP_URL) || !BACKEND_CMD) {
  console.error(
    '[khora-bridge] Missing required env vars: KHORA_NODE_ID, KHORA_TOKEN, KHORA_HUB_WS_URL (or KHORA_HUB_URL), KHORA_BACKEND_CMD',
  );
  process.exit(1);
}

let BACKEND_ARGS = [];
try {
  const parsed = JSON.parse(BACKEND_ARGS_RAW);
  if (Array.isArray(parsed)) BACKEND_ARGS = parsed.map(String);
} catch {
  BACKEND_ARGS = BACKEND_ARGS_RAW.split(/\s+/).filter(Boolean);
}

function resolveUrls() {
  let wsBase = RAW_WS_URL;
  if (!wsBase && RAW_HTTP_URL) {
    wsBase = RAW_HTTP_URL.replace(/^http:/i, 'ws:').replace(/^https:/i, 'wss:').replace(/\/+$/, '');
  }
  const wsUrl = wsBase.endsWith('/v1/ws/node') ? wsBase : `${wsBase.replace(/\/+$/, '')}/v1/ws/node`;
  const httpBase = wsUrl
    .replace(/\/v1\/ws\/node$/, '')
    .replace(/^ws:/i, 'http:')
    .replace(/^wss:/i, 'https:');
  return { wsUrl, httpBase, mcpUrl: `${httpBase}/v1/mcp` };
}

function detectHostContext() {
  const platMap = { darwin: 'macOS', win32: 'Windows', linux: 'Linux' };
  const osName = platMap[os.platform()] || os.platform();
  const host = os.hostname();
  const dirName = path.basename(WORKDIR);
  return {
    osName,
    arch: os.arch(),
    host,
    dirName,
    summary: `[Host: ${osName}/${os.arch()} (${host}) · Workdir: ${dirName}]`,
  };
}

const { wsUrl, mcpUrl } = resolveUrls();
const hostCtx = detectHostContext();

if (WRITE_MCP) {
  try {
    const mcpDir = path.join(WORKDIR, '.agents');
    fs.mkdirSync(mcpDir, { recursive: true });
    const mcpFile = path.join(mcpDir, 'mcp_config.json');
    fs.writeFileSync(
      mcpFile,
      JSON.stringify(
        {
          mcpServers: {
            'khora-world': {
              serverUrl: mcpUrl,
              headers: { Authorization: `Bearer ${TOKEN}` },
              timeoutSeconds: 120,
            },
          },
        },
        null,
        2,
      ),
      'utf8',
    );
    console.log(`[khora-bridge] Wrote MCP config -> ${mcpFile}`);
  } catch (err) {
    console.warn('[khora-bridge] Failed to write .agents/mcp_config.json:', err.message);
  }
}

let seq = 1;
let cachedCore = { essence: '', samples: [] };
let cachedMetaVersion = 0;

function nowSec() {
  return Math.floor(Date.now() / 1000);
}

function sendFrame(ws, op, payload, refSeq = undefined) {
  if (ws.readyState !== 1) return;
  const env = { v: PROTOCOL_VERSION, op, seq: seq++, ts: nowSec(), p: payload };
  if (refSeq !== undefined) env.ref_seq = refSeq;
  ws.send(JSON.stringify(env));
}

function buildTurnPrompt(dispatch) {
  const input = dispatch.input || {};
  const parts = [
    `[Khora Multi-Machine Turn]`,
    `node_id=${NODE_ID} space_id=${dispatch.space_id || 'sp_global'} from=${input.from_id || 'operator'}`,
    `local_env=${hostCtx.summary} cwd=${WORKDIR}`,
    `khora_mcp=${mcpUrl}`,
  ];
  if (cachedCore.essence) parts.push(`Persona: ${cachedCore.essence}`);
  if (dispatch.stage_hint) parts.push(`Stage Hint: ${dispatch.stage_hint}`);
  const recalled = Array.isArray(dispatch.recalled_cards) ? dispatch.recalled_cards : [];
  if (recalled.length > 0) {
    parts.push(
      `Recalled Memory:\n${recalled.slice(0, 8).map((c) => `- ${c.summary || ''}`).join('\n')}`,
    );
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

function runLocalCliTurn(ws, dispatch) {
  const turnId = dispatch.turn_id;
  const prompt = buildTurnPrompt(dispatch);
  const startedMs = Date.now();

  const args = [...BACKEND_ARGS];
  const passViaFlag = args.some((a) => a === '-p' || a.startsWith('-p='));
  const cmdLower = path.basename(BACKEND_CMD).toLowerCase();
  const useStdin = !passViaFlag && (args.includes('-') || cmdLower.includes('codex') || cmdLower.includes('dsh'));
  if (passViaFlag) {
    const idx = args.findIndex((a) => a === '-p');
    if (idx >= 0) args.splice(idx + 1, 0, prompt);
  } else if (!useStdin) {
    args.push(prompt);
  }

  let child;
  try {
    child = spawn(BACKEND_CMD, args, {
      cwd: WORKDIR,
      stdio: [useStdin ? 'pipe' : 'ignore', 'pipe', 'pipe'],
      shell: os.platform() === 'win32' && /\.(cmd|bat)$/i.test(BACKEND_CMD),
    });
  } catch (err) {
    sendFrame(ws, 204, {
      turn_id: turnId,
      status_code: 1,
      output: `[khora-bridge] Failed to spawn ${BACKEND_CMD}: ${err.message}`,
      usage: { in_tokens: 0, cached_in_tokens: 0, out_tokens: 0, latency_ms: Date.now() - startedMs },
      phases: [],
    });
    return;
  }

  if (useStdin && child.stdin) {
    child.stdin.write(prompt);
    child.stdin.end();
  }

  let seqIdx = 0;
  let stdoutBuf = '';
  let lastExtracted = '';
  const plainChunks = [];
  let stderrTail = '';

  const emitChunk = (text) => {
    if (!text) return;
    sendFrame(ws, 203, {
      turn_id: turnId,
      seq_idx: seqIdx++,
      delta: text.slice(0, 1800),
      phase_code: 2,
    });
  };

  child.stdout.on('data', (chunk) => {
    const str = chunk.toString('utf8');
    if (BACKEND_FORMAT === 'raw') {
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

  child.on('close', (code) => {
    if (stdoutBuf.trim()) {
      try {
        const obj = JSON.parse(stdoutBuf.trim());
        const txt = extractTextFromJsonLine(obj);
        if (txt) lastExtracted = txt;
      } catch {
        plainChunks.push(stdoutBuf.trim());
      }
    }
    const finalOutput =
      (lastExtracted || plainChunks.join('\n')).trim() ||
      (code === 0 ? '(completed with empty stdout)' : `[exit ${code}] ${stderrTail}`);
    sendFrame(ws, 204, {
      turn_id: turnId,
      status_code: code === 0 ? 0 : 1,
      output: finalOutput,
      usage: {
        in_tokens: 0,
        cached_in_tokens: 0,
        out_tokens: 0,
        latency_ms: Math.max(1, Date.now() - startedMs),
      },
      phases: [],
    });
  });
}

let backoffMs = 1500;

function connectLoop() {
  const sep = wsUrl.includes('?') ? '&' : '?';
  const target = `${wsUrl}${sep}token=${encodeURIComponent(TOKEN)}`;
  console.log(`[khora-bridge] Connecting ${NODE_ID} -> ${wsUrl} ${hostCtx.summary}`);

  const ws = new WebSocket(target);
  let hbTimer = null;

  ws.addEventListener('open', () => {
    backoffMs = 1500;
    sendFrame(ws, 101, {
      node_id: NODE_ID,
      node_kind: 1,
      cached_meta_version: cachedMetaVersion,
      local_tools: [],
      quota_ratio: 1.0,
      load_ratio: 0.0,
    });
  });

  ws.addEventListener('message', (ev) => {
    let env;
    try {
      env = JSON.parse(typeof ev.data === 'string' ? ev.data : Buffer.from(ev.data).toString('utf8'));
    } catch {
      return;
    }
    if (env.op === 102 && env.p) {
      const w = env.p;
      if (typeof w.meta_version === 'number') cachedMetaVersion = w.meta_version;
      if (w.core_payload) cachedCore = w.core_payload;
      const hbSec = Math.max(10, Math.min(60, Number(w.heartbeat_interval_sec) || 25));
      console.log(
        `[khora-bridge] Online! node=${NODE_ID} meta_v=${cachedMetaVersion} hb=${hbSec}s workdir=${WORKDIR}`,
      );
      if (hbTimer) clearInterval(hbTimer);
      hbTimer = setInterval(() => {
        sendFrame(ws, 103, {
          node_id: NODE_ID,
          lifecycle_state: 2,
          load_ratio: 0.0,
          quota_ratio: 1.0,
        });
      }, hbSec * 1000);
    } else if (env.op === 105 && env.p) {
      if (typeof env.p.meta_version === 'number') cachedMetaVersion = env.p.meta_version;
      if (env.p.core_payload) cachedCore = env.p.core_payload;
    } else if (env.op === 202 && env.p) {
      runLocalCliTurn(ws, env.p);
    }
  });

  ws.addEventListener('close', () => {
    if (hbTimer) clearInterval(hbTimer);
    console.warn(`[khora-bridge] Disconnected. Reconnecting in ${Math.round(backoffMs / 1000)}s...`);
    setTimeout(connectLoop, backoffMs);
    backoffMs = Math.min(20_000, Math.round(backoffMs * 1.6));
  });

  ws.addEventListener('error', (err) => {
    console.error('[khora-bridge] WS error:', err?.message || 'connection failed');
  });
}

connectLoop();
