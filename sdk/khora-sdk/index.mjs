/**
 * @khora/sdk — Zero-dependency ESM Client & External Agent SDK for Khora Hub.
 * Works natively in Node.js >= 20 and modern browsers (standard fetch + WebSocket).
 */

export class KhoraApiError extends Error {
  /**
   * @param {number} status
   * @param {string} method
   * @param {string} path
   * @param {unknown} body
   */
  constructor(status, method, path, body) {
    const errCode =
      body && typeof body === 'object' && 'err_code' in body ? body.err_code : undefined;
    super(
      `Khora API ${method} ${path} failed (${status}${errCode !== undefined ? `, err_code=${errCode}` : ''})`,
    );
    this.name = 'KhoraApiError';
    this.status = status;
    this.errCode = errCode;
    this.body = body;
  }
}

export class KhoraClient {
  /**
   * @param {{ baseUrl: string; token: string; fetchImpl?: typeof fetch }} options
   */
  constructor({ baseUrl, token, fetchImpl }) {
    if (!baseUrl) throw new Error('KhoraClient requires baseUrl');
    if (!token) throw new Error('KhoraClient requires token');
    this.baseUrl = baseUrl.replace(/\/+$/, '');
    this.token = token.trim();
    this.fetchImpl = fetchImpl ?? globalThis.fetch;
    this._rpcSeq = 1;
  }

  /**
   * @param {string} method
   * @param {string} path
   * @param {unknown} [body]
   */
  async request(method, path, body) {
    const res = await this.fetchImpl(`${this.baseUrl}${path}`, {
      method,
      headers: {
        Authorization: `Bearer ${this.token}`,
        'Content-Type': 'application/json',
      },
      body: body !== undefined ? JSON.stringify(body) : undefined,
    });
    const text = await res.text();
    let parsed = null;
    if (text) {
      try {
        parsed = JSON.parse(text);
      } catch {
        parsed = text;
      }
    }
    if (!res.ok) {
      throw new KhoraApiError(res.status, method, path, parsed);
    }
    return parsed;
  }

  // ---- Protocol & Fleet ----
  spec() {
    return this.request('GET', '/v1/spec');
  }
  listNodes() {
    return this.request('GET', '/v1/nodes');
  }
  provisionNode(payload) {
    return this.request('POST', '/v1/nodes/provision', payload);
  }
  patchNodeMeta(nodeId, patch) {
    return this.request('PATCH', `/v1/nodes/${encodeURIComponent(nodeId)}/meta`, patch);
  }
  offboardNode(nodeId) {
    return this.request('POST', `/v1/nodes/${encodeURIComponent(nodeId)}/offboard`, {});
  }

  // ---- Spaces ----
  listSpaces() {
    return this.request('GET', '/v1/spaces');
  }
  createSpace(payload) {
    return this.request('POST', '/v1/spaces', payload);
  }

  // ---- Unattended Goals & DAG ----
  listGoals() {
    return this.request('GET', '/v1/goals');
  }
  getGoal(goalId) {
    return this.request('GET', `/v1/goals/${encodeURIComponent(goalId)}`);
  }
  createGoal(payload) {
    return this.request('POST', '/v1/goals', payload);
  }
  addSubtask(goalId, payload) {
    return this.request('POST', `/v1/goals/${encodeURIComponent(goalId)}/subtasks`, payload);
  }
  advanceGoal(goalId) {
    return this.request('POST', `/v1/goals/${encodeURIComponent(goalId)}/advance`, {});
  }
  planGoal(goalId, plannerNodeId) {
    return this.request(
      'POST',
      `/v1/goals/${encodeURIComponent(goalId)}/plan`,
      plannerNodeId ? { planner_node_id: plannerNodeId } : {},
    );
  }
  patchSubtask(subtaskId, patch) {
    return this.request('PATCH', `/v1/subtasks/${encodeURIComponent(subtaskId)}`, patch);
  }

