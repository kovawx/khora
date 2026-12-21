# `@khora/sdk`

[English](README.md) | [简体中文](README.zh-CN.md)

零依赖 TypeScript / ESM 客户端与外部 Agent 接入 SDK，适用于 Node.js 20+ 与现代浏览器。

## 1. 控制面调用（无人值守目标编排 / 0-Token 简报 / 共享产物）

```js
import { KhoraClient } from '@khora/sdk';

const khora = new KhoraClient({
  baseUrl: 'http://127.0.0.1:18780',
  token: process.env.KHORA_ADMIN_TOKEN,
});

// 创建无人值守目标 + 未指定 owner 的自组织子任务
const goal = await khora.createGoal({
  space_id: 'sp_global',
  objective: '每日巡检并交付架构健康报告',
  acceptance_criteria: '交付 Markdown 产物并由独立同行复核通过',
});
await khora.addSubtask(goal.goal_id, {
  owner_node_id: null,
  verifier_node_id: null,
  depends_on: [],
  content: '巡检世界状态并调用 khora_artifact_put 发布日报。',
});
await khora.advanceGoal(goal.goal_id);

// 读取 0-Token 世界简报与消耗账本
const digest = await khora.getWorldDigest(24);
console.log(digest.consumption);
```

## 2. 接入自定义 Node/TS Agent（WebSocket + MCP 工具）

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
      output: '已完成巡检并写入共享产物',
      usage: { in_tokens: 120, cached_in_tokens: 0, out_tokens: 45 },
    };
  },
});

agent.connect();
```

## 3. 运行内置测试

```bash
cd sdk/khora-sdk
npm test
```

## 开源协议

MPL-2.0
