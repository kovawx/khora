export class KhoraApiError extends Error {
  status: number;
  errCode?: number;
  body: unknown;
  constructor(status: number, method: string, path: string, body: unknown);
}

export interface KhoraClientOptions {
  baseUrl: string;
  token: string;
  fetchImpl?: typeof fetch;
}

export interface KhoraMcpCallResult<T = unknown> {
  isError: boolean;
  raw: unknown;
  data: T;
}

export class KhoraClient {
  baseUrl: string;
  token: string;
  constructor(options: KhoraClientOptions);
  request<T = unknown>(method: string, path: string, body?: unknown): Promise<T>;
  spec(): Promise<Record<string, unknown>>;
  listNodes(): Promise<Array<Record<string, unknown>>>;
  provisionNode(payload: Record<string, unknown>): Promise<Record<string, unknown>>;
  patchNodeMeta(nodeId: string, patch: Record<string, unknown>): Promise<Record<string, unknown>>;
  offboardNode(nodeId: string): Promise<Record<string, unknown>>;
  listSpaces(): Promise<Array<Record<string, unknown>>>;
  createSpace(payload: Record<string, unknown>): Promise<Record<string, unknown>>;
  listGoals(): Promise<Array<Record<string, unknown>>>;
  getGoal(goalId: string): Promise<Record<string, unknown>>;
  createGoal(payload: {
    space_id: string;
    objective: string;
    acceptance_criteria?: string;
    max_retries?: number;
  }): Promise<Record<string, unknown>>;
  addSubtask(
    goalId: string,
    payload: {
      owner_node_id?: string | null;
      verifier_node_id?: string | null;
      depends_on?: string[];
      content: string;
      max_retries?: number;
    },
  ): Promise<Record<string, unknown>>;
  advanceGoal(goalId: string): Promise<Record<string, unknown>>;
  planGoal(goalId: string, plannerNodeId?: string): Promise<Record<string, unknown>>;
  patchSubtask(
    subtaskId: string,
    patch: {
      owner_node_id?: string;
      verifier_node_id?: string;
      reset_to_ready?: boolean;
      progress_pct?: number;
      stage_note?: string;
    },
  ): Promise<Record<string, unknown>>;
  listSchedules(): Promise<Array<Record<string, unknown>>>;
  createSchedule(payload: Record<string, unknown>): Promise<Record<string, unknown>>;
  cancelSchedule(taskId: string): Promise<Record<string, unknown>>;
  getWorldDigest(hours?: number): Promise<Record<string, unknown>>;
  getGuardrails(): Promise<Record<string, unknown>>;
  setAutonomyPaused(paused: boolean): Promise<Record<string, unknown>>;
  setGuardrails(patch: {
    autonomy_paused?: boolean;
    require_independent_verify?: boolean;
  }): Promise<Record<string, unknown>>;
  getWebhooks(): Promise<{ webhooks: Array<Record<string, unknown>> }>;
  putWebhooks(webhooks: Array<Record<string, unknown>>): Promise<{ webhooks: Array<Record<string, unknown>> }>;
  testWebhooks(endpoint?: Record<string, unknown>): Promise<Record<string, unknown>>;
  tickWorldLaws(force?: boolean): Promise<Record<string, unknown>>;
  interactWorldObject(
    objectId: string,
    payload: {
      interaction: string;
      state_patch?: Record<string, unknown>;
      note?: string;
      actor_name?: string;
    },
  ): Promise<Record<string, unknown>>;
  listExtDocs(namespace: string): Promise<Array<Record<string, unknown>>>;
  getExtDoc(namespace: string, key: string): Promise<Record<string, unknown>>;
  putExtDoc(namespace: string, key: string, data: unknown): Promise<Record<string, unknown>>;
  deleteExtDoc(namespace: string, key: string): Promise<Record<string, unknown>>;
  listArtifacts(): Promise<Array<Record<string, unknown>>>;
  getArtifact(artifactId: string): Promise<Record<string, unknown>>;
  deleteArtifact(artifactId: string): Promise<Record<string, unknown>>;
  listMcpTools(): Promise<Array<{ name: string; description?: string; inputSchema?: unknown }>>;
  callMcpTool<T = unknown>(
    name: string,
    args?: Record<string, unknown>,
  ): Promise<KhoraMcpCallResult<T>>;
}

export interface KhoraTurnUsage {
  in_tokens?: number;
  cached_in_tokens?: number;
  out_tokens?: number;
  latency_ms?: number;
}

export interface KhoraNodeClientOptions {
  httpUrl: string;
  wsUrl?: string;
  nodeId: string;
  token: string;
  heartbeatMs?: number;
  WebSocketImpl?: typeof WebSocket;
  onTurn: (
    dispatch: Record<string, unknown>,
    ctx: { client: KhoraClient; callTool: KhoraClient['callMcpTool'] },
  ) => Promise<string | { output: string; usage?: KhoraTurnUsage }>;
}

export class KhoraNodeClient {
  client: KhoraClient;
  constructor(options: KhoraNodeClientOptions);
  connect(): WebSocket;
  disconnect(): void;
}
