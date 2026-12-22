// Voice in the desktop web UI served by kvistcode-server, through a real browser: Chrome's fake
// microphone records, the audio goes to the server, and the server's speech model (a fake that
// answers with fixed text, so nothing is downloaded) sends the text back into the composer. Also
// checks the voice commands refuse an unpaired caller, work for a phone-level pairing, and that
// the page counts as a secure context on localhost.
//
// Starts its own scratch server and headless Chrome (temp data dir and profile, killed by pid):
//
//   cargo build -p kvistcode-server        # after `npm run build:web` in apps/desktop
//   node scripts/web_ui_smoke_J.mjs [port=48301] [screenshot=target/web-ui-J.png]
//
// The CDP harness is the minimum copied from scripts/web_ui_smoke.mjs (it exports nothing).
import { spawn, spawnSync } from "node:child_process";
import { closeSync, existsSync, mkdirSync, mkdtempSync, openSync, ftruncateSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { findChrome, patience } from "./web_ui_smoke_lib.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const port = Number(process.argv[2] ?? 48301);
const cdpPort = port + 1;
const shotPath = resolve(root, process.argv[3] ?? "target/web-ui-J.png");
if (port < 48300 || cdpPort > 48319) throw new Error("use a port in 48300-48318");
const FAKE_TEXT = "Hello from the fake speech model";
// voice::MODELS base.en: "installed" means a file of exactly this size (the fake never reads it).
const MODEL = { file: "ggml-base.en.bin", size: 147_964_211 };

mkdirSync(join(homedir(), ".cache"), { recursive: true });
const scratch = mkdtempSync(join(homedir(), ".cache", "kvtJ."));
const data = join(scratch, "data");
const project = join(scratch, "project");
mkdirSync(join(data, "voice", "models"), { recursive: true });
mkdirSync(project);
mkdirSync(join(scratch, "tmp"));
const fd = openSync(join(data, "voice", "models", MODEL.file), "w");
ftruncateSync(fd, MODEL.size);
closeSync(fd);

const env = {
  ...process.env,
  TMPDIR: join(scratch, "tmp"),
  KVISTCODE_SECRETS: "memory",
  DBUS_SESSION_BUS_ADDRESS: "unix:path=/nonexistent/bus",
  KVISTCODE_FAKE_SPEECH: FAKE_TEXT,
  KVISTCODE_GROK_COMMAND: `python3 ${join(root, "crates/kvistcode-core/tests/mock_acp.py")}`,
};
const bin = join(root, "target/debug/kvistcode-server");
const children = [];
function cleanup(signal = "SIGTERM") {
  for (const c of children) {
    try {
      process.kill(c.pid, signal);
    } catch {
      // already gone
    }
  }
}
const removeScratch = () => {
  try {
    rmSync(scratch, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  } catch (e) {
    console.log(`couldn't remove ${scratch}: ${e.message}`);
  }
};
// After a failure (nothing can be awaited here): stop them at once so the folder can go.
process.on("exit", () => {
  cleanup("SIGKILL");
  removeScratch();
});
/** Stops Chrome and the server, waits for them to go, removes the scratch folder, exits. */
async function finish(code) {
  const gone = children.map((c) => (c.exitCode !== null || c.signalCode !== null ? null : new Promise((r) => c.once("exit", r))));
  cleanup();
  await Promise.race([Promise.all(gone), sleep(10000)]);
  children.length = 0;
  removeScratch();
  process.exit(code);
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const step = (s) => console.log(`- ${s}`);
async function until(what, fn, ms = 20000) {
  const end = Date.now() + ms * patience;
  for (;;) {
    const v = await fn().catch(() => null);
    if (v) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(250);
  }
}

// ---- the server ---------------------------------------------------------------------------
const server = spawn(bin, ["--data-dir", data, "--port", String(port), "--no-tool-updates"], {
  env,
  stdio: ["ignore", "pipe", "pipe"],
});
children.push(server);
let serverLog = "";
server.stdout.on("data", (d) => (serverLog += d));
server.stderr.on("data", (d) => (serverLog += d));
const base = `http://localhost:${port}`;
await until("the server", async () => (await fetch(`${base}/desktop/`)).ok).catch((e) => {
  console.log(serverLog);
  throw e;
});
// `--pair` talks to the server over data/admin.sock, which it opens just after the HTTP port.
await until("the admin socket", async () => existsSync(join(data, "admin.sock")));
step(`server up at ${base}`);

function pairLink(full) {
  const r = spawnSync(bin, ["--data-dir", data, "--pair", ...(full ? ["--full"] : [])], { env, encoding: "utf8" });
  const url = r.stdout.match(/https?:\/\/\S+/)?.[0];
  if (!url) throw new Error(`no pairing link: ${r.stdout}${r.stderr}`);
  // Always localhost: a secure context, so the browser may use the microphone.
  const u = new URL(url);
  u.protocol = "http:";
  u.host = `localhost:${port}`;
  return u.toString();
}
const invoke = (token, command, args = {}) =>
  fetch(`${base}/api/invoke/${command}`, {
    method: "POST",
    headers: { "Content-Type": "application/json", ...(token ? { Authorization: `Bearer ${token}` } : {}) },
    body: JSON.stringify(args),
  });

// A phone-level pairing may dictate; nobody unpaired may.
const phoneLink = pairLink(false);
const code = new URL(phoneLink).hash.match(/pair=([^&]+)/)?.[1] ?? new URL(phoneLink).searchParams.get("pair");
const paired = await (
  await fetch(`${base}/api/pair`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ code, deviceName: "Smoke phone" }),
  })
).json();
if (!paired.token) throw new Error(`phone pairing failed: ${JSON.stringify(paired)}`);
const unpaired = (await invoke(null, "voice_start")).status;
if (unpaired !== 401) throw new Error(`voice_start without a token: ${unpaired}`);
const status = await (await invoke(paired.token, "voice_status")).json();
if (!status.ready) throw new Error(`the fake model isn't ready: ${JSON.stringify(status)}`);
const rec = await (await invoke(paired.token, "voice_start")).json();
const cancelled = (await invoke(paired.token, "voice_cancel", { id: rec.id })).status;
step(`unpaired voice_start: ${unpaired}; phone voice_status ready, voice_start ${rec.id ? "ok" : "failed"}, voice_cancel ${cancelled}`);