  // ---- Scheduled Tasks & Recurring Goals ----
  listSchedules() {
    return this.request('GET', '/v1/schedules');
  }
  createSchedule(payload) {
    return this.request('POST', '/v1/schedules', payload);
  }
  cancelSchedule(taskId) {
    return this.request('DELETE', `/v1/schedules/${encodeURIComponent(taskId)}`);
  }

  // ---- World Digest, Guardrails, Laws & Interactive Objects ----
  getWorldDigest(hours = 24) {
    return this.request('GET', `/v1/world/digest?hours=${Math.max(1, Math.round(hours))}`);
  }
  getGuardrails() {
    return this.request('GET', '/v1/world/guardrails');
  }
  setAutonomyPaused(paused) {
    return this.request('POST', '/v1/world/guardrails', { autonomy_paused: Boolean(paused) });
  }
  setGuardrails(patch) {
    return this.request('POST', '/v1/world/guardrails', patch);
  }
  getWebhooks() {
    return this.request('GET', '/v1/world/webhooks');
  }
  putWebhooks(webhooks) {
    return this.request('PUT', '/v1/world/webhooks', { webhooks });
  }
  testWebhooks(endpoint) {
    return this.request('POST', '/v1/world/webhooks/test', endpoint ? { endpoint } : {});
  }
  tickWorldLaws(force = false) {
    return this.request('POST', '/v1/world/laws/tick', { force: Boolean(force) });
  }
  interactWorldObject(objectId, payload) {
    return this.request(
      'POST',
      `/v1/world/objects/${encodeURIComponent(objectId)}/interact`,
      payload,
    );
  }

  // ---- Extension Docs & Cross-Host Shared Artifacts ----
  listExtDocs(namespace) {
    return this.request('GET', `/v1/ext/${encodeURIComponent(namespace)}`);
  }
  getExtDoc(namespace, key) {
    return this.request(
      'GET',
      `/v1/ext/${encodeURIComponent(namespace)}/${encodeURIComponent(key)}`,
    );
  }
  putExtDoc(namespace, key, data) {
    return this.request(
      'PUT',
      `/v1/ext/${encodeURIComponent(namespace)}/${encodeURIComponent(key)}`,
      { data },
    );
  }
  deleteExtDoc(namespace, key) {
    return this.request(
      'DELETE',
      `/v1/ext/${encodeURIComponent(namespace)}/${encodeURIComponent(key)}`,
    );
  }
  listArtifacts() {
    return this.listExtDocs('world.artifacts');
  }
  getArtifact(artifactId) {
    return this.getExtDoc('world.artifacts', artifactId);
  }
  deleteArtifact(artifactId) {
    return this.deleteExtDoc('world.artifacts', artifactId);
  }

  // ---- Native MCP JSON-RPC 2.0 (/v1/mcp) ----
  async listMcpTools() {
    const res = await this.request('POST', '/v1/mcp', {
      jsonrpc: '2.0',
      id: this._rpcSeq++,
      method: 'tools/list',
      params: {},
    });
    if (res?.error) {
      throw new Error(`MCP tools/list error: ${JSON.stringify(res.error)}`);
    }
    return res?.result?.tools ?? [];
  }

  async callMcpTool(name, args = {}) {
    const res = await this.request('POST', '/v1/mcp', {
      jsonrpc: '2.0',
      id: this._rpcSeq++,
      method: 'tools/call',
      params: { name, arguments: args },
    });
    if (res?.error) {
      throw new Error(`MCP tools/call(${name}) error: ${JSON.stringify(res.error)}`);
    }
    const text = res?.result?.content?.[0]?.text ?? '';
    let parsed = text;
    try {
      parsed = JSON.parse(text);
    } catch {
      // plain text result
    }
    return {
      isError: Boolean(res?.result?.isError),
      raw: res?.result,
      data: parsed,
    };
  }
}

/**
 * Lightweight WebSocket + MCP bridge for connecting any custom JS/TS Agent to Khora Hub.
 */
