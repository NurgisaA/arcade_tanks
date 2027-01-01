// Ядро страницы против настоящего сервера: вход, бой, движение.
// Ловит и забытую пересборку core.wasm после смены протокола.
// Запуск: cargo build --release -p tanks-server && node web/test.mjs
import { spawn } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import assert from 'node:assert/strict';

const root = new URL('..', import.meta.url).pathname;
const data = mkdtempSync(join(tmpdir(), 'tanks-web-'));
const port = 20000 + Math.floor(Math.random() * 20000);
const server = spawn(join(root, 'target/release/tanks-server'),
  ['--bind', `127.0.0.1:${port}`, '--data', data, '--no-discovery', '--no-update-check'], { cwd: root, stdio: 'ignore' });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const now = () => performance.now() / 1000;

try {
  let page;
  for (let i = 0; i < 50 && !page; i++) {
    await sleep(100);
    page = await fetch(`http://127.0.0.1:${port}/`).catch(() => null);
  }
  assert.equal(page?.status, 200, 'сервер отдаёт страницу');
  assert.match(await page.text(), /<title>Танчики/);
  for (const file of ['style.css', 'game.js', 'draw.js', 'core.wasm', 'icon.svg', 'app.webmanifest']) {
    const body = Buffer.from(await (await fetch(`http://127.0.0.1:${port}/${file}`)).arrayBuffer());
    assert.ok(body.equals(readFileSync(join(root, 'web/page', file))), `${file} отдаётся без изменений`);
  }
  assert.equal((await fetch(`http://127.0.0.1:${port}/players.json`)).status, 404);

  let x;
  let ws;
  const events = [];
  const at = (p, n) => new Uint8Array(x.memory.buffer, p, n);
  const env = {
    js_send: (p, n) => ws.send(at(p, n).slice()),
    js_event: (p, n) => events.push(JSON.parse(new TextDecoder().decode(at(p, n)))),
    js_random: (p, n) => crypto.getRandomValues(at(p, n)),
  };
  x = (await WebAssembly.instantiate(readFileSync(join(root, 'web/page/core.wasm')), { env })).instance.exports;
  const put = (b) => at(x.reserve(b.length), b.length).set(b);
  const send = (m) => { put(new TextEncoder().encode(JSON.stringify(m))); assert.ok(x.command(), JSON.stringify(m)); };
  const wait = async (kind) => {
    for (const end = now() + 15; now() < end; await sleep(10)) {
      const i = events.findIndex((e) => e[kind] !== undefined);
      if (i >= 0) return events.splice(i, 1)[0][kind];
      const fatal = events.find((e) => e.Fatal);
      assert.ok(!fatal, `${fatal?.Fatal} (пересоберите ядро: web/build.sh)`);
    }
    assert.fail(`не дождались ${kind}`);
  };

  ws = new WebSocket(`ws://127.0.0.1:${port}/play`);
  ws.binaryType = 'arraybuffer';
  ws.onmessage = (e) => { put(new Uint8Array(e.data)); assert.ok(x.receive(now()), 'кадр разобран'); };
  ws.onopen = () => x.open();
  await wait('Secure');
  send({ Hello: { version: 0, name: 'Browser', token: null } });
  const me = await wait('Welcome');
  assert.ok(me.token, 'имя закреплено');
  const map = { Random: 'Small' };
  send({ CreateRoom: { name: 'web', mode: 'Ffa', bots: { Fill: { count: 0, skill: 'Easy' } }, map,
    rules: { seats: 16, warmup: 15, minutes: 5, goal: null, respawn: 3, loot: 'Normal', manual: false, pauses: true, watch: true, slow_turn: false } } });
  await wait('Joined');
  await wait('Map');
  await sleep(500);
  const look = async () => { assert.ok(x.frame(now())); return wait('Frame'); };
  const start = (await look()).cam;
  let far = 0;
  for (let dir = 0; dir < 4; dir++) {
    x.input(dir, true, now());
    await sleep(700);
    const { cam } = await look();
    far = Math.max(far, Math.abs(cam[0] - start[0]) + Math.abs(cam[1] - start[1]));
  }
  assert.ok(far > 4, `танк едет (${far})`);
  ws.close();
  console.log('Браузер: вход, бой и движение работают');
} finally {
  // Сервер дописывает игроков на прощание.
  const gone = new Promise((r) => server.once('exit', r));
  if (server.kill()) await gone;
  rmSync(data, { recursive: true, force: true });
}
