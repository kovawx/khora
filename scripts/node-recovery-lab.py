"""POSIX isolated adapter regression. Run after cargo build -p khora-adapter.
Requires Python >=3.11, aiohttp and rustc. Only loopback sockets and private process groups.
"""
import asyncio as aio
import hashlib
import json
import os
from pathlib import Path
import secrets
import shlex
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

from aiohttp import web

HOST = '127.0.0.1'
BIN = Path('target/debug/khora-adapter').resolve()
CHECK = json.loads(subprocess.check_output([BIN, '--self-check']))
NODE = 'isolated'
INVALID = ['arch','protocol','legacy','invalid','badsha']
SILENCE = int(os.getenv('LAB_SILENT_SECONDS', '6'))
BACKEND = """
import os,sys,subprocess,time
from pathlib import Path
sys.stdin.read()
turn=os.environ['KHORA_TURN_ID']
with open('effects','a') as f: print(turn,file=f)
if turn=='compile':
    deadline=time.monotonic()+int(os.environ['LAB_SECONDS'])
    Path('silent.rs').write_text('fn main(){println!("ok");}')
    while time.monotonic()<deadline:
        subprocess.run(['rustc','silent.rs'],check=True)
        with open('count','a') as f: print(1,file=f)
else: time.sleep(.3)
print('complete')
"""


async def until(check, limit=12):
    async with aio.timeout(limit):
        while not check():
            await aio.sleep(.04)


def digest(data):
    return hashlib.sha256(data).hexdigest()


class Hub:
    def __init__(self, root, case):
        self.root, self.case = root, case
        self.exe = root / 'adapter'
        shutil.copy2(BIN, self.exe)
        self.before = digest(self.exe.read_bytes())
        self.payload = BIN.read_bytes()
        if case == 'early':
            self.payload = ('#!/bin/sh\nif [ "$1" = --self-check ]; then echo \'' +
                            json.dumps(CHECK) + "\'; else exit 3; fi\n").encode()
        if case in ('report','heartbeat','handshake','mcp','outage'):
            self.payload = ('#!/bin/sh\nexec ' + shlex.quote(str(BIN)) + ' "$@"\n').encode()
        if case in INVALID:
            fields = dict(CHECK)
            if case == 'arch':
                fields['target'] = 'foreign'
            if case == 'protocol':
                fields['protocol'] += 1
            if case == 'legacy':
                fields.pop('health_protocol')
            self.payload = ('#!/bin/sh\necho '+shlex.quote(json.dumps(fields))+'\n').encode()
            if case == 'invalid':
                self.payload = b'not executable'
        self.inflight = []
        self.n = self.seq = self.probes = self.reports = self.hb = 0
        self.done, self.states, self.status, self.processes = [], [], [], []
        self.ws = None
        self.ready = 0
        self.files = [root / name for name in ('config', 'opaque', 'extension')]
        for path in self.files:
            path.write_bytes(secrets.token_bytes(32))
        self.hashes = [digest(p.read_bytes()) for p in self.files]

    async def send(self, op, data, ref=None, ws=None):
        self.seq += 1
        await (ws if ws is not None else self.ws).send_json(
            dict(v=1, op=op, seq=self.seq, ts=1, p=data, ref=ref))

    async def handle(self, req):
        if req.path == '/release':
            return web.Response(body=self.payload)
        if req.path.endswith('upgrade-status'):
            self.status.append((await req.json())['state'])
            return web.json_response({})
        if req.path.endswith('runtime-info'):
            data = await req.json()
            assert data['adapter_version'] == CHECK['version']
            self.reports += 1
            if self.case == 'report' and self.fault():
                return web.json_response({'ok': False})
            return web.json_response(dict(ok=True, node_id=NODE))
        if req.path == '/v1/mcp':
            assert (await req.json())['params']['name'] == 'khora_world_observe'
            self.probes += 1
            return web.json_response(dict(jsonrpc='2.0', id=1, result=dict(
                isError=self.case == 'mcp', content=[{'type': 'text', 'text': '{}'}])))
        ws = web.WebSocketResponse()
        await ws.prepare(req)
        async for message in ws:
            frame = message.json()
            op, p = frame['op'], frame['p']
            if op == 101:
                self.n += 1
                self.inflight.append(p.get('in_flight_turn_ids', []))
                if self.case == 'outage' and self.fault():
                    await ws.close()
                    return ws
                self.ws = ws
                if self.case == 'handshake' and self.fault():
                    continue
                await self.send(102, dict(node_id=NODE, lifecycle_state=2, meta_version=1,
                    feature_flags=0, tool_stubs=[], heartbeat_interval_sec=1,
                    **({'stale_turn_ids':['stale']} if self.case == 'stale' and self.n > 1 else {})), frame['seq'], ws)
                self.ready = self.n
                continue
            if op == 103:
                self.hb += 1
                if self.case == 'heartbeat' and self.fault():
                    continue
            if op == 104:
                self.states.append(p['next_state'])
                if self.case == 'race' and self.states == [1]:
                    await self.dispatch('race')
            if op == 204:
                self.done.append((p['turn_id'], p['status_code'], p['output']))
                if self.case == 'noack' and len(self.done) == 1:
                    continue
                if self.case == 'network' and len(self.done) == 1:
                    await ws.close()
                    break
            await self.send(900, dict(node_id=NODE, turn_id=p.get('turn_id'), status_code=0),
                            frame['seq'], ws)
        return ws

    def fault(self):
        return self.n > 1 and 'rolled_back' not in self.status

    async def dispatch(self, turn):
        await self.send(202, dict(turn_id=turn, event_id='e'+turn, space_id='s', gov_policy=1,
            meta_version=1, ephemeral_hints=[], recalled_cards=[], turn_token_budget=100,
            input=dict(from_id='fixture', content='run')))

    async def upgrade(self):
        await self.send(107, dict(node_id=NODE, command_id='u', action='upgrade',
            force=True, target_version=CHECK['version'], download_path='/release',
            sha256='0'*64 if self.case=='badsha' else digest(self.payload)))

    def effects(self):
        p = self.root / 'effects'
        return p.read_text().splitlines() if p.exists() else []

    def start(self, port, relay):
        env = dict(PATH=os.environ['PATH'], HOME=str(self.root),
                   RUSTUP_HOME=os.environ.get('RUSTUP_HOME', str(Path.home()/'.rustup')),
                   KHORA_RECOVERY_DIR=str(self.root/'state'), KHORA_NODE_ID=NODE,
                   KHORA_HUB_WS_URL=f'ws://{HOST}:{port}/v1/ws/node',
                   KHORA_HUB_PROXY=f'{HOST}:{relay}', KHORA_TOKEN=secrets.token_hex(24),
                   KHORA_BACKEND_CMD=sys.executable, LAB_SECONDS=str(SILENCE),
                   KHORA_BACKEND_ARGS=json.dumps(['-c', BACKEND]))
        proc = subprocess.Popen([self.exe], cwd=self.root, start_new_session=True,
                                env=env, stdout=subprocess.DEVNULL)
        self.processes.append(proc)
        return proc


