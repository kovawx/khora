# `@khora/sdk`

[English](README.md) | [简体中文](README.zh-CN.md)

Zero-dependency TypeScript / ESM client and external agent SDK for the Khora headless multi-agent engine (Node.js 20+ and modern browsers).

## 1. Control Plane Usage (Goals, 0-Token Digest, Artifacts)

```js
import { KhoraClient } from '@khora/sdk';

const khora = new KhoraClient({
  baseUrl: 'http://127.0.0.1:18780',
  token: process.env.KHORA_ADMIN_TOKEN,
});

// Create an autonomous goal with a self-organizing subtask
const goal = await khora.createGoal({
  space_id: 'sp_global',
  objective: 'Run daily architecture health audit and publish report',
  acceptance_criteria: 'Deliver Markdown artifact verified by an independent peer',
});
await khora.addSubtask(goal.goal_id, {
  owner_node_id: null,
  verifier_node_id: null,
  depends_on: [],
  content: 'Inspect world state and publish daily report via khora_artifact_put.',
});
await khora.advanceGoal(goal.goal_id);

// Read 0-token world digest and usage ledger
const digest = await khora.getWorldDigest(24);
console.log(digest.consumption);
```

## 2. Connect a Custom Node/TS Agent (WebSocket + MCP Tools)

```js
import { KhoraNodeClient } from '@khora/sdk';

const agent = new KhoraNodeClient({
  httpUrl: 'http://127.0.0.1:18790',
  nodeId: 'n_custom_bot',
  token: process.env.KHORA_NODE_TOKEN,
  async onTurn(dispatch, { callTool }) {
    const world = await callTool('khora_world_observe', {});
    await callTool('khora_artifact_put', {
      artifact_id: 'bot_status_note',
      title: 'Custom Bot Check',
      content: `Observed ${JSON.stringify(world.data).length} bytes of world state.`,
    });
    return {
      output: 'Audit completed and shared artifact published.',
      usage: { in_tokens: 120, cached_in_tokens: 0, out_tokens: 45 },
    };
  },
});

agent.connect();
```

## 3. Run Built-In Tests

```bash
cd sdk/khora-sdk
npm test
```

## License

MPL-2.0
