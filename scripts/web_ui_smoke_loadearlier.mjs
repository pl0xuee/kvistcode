// The phone app's "Load earlier messages" row must not move the conversation when it goes away: the
// last page of older messages arrives, the row is no longer needed, and whatever the reader was
// looking at has to stay where it is on screen. Before the fix it jumped up by the row's height
// (40px). A few pixels of settling come from estimated row heights and are allowed.
//
// Runs the phone app's Vite dev server with its in-memory mock (`?mock=1&stress=1`: agent s1 has a
// long conversation, paged like the server; a slow mock network so the load lands after the row
// to watch is picked) and a headless Chrome with a temp profile, both stopped by pid.
// Needs `npm ci` in apps/remote and google-chrome-stable, chromium or $CHROME.
//
//   node scripts/web_ui_smoke_loadearlier.mjs [port=48332]
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { findChrome, patience } from "./web_ui_smoke_lib.mjs";

const root = resolve(import.meta.dirname, "..");
const port = Number(process.argv[2] ?? 48332);
const cdpPort = port + 1;
const TOLERANCE = 10;

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function until(what, fn, ms = 60000) {
  const end = Date.now() + ms * patience;
  for (;;) {
    try {
      const v = await fn();
      if (v) return v;
    } catch {
      // not yet
    }
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(200);
  }
}

mkdirSync(join(homedir(), ".cache"), { recursive: true });
const scratch = mkdtempSync(join(homedir(), ".cache", "kvc-le-"));
const pids = [];
function stop() {
  for (const pid of pids) {
    try {
      process.kill(-pid, "SIGTERM");
    } catch {
      // already gone
    }
  }
  const end = Date.now() + 5000;
  while (Date.now() < end) {
    try {
      rmSync(scratch, { recursive: true, force: true, maxRetries: 3, retryDelay: 100 });
      return;
    } catch {
      Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 200);
    }
  }
}
process.on("exit", stop);
for (const sig of ["SIGINT", "SIGTERM", "SIGHUP"]) process.on(sig, () => process.exit(130));

const env = { ...process.env, TMPDIR: scratch, KVISTCODE_SECRETS: "memory", DBUS_SESSION_BUS_ADDRESS: "unix:path=/nonexistent/bus" };
const vite = spawn(join(root, "apps/remote/node_modules/.bin/vite"), ["--port", String(port), "--strictPort", "--host", "127.0.0.1", "--bypass-lock"], {
  cwd: join(root, "apps/remote"),
  env,
  detached: true,
  stdio: "ignore",
});
pids.push(vite.pid);
await until("the phone app's dev server", async () => (await fetch(`http://127.0.0.1:${port}/`)).ok);

const chrome = spawn(
  findChrome(),
  [
    "--headless=new",
    `--remote-debugging-port=${cdpPort}`,
    `--user-data-dir=${join(scratch, "chrome")}`,
    "--password-store=basic",
    "--use-mock-keychain",
    "--no-first-run",
    "--no-default-browser-check",
    "--disable-background-networking",
    "--disable-component-update",
    "--disable-sync",
    "about:blank",
  ],
  { env, detached: true, stdio: "ignore" },
);
pids.push(chrome.pid);
const target = await until("Chrome", async () => {
  const list = await (await fetch(`http://127.0.0.1:${cdpPort}/json/list`)).json();
  return list.find((t) => t.type === "page");
});

const ws = new WebSocket(target.webSocketDebuggerUrl);
await new Promise((r, j) => {
  ws.onopen = r;
  ws.onerror = j;
});
let nextId = 1;
const waiting = new Map();
ws.onmessage = (m) => {
  const msg = JSON.parse(m.data);
  const w = waiting.get(msg.id);
  if (!w) return;
  waiting.delete(msg.id);
  if (msg.error) w.j(new Error(msg.error.message));
  else w.r(msg.result);
};
const cdp = (method, params = {}) =>
  new Promise((r, j) => {
    const id = nextId++;
    waiting.set(id, { r, j });
    ws.send(JSON.stringify({ id, method, params }));
  });
async function evaluate(expression) {
  const res = await cdp("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
  if (res.exceptionDetails) throw new Error(`page error: ${JSON.stringify(res.exceptionDetails).slice(0, 500)}`);
  return res.result.value;
}

await cdp("Emulation.setDeviceMetricsOverride", { width: 390, height: 760, deviceScaleFactor: 2, mobile: true });
await cdp("Page.navigate", { url: `http://127.0.0.1:${port}/?mock=1&stress=1&items=450&rate=1&latency=1500#/agent/s1` });
await until("the conversation", () => evaluate(`document.querySelectorAll("[data-vkey]").length > 5`), 90000);

// Each round: go to the top (that asks for the next older page), pick a message on screen, and watch
// it after every paint until the page has landed and settled. The last round is the one where the row goes away.
const rounds = [];
for (let round = 0; round < 8; round++) {
  const r = await evaluate(`(async () => {
    const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
    await sleep(2500);
    scrollTo(0, 0);
    await sleep(300);
    // The list draws the rows for the new place a few frames after the scroll (until then it still
    // shows the old ones, far above; longer on a slow machine): wait for one on screen.
    const onScreen = () => [...document.querySelectorAll("[data-vkey]")].filter((e) => { const b = e.getBoundingClientRect(); return b.top > 150 && b.top < 650; }).at(-1);
    for (const end = performance.now() + 5000 * ${patience}; !onScreen() && performance.now() < end; ) await sleep(50);
    const row = onScreen();
    if (!row) return null;
    const key = row.dataset.vkey;
    const h0 = document.documentElement.scrollHeight;
    const frames = [];
    const t0 = performance.now();
    // 4.5 s, or on a slow machine as long as it takes the page to land, and a second more.
    let landedAt = null;
    for (;;) {
      const t = performance.now() - t0;
      if (t >= 4500 && landedAt !== null && t - landedAt >= 1000) break;
      if (t >= 4500 + 15000 * ${patience}) break;
      await new Promise((r) => requestAnimationFrame(() => { const ch = new MessageChannel(); ch.port1.onmessage = r; ch.port2.postMessage(0); }));
      const el = document.querySelector('[data-vkey="' + CSS.escape(key) + '"]');
      const grown = document.documentElement.scrollHeight !== h0;
      if (grown && landedAt === null) landedAt = performance.now() - t0;
      if (el) frames.push({ top: Math.round(el.getBoundingClientRect().top), grown });
    }
    // Where it was the frame before the older page landed, and where it settled.
    const landed = frames.findIndex((f) => f.grown);
    return { key, before: landed > 0 ? frames[landed - 1].top : null, after: frames.at(-1)?.top ?? null, more: /Load(ing)? earlier messages/.test(document.body.innerText) };
  })()`);
  if (!r) throw new Error("FAIL no message on screen to watch");
  rounds.push(r);
  if (r.before === null || r.after === null) throw new Error("FAIL the older messages never landed under the watched message");
  console.log(`round ${round + 1}: ${r.key} at ${r.before}px, then ${r.after}px${r.more ? "" : " (start reached)"}`);
  if (!r.more) break;
}
const moved = rounds.filter((r) => Math.abs(r.after - r.before) > TOLERANCE);
if (moved.length) throw new Error(`FAIL the message on screen moved in ${moved.length} of ${rounds.length} loads`);
if (rounds.at(-1).more) throw new Error("FAIL never reached the start of the conversation");
console.log("load earlier ok");
ws.close();
process.exit(0);