async def scenario(case):
    start = time.monotonic()
    with tempfile.TemporaryDirectory() as tmp:
        h = Hub(Path(tmp), case)
        app = web.Application()
        app.router.add_route('*', '/{tail:.*}', h.handle)
        runner = web.AppRunner(app, access_log=None)
        await runner.setup()
        home = web.TCPSite(runner, HOST, 0)
        await home.start()
        port = runner.addresses[0][1]
        with socket.socket() as sock:
            sock.bind((HOST, 0))
            relay = sock.getsockname()[1]
        proxy = None
        try:
            proc = h.start(port, relay)
            await until(lambda: h.reports)
            if case == 'network':
                duplicate = h.start(port, relay)
                await until(lambda: duplicate.poll() is not None)
                assert duplicate.returncode != 0 and h.n == 1
                await h.dispatch('compile')
                await h.dispatch('compile')
                await until(lambda: h.effects())
                proc.send_signal(signal.SIGSTOP)
                await home.stop()
                await aio.sleep(.3)
                proc.send_signal(signal.SIGCONT)
                await h.ws.close()
                office = web.TCPSite(runner, HOST, 0)
                await office.start()
                dest = runner.addresses[0][1]
                connections = []

                async def tunnel(reader, writer):
                    data = await reader.readuntil(b'\r\n\r\n')
                    upstream, out = await aio.open_connection(HOST, dest)
                    if data.startswith(b'CONNECT '):
                        assert b'authorization:' not in data.lower()
                        connections.append(1)
                        writer.write(b'HTTP/1.1 200 OK\r\n\r\n')
                    else:
                        out.write(data.replace(f'http://{HOST}:{port}'.encode(), b'', 1))

                    async def copy(src, dst):
                        try:
                            while chunk := await src.read(65536):
                                dst.write(chunk)
                                await dst.drain()
                        except ConnectionError:
                            pass
                        finally:
                            dst.close()
                    await aio.gather(copy(reader, out), copy(upstream, writer))

                await aio.sleep(1.1)
                assert h.n == 1
                proxy = await aio.start_server(tunnel, HOST, relay)
                await until(lambda: h.ready >= 2 and h.reports >= 2)
                await h.dispatch('compile')
                await until(lambda: len(h.done) >= 2, SILENCE+18)
                assert h.done[0] == h.done[1] and h.done[0][1] == 0 and len(connections) >= 2
                assert h.effects() == ['compile']
                count = len((h.root/'count').read_text().splitlines())
                print('silent_seconds_min', SILENCE, 'rustc_successes', count, 'tunnels', len(connections))
                proxy.close()
                await office.stop()
                await web.TCPSite(runner, HOST, port).start()
                await h.ws.close()
                await until(lambda: h.ready >= 4)
                await h.dispatch('next')
                await until(lambda: len(h.done) >= 3)
                await aio.sleep(.3)
                proc.terminate()
                await until(lambda: proc.poll() is not None)
                h.start(port, relay)
                await until(lambda: h.ready >= 5)
                await h.dispatch('compile')
                await h.dispatch('new')
                await until(lambda: len(h.done) >= 4)
                assert h.effects() == ['compile', 'next', 'new']
            elif case in INVALID:
                await h.upgrade()
                await until(lambda: 'failed' in h.status)
                assert digest(h.exe.read_bytes()) == h.before and 1 not in h.states
                assert not Path(str(h.exe)+'.prev').exists()
                await h.dispatch('still-live')
                await until(lambda: h.done)
                assert h.done[0][1] == 0
            elif case == 'noack':
                await h.dispatch('receipt')
                await until(lambda: len(h.done) >= 2)
                assert h.n == 2 and h.effects() == ['receipt'] and h.done[0] == h.done[1]
            elif case == 'unknown':
                await h.dispatch('message')
                await until(lambda: h.effects())
                proc.kill()
                await until(lambda: proc.poll() is not None)
                h.start(port, relay)
                await until(lambda: h.ready == 2)
                await h.dispatch('message')
                await until(lambda: 4 in h.states)
                assert h.effects() == ['message'] and not h.done
            elif case == 'stale':
                await h.dispatch('compile')
                await h.dispatch('stale')
                await until(lambda: h.effects())
                await aio.sleep(.1)
                await h.ws.close()
                await until(lambda: h.ready == 2)
                assert h.inflight[-1] == ['compile', 'stale']
                await until(lambda: h.done, SILENCE+20)
                await aio.sleep(.5)
                assert h.effects() == ['compile'] and h.done[0][1] == 0
            elif case == 'race':
                await h.upgrade()
                await until(lambda: h.probes >= 2 and proc.poll() is not None, 60)
                assert proc.returncode == 0 and h.effects() == ['race']
                assert h.states == [1, 3, 2, 1]
            elif case == 'healthy':
                await h.dispatch('one')
                await h.dispatch('two')
                await h.upgrade()
                await until(lambda: h.probes >= 2 and proc.poll() is not None, 60)
                assert proc.returncode == 0 and [d[0] for d in h.done] == ['one', 'two']
                assert h.states[:5] == [3, 2, 3, 2, 1] and h.hb >= 2
                await h.dispatch('three')
                await until(lambda: len(h.done) == 3)
                assert not Path(str(h.exe)+'.prev').exists()
            else:
                await h.upgrade()
                await until(lambda: 'rolled_back' in h.status, 45)
                assert proc.poll() is None and digest(h.exe.read_bytes()) == h.before
                assert list(h.root.glob('*.rejected-*'))
                await until(lambda: h.ws is not None and not h.ws.closed and h.ready == h.n)
                await h.dispatch('after')
                await until(lambda: h.done)
                assert h.done[0][1] == 0
                await h.upgrade()
                await until(lambda: 'failed' in h.status)
                assert h.status.count('downloading') == 1
                await aio.sleep(1)
                assert h.status.count('verifying') == 1 and h.status.count('rolled_back') == 1
            assert h.hashes == [digest(p.read_bytes()) for p in h.files]
            print(case, 'PASS', round(time.monotonic()-start, 2), 'connections', h.n,
                  'runtime', h.reports, 'heartbeat', h.hb, 'MCP', h.probes, 'states', h.states,
                  'receipts', [(i, code) for i, code, _ in h.done], 'effects', h.effects(),
                  'preserved', len(h.files), 'upgrade', h.status, flush=True)
        except Exception:
            print(case, "failure state", h.n, h.reports, h.hb, h.states, len(h.done), h.effects(), h.status, proc.poll())
            raise
        finally:
            if proxy:
                proxy.close()
            for proc in h.processes:
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                proc.wait()
            await runner.cleanup()


async def main():
    if not sys.argv[1:]:
        for item in ['network','stale','noack','unknown','healthy','race', *INVALID]:
            await scenario(item)
    cases = sys.argv[1:] or ['early','report','heartbeat','mcp','handshake','outage']
    results = await aio.gather(*(scenario(case) for case in cases), return_exceptions=True)
    for case, result in zip(cases, results):
        if isinstance(result, BaseException):
            print(case, 'FAIL')
            import traceback
            traceback.print_exception(result)
    if any(isinstance(r, BaseException) for r in results):
        sys.exit(1)


if __name__ == '__main__':
    aio.run(main())
