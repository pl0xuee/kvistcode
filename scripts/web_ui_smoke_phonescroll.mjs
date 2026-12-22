// The phone app's conversation must not hop while an agent works: with the view pinned to the end,
// the "Working…" line stays put on screen as new steps and text arrive under it. Measured after
// each paint (rAF, then a task), which is what the user sees; a one-frame late scroll shows up as
// the line moving and coming back.
//
// Then it opens finished agents (a5, a12, with their pull request chips loading in after the
// conversation): each must open at the very end, with nothing under the composer, and stay there when
// the header grows.
//
// Runs the phone app's Vite dev server with its in-memory mock (`?mock=1&live=1`: agent a5 works
// through an endless realistic turn) and a headless Chrome with a temp profile, both stopped by pid.
// Needs `npm ci` in apps/remote and google-chrome-stable, chromium or $CHROME.
//
//   node scripts/web_ui_smoke_phonescroll.mjs [port=48330]
import { spawn } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { findChrome, patience } from "./web_ui_smoke_lib.mjs";

const root = resolve(import.meta.dirname, "..");
const port = Number(process.argv[2] ?? 48330);
const cdpPort = port + 1;
const SAMPLE_MS = 12000;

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
const scratch = mkdtempSync(join(homedir(), ".cache", "kvc-ps-"));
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
await cdp("Emulation.setTouchEmulationEnabled", { enabled: true });
await cdp("Page.navigate", { url: `http://127.0.0.1:${port}/?mock=1&live=1#/agent/a5` });

// The live line, and enough conversation under it that the page scrolls.
const STATUS = `document.querySelector("[data-live-status]")`;
await until("the working line", () => evaluate(`!!${STATUS}`));
await until("a scrolling conversation", () => evaluate(`document.documentElement.scrollHeight > innerHeight + 400`), 90000);
await sleep(1000);

const samples = await evaluate(`(async () => {
  const out = [];
  const t0 = performance.now();
  while (performance.now() - t0 < ${SAMPLE_MS}) {
    await new Promise((r) => requestAnimationFrame(() => { const ch = new MessageChannel(); ch.port1.onmessage = r; ch.port2.postMessage(0); }));
    const st = ${STATUS};
    out.push({ t: Math.round(performance.now() - t0), top: st ? Math.round(st.getBoundingClientRect().top) : null, h: document.documentElement.scrollHeight, y: Math.round(scrollY) });
  }
  return out;
})()`);

const seen = samples.filter((s) => s.top !== null);
const tops = [...new Set(seen.map((s) => s.top))];
const grew = samples.at(-1).h - samples[0].h;
console.log(`${samples.length} painted frames, page grew ${grew}px, working line at ${tops.join(", ")}px`);
if (seen.length < samples.length * 0.9) throw new Error("FAIL the working line went missing during the turn");
if (grew <= 0) throw new Error("FAIL the conversation didn't grow, so nothing was measured");
// One position, give or take a pixel of rounding: any other value is a hop the user sees.
const hops = seen.filter((s, i) => i > 0 && Math.abs(s.top - seen[i - 1].top) > 1);
if (hops.length) {
  for (const h of hops.slice(0, 10)) console.log(`  hop at ${h.t}ms: line at ${h.top}px (scrollY ${h.y}, height ${h.h})`);
  throw new Error(`FAIL the working line hopped ${hops.length} times while pinned to the end`);
}

/** Resolves in the page once its height and scroll have stayed put for `ms` (at most `cap` ms): settled, however slow the machine. */
const settled = (ms, cap = 15000 * patience) => `(async () => {
  const t0 = performance.now();
  const at = () => document.documentElement.scrollHeight + ":" + Math.round(scrollY);
  let was = at(), since = performance.now();
  while (performance.now() - since < ${ms} && performance.now() - t0 < ${cap}) {
    await new Promise((r) => setTimeout(r, 100));
    if (at() !== was) { was = at(); since = performance.now(); }
  }
  return true;
})()`;

// A finished agent opens at its end: the Done card's last line sits right above the composer, also when
// something above the conversation (the pull request chip in the header) arrives after the first scroll.
for (const agent of ["a5", "a12"]) {
  await cdp("Page.navigate", { url: `http://127.0.0.1:${port}/?mock=1#/agent/${agent}` });
  await until(`${agent}'s conversation`, () => evaluate(`!!document.querySelector("[role=log] [data-vkey]") && document.documentElement.scrollHeight > innerHeight + 200`));
  // Everything that arrives after the first scroll (the pull request chip) has arrived.
  await evaluate(settled(2000));
  const gap = await evaluate(`Math.round(document.documentElement.scrollHeight - (scrollY + innerHeight))`);
  console.log(`${agent} opens ${gap}px from the end`);
  if (gap > 1) throw new Error(`FAIL ${agent} opened ${gap}px short of the end`);
}
// The same late growth above the conversation, made on purpose: a 45px row added to the header.
await evaluate(`document.querySelector("header").insertAdjacentHTML("beforeend", '<div style="height:45px"></div>')`);
await evaluate(settled(800));
const late = await evaluate(`Math.round(document.documentElement.scrollHeight - (scrollY + innerHeight))`);
if (late > 1) throw new Error(`FAIL the header grew and left the end ${late}px out of view`);
console.log("phone scroll ok");
ws.close();
process.exit(0);