export class KhoraNodeClient {
  /**
   * @param {{
   *   httpUrl: string;
   *   wsUrl?: string;
   *   nodeId: string;
   *   token: string;
   *   heartbeatMs?: number;
   *   WebSocketImpl?: typeof WebSocket;
   *   onTurn: (dispatch: any, ctx: { client: KhoraClient; callTool: KhoraClient['callMcpTool'] }) => Promise<string | { output: string; usage?: { in_tokens?: number; cached_in_tokens?: number; out_tokens?: number; latency_ms?: number } }>;
   * }} options
   */
  constructor(options) {
    this.httpUrl = options.httpUrl.replace(/\/+$/, '');
    this.wsUrl =
      options.wsUrl ??
      `${this.httpUrl.replace(/^http/i, 'ws')}/v1/ws/node`;
    this.nodeId = options.nodeId;
    this.token = options.token.trim();
    this.heartbeatMs = options.heartbeatMs ?? 15_000;
    this.WebSocketImpl = options.WebSocketImpl ?? globalThis.WebSocket;
    this.onTurn = options.onTurn;
    this.client = new KhoraClient({ baseUrl: this.httpUrl, token: this.token });
    this._seq = 1;
    this._ws = null;
    this._hbTimer = null;
    this._stopped = false;
  }

  connect() {
    if (!this.WebSocketImpl) {
      throw new Error('No WebSocket implementation found (requires Node >= 22 or pass WebSocketImpl)');
    }
    this._stopped = false;
    const url = `${this.wsUrl}${this.wsUrl.includes('?') ? '&' : '?'}token=${encodeURIComponent(this.token)}`;
    const ws = new this.WebSocketImpl(url);
    this._ws = ws;

    ws.addEventListener('open', () => {
      this._send(101, { node_id: this.nodeId, cached_meta_version: 0 });
      this._hbTimer = setInterval(() => {
        if (ws.readyState === 1) {
          this._send(103, { node_id: this.nodeId, quota_ratio: 1.0 });
        }
      }, this.heartbeatMs);
    });

    ws.addEventListener('message', async (ev) => {
      let frame;
      try {
        frame = JSON.parse(typeof ev.data === 'string' ? ev.data : String(ev.data));
      } catch {
        return;
      }
      if (frame?.op === 202 && frame.p?.turn_id) {
        const started = Date.now();
        try {
          const result = await this.onTurn(frame.p, {
            client: this.client,
            callTool: (name, args) => this.client.callMcpTool(name, args),
          });
          const output = typeof result === 'string' ? result : result?.output ?? '';
          const u = typeof result === 'object' && result?.usage ? result.usage : {};
          this._send(204, {
            turn_id: frame.p.turn_id,
            status_code: 0,
            output,
            usage: {
              in_tokens: u.in_tokens ?? 0,
              cached_in_tokens: u.cached_in_tokens ?? 0,
              out_tokens: u.out_tokens ?? 0,
              latency_ms: u.latency_ms ?? Date.now() - started,
            },
            phases: [],
          });
        } catch (err) {
          this._send(204, {
            turn_id: frame.p.turn_id,
            status_code: 1,
            output: err instanceof Error ? err.message : String(err),
            usage: { in_tokens: 0, cached_in_tokens: 0, out_tokens: 0, latency_ms: Date.now() - started },
            phases: [],
          });
        }
      }
    });

    ws.addEventListener('close', () => {
      if (this._hbTimer) {
        clearInterval(this._hbTimer);
        this._hbTimer = null;
      }
    });

    return ws;
  }

  disconnect() {
    this._stopped = true;
    if (this._hbTimer) {
      clearInterval(this._hbTimer);
      this._hbTimer = null;
    }
    this._ws?.close();
    this._ws = null;
  }

  _send(op, p) {
    if (!this._ws || this._ws.readyState !== 1) return;
    this._ws.send(
      JSON.stringify({
        v: 1,
        op,
        seq: this._seq++,
        ts: Math.floor(Date.now() / 1000),
        p,
      }),
    );
  }
}