// ---- the browser --------------------------------------------------------------------------
const chrome = spawn(
  findChrome(),
  [
    "--headless=new",
    `--remote-debugging-port=${cdpPort}`,
    `--user-data-dir=${join(scratch, "chrome")}`,
    "--password-store=basic",
    "--use-mock-keychain",
    "--use-fake-ui-for-media-stream",
    "--use-fake-device-for-media-stream",
    "--no-first-run",
    "--no-default-browser-check",
    "about:blank",
  ],
  { env, stdio: "ignore" },
);
children.push(chrome);
const list = await until("Chrome", async () => (await fetch(`http://127.0.0.1:${cdpPort}/json/list`)).json());
const ws = new WebSocket(list.find((t) => t.type === "page").webSocketDebuggerUrl);
await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = j)));
let id = 0;
const pending = new Map();
const problems = [];
const invoked = [];
const send = (method, params = {}) =>
  new Promise((resolve, reject) => {
    const n = ++id;
    pending.set(n, (m) => (m.error ? reject(new Error(JSON.stringify(m.error))) : resolve(m.result)));
    ws.send(JSON.stringify({ id: n, method, params }));
  });
ws.onmessage = (e) => {
  const m = JSON.parse(e.data);
  if (m.id && pending.has(m.id)) {
    pending.get(m.id)(m);
    pending.delete(m.id);
  } else if (m.method === "Runtime.exceptionThrown") {
    problems.push(`exception: ${m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text}`);
  } else if (m.method === "Runtime.consoleAPICalled" && m.params.type === "error") {
    problems.push(`console.error: ${m.params.args.map((a) => a.value ?? a.description).join(" ")}`);
  } else if (m.method === "Network.responseReceived" && m.params.response.url.includes("/api/invoke/")) {
    const command = m.params.response.url.split("/api/invoke/")[1];
    invoked.push(command);
    if (m.params.response.status >= 400) problems.push(`${m.params.response.status} ${command}`);
  }
};
const js = async (expr) => {
  const r = await send("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
  return r.result.value;
};
const waitFor = (what, expr, ms) => until(what, () => js(expr), ms);
const clickLabel = (label) =>
  js(`(() => { const b = [...document.querySelectorAll('button,[role=menuitem]')]
      .find(e => e.offsetParent && ((e.getAttribute('aria-label') || '').startsWith(${JSON.stringify(label)}) || e.innerText.trim().startsWith(${JSON.stringify(label)})));
      if (!b) return false; b.click(); return true; })()`);
async function mouseAt(expr) {
  const at = await js(
    `(() => { const e = ${expr}; if (!e) return null; const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`,
  );
  if (!at) return false;
  for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
    await send("Input.dispatchMouseEvent", { type, x: at[0], y: at[1], button: "left", clickCount: 1 });
  }
  return true;
}

