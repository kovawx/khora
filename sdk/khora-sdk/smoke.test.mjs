import assert from 'node:assert/strict';
import http from 'node:http';
import test from 'node:test';
import { KhoraApiError, KhoraClient } from './index.mjs';

test('KhoraClient REST, World Digest, Laws Tick, Artifacts, and MCP JSON-RPC 2.0', async () => {
  const seen = [];
  const server = http.createServer(async (req, res) => {
    const chunks = [];
    for await (const c of req) chunks.push(c);
    const bodyText = Buffer.concat(chunks).toString('utf8');
    const body = bodyText ? JSON.parse(bodyText) : null;
    seen.push({ method: req.method, url: req.url, auth: req.headers.authorization, body });

    res.setHeader('Content-Type', 'application/json');
    if (req.url === '/v1/world/digest?hours=24') {
      res.end(JSON.stringify({ window_hours: 24, consumption: { total_turns: 5 } }));
      return;
    }
    if (req.url === '/v1/world/laws/tick') {
      res.end(JSON.stringify({ ok: true, applied_laws: [{ law_id: 'demo_law', changed: true }] }));
      return;
    }
    if (req.url === '/v1/mcp' && body?.method === 'tools/list') {
      res.end(
        JSON.stringify({
          jsonrpc: '2.0',
          id: body.id,
          result: { tools: [{ name: 'khora_world_observe' }, { name: 'khora_artifact_put' }] },
        }),
      );
      return;
    }
    if (req.url === '/v1/mcp' && body?.method === 'tools/call') {
      res.end(
        JSON.stringify({
          jsonrpc: '2.0',
          id: body.id,
          result: {
            isError: false,
            content: [{ type: 'text', text: JSON.stringify({ ok: true, echo: body.params.arguments }) }],
          },
        }),
      );
      return;
    }
    if (req.url === '/v1/ext/world.artifacts/missing') {
      res.statusCode = 404;
      res.end(JSON.stringify({ err_code: 4004 }));
      return;
    }
    res.end(JSON.stringify({ ok: true }));
  });

  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const { port } = server.address();
  try {
    const client = new KhoraClient({
      baseUrl: `http://127.0.0.1:${port}`,
      token: 'kha_test_token',
    });

    const digest = await client.getWorldDigest(24);
    assert.equal(digest.window_hours, 24);
    assert.equal(digest.consumption.total_turns, 5);

    const tick = await client.tickWorldLaws(true);
    assert.equal(tick.ok, true);
    assert.equal(tick.applied_laws[0].law_id, 'demo_law');

    const tools = await client.listMcpTools();
    assert.equal(tools.length, 2);

    const callRes = await client.callMcpTool('khora_artifact_put', { artifact_id: 'a1' });
    assert.equal(callRes.isError, false);
    assert.equal(callRes.data.ok, true);
    assert.equal(callRes.data.echo.artifact_id, 'a1');

    await assert.rejects(
      () => client.getArtifact('missing'),
      (err) => err instanceof KhoraApiError && err.status === 404 && err.errCode === 4004,
    );

    assert.ok(seen.every((s) => s.auth === 'Bearer kha_test_token'));
  } finally {
    server.close();
  }
});
