import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import type { IncomingMessage, ServerResponse } from 'node:http';
import { defineConfig, type Plugin } from 'vite';
import react from '@vitejs/plugin-react-swc';

const CONFIG_DIR = path.dirname(fileURLToPath(import.meta.url));
const DEV_CACHE_DIR = path.resolve(CONFIG_DIR, '.khora-dev-cache');
const EXT_SEGMENT_RE = /^[A-Za-z0-9._-]{1,128}$/;
const MAX_DEV_SYNC_BODY_BYTES = 4 * 1024 * 1024; // 4 MiB safety cap

function sendJson(res: ServerResponse, status: number, payload: unknown): void {
  const body = JSON.stringify(payload);
  res.statusCode = status;
  res.setHeader('Content-Type', 'application/json; charset=utf-8');
  res.setHeader('Cache-Control', 'no-store');
  res.end(body);
}

function readRequestBody(req: IncomingMessage, maxBytes: number): Promise<string> {
  return new Promise((resolve, reject) => {
    const chunks: Buffer[] = [];
    let total = 0;
    let settled = false;

    req.on('data', (chunk: Buffer | string) => {
      if (settled) return;
      const buf = typeof chunk === 'string' ? Buffer.from(chunk) : chunk;
      total += buf.length;
      if (total > maxBytes) {
        settled = true;
        reject(Object.assign(new Error('Payload too large'), { statusCode: 413 }));
        req.destroy();
        return;
      }
      chunks.push(buf);
    });

    req.on('end', () => {
      if (settled) return;
      settled = true;
      resolve(Buffer.concat(chunks).toString('utf8'));
    });

    req.on('error', (err) => {
      if (settled) return;
      settled = true;
      reject(err);
    });
  });
}

async function atomicWriteJson(filePath: string, payload: unknown): Promise<void> {
  await fs.promises.mkdir(path.dirname(filePath), { recursive: true });
  const serialized = JSON.stringify(payload);
  const tmpPath = `${filePath}.${process.pid}.${Date.now()}.${Math.random().toString(36).slice(2, 7)}.tmp`;
  await fs.promises.writeFile(tmpPath, serialized, 'utf8');
  try {
    await fs.promises.rename(tmpPath, filePath);
  } catch {
    // Windows fallback if destination is transiently locked by another reader
    await fs.promises.writeFile(filePath, serialized, 'utf8');
    await fs.promises.unlink(tmpPath).catch(() => {});
  }
}

function khoraDevSyncPlugin(): Plugin {
  return {
    name: 'khora-dev-sync',
    apply: 'serve',
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const rawUrl = req.url || '';
        const pathname = rawUrl.split('?')[0];

        if (!pathname.startsWith('/__khora_dev_sync/')) {
          next();
          return;
        }

        if (pathname === '/__khora_dev_sync/ping') {
          if (req.method === 'GET' || req.method === 'HEAD') {
            sendJson(res, 200, { ok: true });
          } else {
            sendJson(res, 405, { err_code: 4005, error: 'method not allowed' });
          }
          return;
        }

        if (!pathname.startsWith('/__khora_dev_sync/ext/')) {
          sendJson(res, 404, { err_code: 4003 });
          return;
        }

        const rest = pathname.slice('/__khora_dev_sync/ext/'.length);
        const parts = rest.split('/');
        if (parts.length !== 2) {
          sendJson(res, 400, { err_code: 4001, error: 'expected /ext/<namespace>/<key>' });
          return;
        }

        let ns: string;
        let key: string;
        try {
          ns = decodeURIComponent(parts[0]);
          key = decodeURIComponent(parts[1]);
        } catch {
          sendJson(res, 400, { err_code: 4001, error: 'invalid url encoding' });
          return;
        }

        if (!EXT_SEGMENT_RE.test(ns) || !EXT_SEGMENT_RE.test(key)) {
          sendJson(res, 400, { err_code: 4001, error: 'invalid namespace or key' });
          return;
        }

        const filePath = path.join(DEV_CACHE_DIR, `${ns}__${key}.json`);
        const resolved = path.resolve(filePath);
        if (!resolved.startsWith(DEV_CACHE_DIR + path.sep)) {
          sendJson(res, 400, { err_code: 4001, error: 'path traversal rejected' });
          return;
        }

        void (async () => {
          try {
            if (req.method === 'GET') {
              try {
                const raw = await fs.promises.readFile(resolved, 'utf8');
                const parsed = JSON.parse(raw);
                sendJson(res, 200, parsed);
              } catch (err) {
                const code = (err as NodeJS.ErrnoException)?.code;
                if (code === 'ENOENT') {
                  sendJson(res, 404, { err_code: 4003 });
                } else {
                  sendJson(res, 500, { err_code: 5000, error: 'failed to read cache doc' });
                }
              }
              return;
            }

            if (req.method === 'PUT') {
              const rawBody = await readRequestBody(req, MAX_DEV_SYNC_BODY_BYTES);
              let body: unknown;
              try {
                body = JSON.parse(rawBody);
              } catch {
                sendJson(res, 400, { err_code: 4001, error: 'invalid json body' });
                return;
              }
              if (
                !body ||
                typeof body !== 'object' ||
                !Object.prototype.hasOwnProperty.call(body, 'data')
              ) {
                sendJson(res, 400, { err_code: 4001, error: 'missing data field' });
                return;
              }

              let prevVersion = 0;
              try {
                const existingRaw = await fs.promises.readFile(resolved, 'utf8');
                const existing = JSON.parse(existingRaw) as { version?: number };
                if (typeof existing?.version === 'number' && Number.isFinite(existing.version)) {
                  prevVersion = existing.version;
                }
              } catch {
                // New document starts at version 1
              }

              const doc = {
                namespace: ns,
                key,
                version: prevVersion + 1,
                data: (body as { data: unknown }).data,
                updated_at: Math.floor(Date.now() / 1000),
              };
              await atomicWriteJson(resolved, doc);
              sendJson(res, 200, doc);
              return;
            }

            if (req.method === 'DELETE') {
              try {
                await fs.promises.unlink(resolved);
              } catch (err) {
                const code = (err as NodeJS.ErrnoException)?.code;
                if (code !== 'ENOENT') {
                  throw err;
                }
              }
              sendJson(res, 200, { deleted: true });
              return;
            }

            sendJson(res, 405, { err_code: 4005, error: 'method not allowed' });
          } catch (err) {
            const status = (err as { statusCode?: number })?.statusCode;
            if (status === 413) {
              sendJson(res, 413, { err_code: 4013, error: 'payload too large' });
              return;
            }
            sendJson(res, 500, { err_code: 5000, error: 'internal dev sync error' });
          }
        })();
      });
    },
  };
}

export default defineConfig({
  plugins: [react(), khoraDevSyncPlugin()],
  build: {
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (id.includes('node_modules/react') || id.includes('node_modules/react-dom')) {
            return 'vendor-react';
          }
          if (id.includes('node_modules/lucide-react')) {
            return 'vendor-icons';
          }
          if (id.includes('node_modules/three')) {
            return 'vendor-three';
          }
          return undefined;
        },
      },
    },
  },
  server: {
    host: '0.0.0.0',
    port: 5173,
    allowedHosts: true,
    proxy: {
      '/v1': {
        target: 'http://127.0.0.1:18790',
        changeOrigin: true,
        ws: true,
      },
    },
  },
});