await send("Runtime.enable");
await send("Page.enable");
// The first-run tour opens a moment after load (later on a slow machine): mark it seen so it
// never covers the flow.
await send("Page.addScriptToEvaluateOnNewDocument", { source: "try { localStorage.setItem('kvistcode.tour.v1', '1') } catch {}" });
await send("Network.enable");
await send("Emulation.setFocusEmulationEnabled", { enabled: true });
await send("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 2, mobile: false });

const link = pairLink(true);
step(`open ${link.replace(/pair=.*/, "pair=…")}`);
await send("Page.navigate", { url: link });
// A fresh server starts with setup (onboarding): skip it.
await waitFor("the desktop UI or setup", "location.pathname === '/desktop/' && /New agent|Skip setup/.test(document.body.innerText)", 30000);
if (await js("document.body.innerText.includes('Skip setup')")) await clickLabel("Skip setup");
await waitFor("the desktop UI", "location.pathname === '/desktop/' && document.body.innerText.includes('New agent')");
step(`paired (full), secure context: ${await js("isSecureContext")}`);
// The first-run tour opens a moment after the page; it would cover the composer.
if (await waitFor("the tour", "document.body.innerText.includes('Quick tour')", 4000).catch(() => false)) {
  await clickLabel("Skip tour");
  await waitFor("the tour to close", "!document.body.innerText.includes('Quick tour')");
}

// The home composer's microphone (the browser's fake one).
const dictate = "[...document.querySelectorAll('button')].find(b => b.offsetParent && (b.getAttribute('aria-label')||'').startsWith('Dictate'))";
const label = await waitFor("the dictate button", `${dictate}?.getAttribute('aria-label')`);
step(`dictate button: "${label}"`);
await js("document.querySelector('textarea')?.focus()");
await mouseAt(dictate);
const stop = "[...document.querySelectorAll('button')].find(b => b.offsetParent && b.getAttribute('aria-label') === 'Stop dictation and transcribe')";
await waitFor("recording to start", `!!${stop} && /\\d:\\d\\d/.test(${stop}.innerText)`, 15000);
step("recording from Chrome's fake microphone");
// Long enough for a couple of pieces to reach the server (one a second) and the meter to move.
await until("two pieces of audio", async () => invoked.filter((c) => c === "voice_audio").length >= 2, 10000);
await sleep(300);

// Screenshot: the composer with its voice controls recording.
const clip = await js(`(() => {
  const group = document.querySelector('[role=group][aria-label="Voice input"]');
  let box = group;
  while (box && box.parentElement && !box.querySelector('textarea')) box = box.parentElement;
  const r = (box || group).getBoundingClientRect();
  const pad = 16;
  return { x: Math.max(0, r.x - pad), y: Math.max(0, r.y - pad), width: r.width + 2 * pad, height: r.height + 2 * pad, scale: 1 };
})()`);
const shot = await send("Page.captureScreenshot", { format: "png", clip });
mkdirSync(dirname(shotPath), { recursive: true });
writeFileSync(shotPath, Buffer.from(shot.data, "base64"));
step(`screenshot: ${shotPath}`);

await mouseAt(stop);
const text = await waitFor(
  "the transcript in the composer",
  `[...document.querySelectorAll('textarea')].map(t => t.value).find(v => v.includes(${JSON.stringify(FAKE_TEXT)}))`,
  20000,
).catch(async (e) => {
  console.log(`commands: ${invoked.join(" ")}\nproblems: ${problems.join("; ")}`);
  console.log(`textareas: ${JSON.stringify(await js("[...document.querySelectorAll('textarea')].map(t => t.value)"))}`);
  console.log(`toasts: ${await js("[...document.querySelectorAll('[data-sonner-toast]')].map(t => t.innerText).join(' | ')")}`);
  throw e;
});
step(`composer text: "${text}"`);
const pieces = invoked.filter((c) => c === "voice_audio").length;
step(`server commands: voice_start x${invoked.filter((c) => c === "voice_start").length}, voice_audio x${pieces}, voice_stop x${invoked.filter((c) => c === "voice_stop").length}`);

console.log(problems.length ? `problems:\n  ${[...new Set(problems)].join("\n  ")}` : "no page errors");
ws.close();
const ok = text.includes(FAKE_TEXT) && pieces >= 2 && !problems.length;
console.log(ok ? "PASS" : "FAIL");
await finish(ok ? 0 : 1);
