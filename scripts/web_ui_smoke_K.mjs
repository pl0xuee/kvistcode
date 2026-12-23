// "Talk to Kvistcode" in the desktop web UI, against a real kvistcode-server, in a real browser,
// over the Chrome DevTools Protocol (no dependencies: Node 22+'s WebSocket). Chunk K: the voice
// assistant from Chrome's fake microphone to what its speakers get. OpenAI is a small WebSocket
// server in this script (KVISTCODE_REALTIME_URL, debug builds only), which speaks a pure tone, so a
// gap, a click or a piece played twice can be measured. GPT-Live: starting, the model's name, the
// microphone, a reply, typing, a tool, a confirmation card, mute, a reload, a dropped connection and
// End. GPT-Realtime: a reply that comes in one burst, and talking over it. Starts its own scratch
// server and headless Chrome (scripts/web_ui_smoke_lib.mjs) and stops both at the end. Needs
// `npm run build:web` in apps/desktop, then `cargo build -p kvistcode-server`.
//
// node scripts/web_ui_smoke_K.mjs [server port=48320] [cdp port=48321] [screenshot=target/web-ui-K.png]
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { homedir } from "node:os";
import { delimiter, join } from "node:path";
import { patience, root, startStack } from "./web_ui_smoke_lib.mjs";

const [serverPort = "48320", cdpPort = "48321", shotPath = join(root, "target/web-ui-K.png")] = process.argv.slice(2);
const KEY = "sk-smoke-not-a-real-key-0123456789";
const RATE = 24000;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// ---- the fake OpenAI ----------------------------------------------------------------------

/** One WebSocket connection of the voice assistant, seen from OpenAI's side. */
class Conn {
  constructor(socket, headers) {
    this.socket = socket;
    this.headers = headers;
    this.events = []; // what Kvistcode sent, without the audio
    this.heard = 0; // microphone samples
    this.loud = 0; // of those, the ones that aren't silence
    this.open = true;
    let buf = Buffer.alloc(0);
    let parts = [];
    socket.on("data", (d) => {
      buf = Buffer.concat([buf, d]);
      for (;;) {
        if (buf.length < 2) return;
        let len = buf[1] & 127;
        let at = 2;
        if (len === 126) {
          if (buf.length < 4) return;
          len = buf.readUInt16BE(2);
          at = 4;
        } else if (len === 127) {
          if (buf.length < 10) return;
          len = Number(buf.readBigUInt64BE(2));
          at = 10;
        }
        const masked = buf[1] & 128 ? 4 : 0;
        if (buf.length < at + masked + len) return;
        const mask = buf.subarray(at, at + masked);
        const data = Buffer.from(buf.subarray(at + masked, at + masked + len));
        if (masked) for (let i = 0; i < len; i++) data[i] ^= mask[i & 3];
        const [fin, op] = [buf[0] & 128, buf[0] & 15];
        buf = buf.subarray(at + masked + len);
        if (op === 8) {
          this.frame(8, data);
          socket.end();
        } else if (op === 9) this.frame(10, data);
        else if (op <= 2) {
          parts.push(data);
          if (fin) {
            const text = Buffer.concat(parts).toString("utf8");
            parts = [];
            this.take(JSON.parse(text));
          }
        }
      }
    });
    const gone = () => (this.open = false);
    socket.on("close", gone);
    socket.on("end", gone);
    socket.on("error", gone);
  }

  take(event) {
    if (event.type.endsWith("input_audio.append") || event.type === "input_audio_buffer.append") {
      const pcm = Buffer.from(event.audio, "base64");
      for (let i = 0; i + 1 < pcm.length; i += 2) if (Math.abs(pcm.readInt16LE(i)) > 200) this.loud++;
      this.heard += pcm.length >> 1;
      return;
    }
    this.events.push(event);
    if (event.type === "session.start") this.send({ type: "session.started", session: { id: "s", model: event.session.model } });
    if (event.type === "session.close") {
      this.send({ type: "session.closed", reason: "close_requested", usage: { seconds: 20 } });
      this.frame(8, Buffer.alloc(0));
    }
    if (event.type === "session.update") this.send({ type: "session.updated", session: { model: this.model } });
    if (event.type === "conversation.item.create")
      this.send({ type: "conversation.item.added", item: { id: `item_${this.events.length}`, ...event.item } });
  }

  frame(op, data) {
    if (!this.open || this.socket.destroyed) return;
    const head =
      data.length < 126
        ? Buffer.from([128 | op, data.length])
        : data.length < 65536
          ? Buffer.from([128 | op, 126, data.length >> 8, data.length & 255])
          : (() => {
              const h = Buffer.alloc(10);
              h[0] = 128 | op;
              h[1] = 127;
              h.writeBigUInt64BE(BigInt(data.length), 2);
              return h;
            })();
    this.socket.write(Buffer.concat([head, data]));
  }

  send(event) {
    this.frame(1, Buffer.from(JSON.stringify(event)));
  }

  /** GPT-Live: an event of the backend that runs the tools. */
  backend(event) {
    this.send({ type: "response.event", delegation_id: "d1", event });
  }

  /** The connection breaks. */
  drop() {
    this.open = false;
    this.socket.destroy();
  }
}

const conns = [];
const openai = createServer((_, res) => res.writeHead(404).end());
openai.on("upgrade", (req, socket) => {
  const accept = createHash("sha1").update(`${req.headers["sec-websocket-key"]}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`).digest("base64");
  socket.write(`HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: ${accept}\r\n\r\n`);
  const conn = new Conn(socket, req.headers);
  conn.model = new URL(req.url, "http://x").searchParams.get("model");
  conns.push(conn);
});
await new Promise((r) => openai.listen(0, "127.0.0.1", r));

const TONE_HZ = 440;
/** `secs` of a pure tone as 16-bit audio, faded in and out: anything else in what's played is a fault. */
function tone(secs) {
  const n = Math.round(secs * RATE);
  const fade = 240;
  const out = Buffer.alloc(n * 2);
  for (let i = 0; i < n; i++) {
    const g = Math.min(1, i / fade, (n - 1 - i) / fade);
    out.writeInt16LE(Math.round(8000 * g * Math.sin((2 * Math.PI * TONE_HZ * i) / RATE)), i * 2);
  }
  return out;
}
/** Cuts audio into pieces of uneven length, as they come over the net. */
function* pieces(pcm, sizes = [2400, 1111, 3607, 1920, 2999]) {
  for (let at = 0, i = 0; at < pcm.length; i++) {
    const end = Math.min(pcm.length, at + sizes[i % sizes.length] * 2);
    yield pcm.subarray(at, end);
    at = end;
  }
}

// ---- the server and the browser --------------------------------------------------------------

// Saving an OpenAI key runs `codex login`, and CI has no Codex: one that only takes the key.
const binBase = process.env.TMPDIR ?? join(homedir(), ".cache");
mkdirSync(binBase, { recursive: true });
const bin = mkdtempSync(join(binBase, "kvt-smoke-K-bin-"));
process.on("exit", () => rmSync(bin, { recursive: true, force: true }));
writeFileSync(join(bin, "codex"), "#!/bin/sh\ncat >/dev/null\n", { mode: 0o755 });

const stack = await startStack({
  name: "K",
  serverPort,
  cdpPort,
  env: {
    KVISTCODE_REALTIME_URL: `ws://127.0.0.1:${openai.address().port}/`,
    PATH: `${bin}${delimiter}${process.env.PATH ?? ""}`,
  },
  chromeArgs: ["--use-fake-ui-for-media-stream", "--use-fake-device-for-media-stream"],
});
const { project } = stack;
{
  const g = (...args) => execFileSync("git", ["-c", "init.defaultBranch=main", ...args], { env: stack.env, stdio: "ignore" });
  g("init", "-q", project);
  g("-C", project, "config", "user.name", "Test");
  g("-C", project, "config", "user.email", "test@kvistcode.invalid");
  g("-C", project, "config", "commit.gpgsign", "false");
  writeFileSync(join(project, "a.txt"), "one\n");
  g("-C", project, "add", ".");
  g("-C", project, "commit", "-q", "-m", "first");
}
const link = stack.pair(true);
const list = await (await fetch(`http://127.0.0.1:${stack.cdpPort}/json/list`)).json();
const ws = new WebSocket(list.find((t) => t.type === "page").webSocketDebuggerUrl);
await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = j)));
let id = 0;
const pending = new Map();
const problems = [];
let stepNow = "start";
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
    problems.push(`exception: ${m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text} (in: ${stepNow})`);
  } else if (m.method === "Runtime.consoleAPICalled" && m.params.type === "error") {
    problems.push(`console.error: ${m.params.args.map((a) => a.value ?? a.description).join(" ")} (in: ${stepNow})`);
  } else if (m.method === "Network.responseReceived" && m.params.response.url.includes("/api/invoke/") && m.params.response.status >= 400) {
    problems.push(`${m.params.response.status} ${m.params.response.url.split("/api/invoke/")[1]} (in: ${stepNow})`);
  }
};
const js = async (expr) => {
  const r = await send("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
  return r.result.value;
};
async function until(what, check, ms = 20000) {
  const end = Date.now() + ms * patience;
  for (;;) {
    const v = await Promise.resolve().then(check).catch(() => null);
    if (v) return v;
    if (Date.now() > end) {
      const text = await js("(document.querySelector('[data-voice-panel]') ?? document.body).innerText.replace(/\\s+/g, ' ').slice(0, 1500)").catch(() => "");
      const shot = await send("Page.captureScreenshot", { format: "png" }).catch(() => null);
      if (shot) writeFileSync(`${shotPath}.failed.png`, Buffer.from(shot.data, "base64"));
      console.log(`page: ${text}\nproblems: ${[...new Set(problems)].join("; ")}`);
      for (const [i, c] of conns.entries())
        console.log(`connection ${i} (${c.open ? "open" : "closed"}, ${c.heard} samples heard): ${c.events.map((v) => v.type).join(" ")}`);
      throw new Error(`timed out waiting for ${what}`);
    }
    await sleep(100);
  }
}
const waitFor = (what, expr, ms) => until(what, () => js(expr), ms);
const step = (s) => {
  stepNow = s;
  console.log(`- ${s}`);
};
const failures = [];
const expect = (ok, what) => {
  console.log(`  ${ok ? "ok" : "FAIL"}: ${what}`);
  if (!ok) failures.push(what);
};
const PANEL = "document.querySelector('[data-voice-panel]')";
const panelSays = (text) => `(${PANEL}?.innerText ?? '').includes(${JSON.stringify(text)})`;
const button = (label, within = "document") =>
  `[...${within}.querySelectorAll('button')].find(e => e.offsetParent && !e.disabled && ((e.getAttribute('aria-label') || '').startsWith(${JSON.stringify(label)}) || e.innerText.trim().startsWith(${JSON.stringify(label)})))`;
/** A real click (the browser lets sound start only after one), once the button has stopped moving. */
async function click(label, within) {
  let was = "";
  const at = await until(`the "${label}" button`, async () => {
    const now = await js(
      `(() => { const e = ${button(label, within)}; if (!e) return null; const r = e.getBoundingClientRect(); const at = [r.x + r.width / 2, r.y + r.height / 2]; const top = document.elementFromPoint(...at); return e.contains(top) ? at : 'under ' + top?.outerHTML.slice(0, 200); })()`,
    );
    const still = Array.isArray(now) && JSON.stringify(now) === was;
    if (process.env.KVT_SMOKE_DEBUG) console.log(`  click ${label}: ${JSON.stringify(now)}`);
    was = JSON.stringify(now);
    return still && now;
  });
  for (const type of ["mouseMoved", "mousePressed", "mouseReleased"])
    await send("Input.dispatchMouseEvent", { type, x: at[0], y: at[1], button: "left", clickCount: 1 });
}
const invoke = (command, args = {}) =>
  js(`fetch('/api/invoke/${command}', { method: 'POST', headers: { Authorization: 'Bearer ' + localStorage.getItem('armada.token'), 'Content-Type': 'application/json' }, body: ${JSON.stringify(JSON.stringify(args))} }).then(async r => ({ status: r.status, body: await r.json().catch(() => null) }))`);
async function must(command, args) {
  const r = await invoke(command, args);
  if (r.status !== 200) throw new Error(`${command}: ${r.status} ${JSON.stringify(r.body)}`);
  return r.body;
}
async function type(text) {
  await js("document.querySelector('[data-va-type] input').focus()");
  await send("Input.insertText", { text });
  for (const t of ["keyDown", "keyUp"])
    await send("Input.dispatchKeyEvent", { type: t, key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, ...(t === "keyDown" ? { text: "\r" } : {}) });
}

/** In the page: notes when every piece of the voice was scheduled, and records what the voice's own
 * audio context gives the speakers. */
const recorder = `(() => {
  try { localStorage.setItem('kvistcode.tour.v1', '1') } catch {}
  const va = (window.__va = { pieces: [], blocks: [], stops: 0 });
  const isVoice = (ctx) => ctx instanceof AudioContext && ctx.sampleRate === ${RATE};
  const start = AudioBufferSourceNode.prototype.start;
  AudioBufferSourceNode.prototype.start = function (when, ...rest) {
    if (isVoice(this.context)) va.pieces.push([when * ${RATE}, this.buffer.length, this.context.currentTime * ${RATE}]);
    return start.call(this, when, ...rest);
  };
  const stop = AudioBufferSourceNode.prototype.stop;
  AudioBufferSourceNode.prototype.stop = function (...a) {
    if (isVoice(this.context)) va.stops++;
    return stop.apply(this, a);
  };
  const connect = AudioNode.prototype.connect;
  AudioNode.prototype.connect = function (to, ...rest) {
    if (to instanceof AudioDestinationNode && this instanceof GainNode && isVoice(this.context)) {
      const tap = (this.context.__tap ??= (() => {
        const p = this.context.createScriptProcessor(16384, 1, 1);
        p.onaudioprocess = (e) => va.blocks.push(new Float32Array(e.inputBuffer.getChannelData(0)));
        connect.call(p, this.context.destination);
        return p;
      })());
      connect.call(this, tap);
    }
    return connect.call(this, to, ...rest);
  };
  // What was played since the last call: seams between pieces, and faults in the tone itself.
  va.take = () => {
    const n = va.blocks.reduce((a, b) => a + b.length, 0);
    const x = new Float32Array(n);
    let at = 0;
    for (const b of va.blocks) { x.set(b, at); at += b.length; }
    let first = x.findIndex((v) => v !== 0);
    let last = n - 1;
    while (last >= 0 && x[last] === 0) last--;
    // A pure tone obeys x[i] = 2cos(w)x[i-1] - x[i-2]; a click or a gap doesn't.
    const k = 2 * Math.cos((2 * Math.PI * ${TONE_HZ}) / ${RATE});
    const clicks = [];
    let worst = 0;
    if (first >= 0) for (let i = first + 2; i <= last; i++) {
      const off = Math.abs(x[i] - k * x[i - 1] + x[i - 2]);
      worst = Math.max(worst, off);
      if (off > 0.0015) clicks.push(i - first);
    }
    let seams = 0;
    let late = 0;
    const p = va.pieces;
    for (let i = 0; i < p.length; i++) {
      if (i && Math.abs(p[i][0] - (p[i - 1][0] + p[i - 1][1])) > 0.01) seams++;
      if (p[i][0] < p[i][2]) late++;
    }
    const out = { pieces: p.length, scheduled: p.reduce((a, b) => a + b[1], 0), played: first < 0 ? 0 : last - first + 1,
      seams, late, worst, clicks: clicks.length, firstClicks: clicks.slice(0, 5), stops: va.stops };
    va.pieces = []; va.blocks = []; va.stops = 0;
    return out;
  };
})()`;
const played = () => js("window.__va.take()");
function checkSound(sound, sent, what) {
  console.log(`  sound: ${JSON.stringify(sound)}, sent ${sent}`);
  expect(sound.scheduled === sent, `${what}: every sample was played once`);
  expect(sound.seams === 0 && sound.late === 0, `${what}: the pieces follow each other without a gap`);
  // The tone's first and last samples are zero, so the recording is a few samples shorter.
  expect(sound.clicks === 0 && Math.abs(sound.played - sent) < 10, `${what}: the speakers got a clean tone`);
}
/** Says `text` with a tone of `secs`, GPT-Live's way: about as fast as it is spoken, unevenly. */
async function liveSays(conn, text, secs) {
  const pcm = tone(secs);
  const words = text.split(/(?= )/);
  const t0 = Date.now();
  let sent = 0;
  let i = 0;
  for (const piece of pieces(pcm)) {
    conn.send({ type: "session.output_audio.delta", delta: piece.toString("base64") });
    if (words.length) conn.send({ type: "session.output_transcript.delta", delta: words.shift(), start_ms: 0, end_ms: 200 });
    sent += piece.length / 2;
    // Every other piece comes a little late.
    const due = t0 + (sent / RATE) * 1000 - 100 + (i++ % 2 ? 60 : 0);
    await sleep(Math.max(0, due - Date.now()));
  }
  for (const w of words) conn.send({ type: "session.output_transcript.delta", delta: w, start_ms: 0, end_ms: 200 });
  return pcm.length / 2;
}
const captions = (text) => js(`(${PANEL}?.querySelector('[aria-label=Conversation]')?.innerText ?? '').split(${JSON.stringify(text)}).length - 1`);
const nth = (n) => until(`connection ${n + 1} to OpenAI`, () => conns[n]);
const sentTo = (conn, type, test = () => true) => until(`Kvistcode to send ${type}`, () => conn.events.find((e) => e.type === type && test(e)));

await send("Runtime.enable");
await send("Page.enable");
await send("Network.enable");
await send("Emulation.setFocusEmulationEnabled", { enabled: true });
await send("Emulation.setDeviceMetricsOverride", { width: 1440, height: 1000, deviceScaleFactor: 1, mobile: false });
await send("Page.addScriptToEvaluateOnNewDocument", { source: recorder });

step("pair, add an OpenAI key account and turn voice on");
await send("Page.navigate", { url: link });
await waitFor("the desktop UI or setup", "location.pathname === '/desktop/' && /New agent|Skip setup/.test(document.body.innerText)", 30000);
if (await js("document.body.innerText.includes('Skip setup')")) await click("Skip setup");
await waitFor("the desktop UI", "document.body.innerText.includes('New agent')");
const account = await must("create_account", {
  req: { provider: "codex", name: "Voice key", color: "#888888", authKind: "api_key", apiKey: KEY },
});
async function voiceSettings(change) {
  const { settings } = await must("get_state");
  await must("update_settings", { settings: { ...settings, voiceAssistant: { ...settings.voiceAssistant, ...change } } });
}
await voiceSettings({ enabled: true, accountId: account.id, model: "gpt-live-1.2", autoConfirm: false, headphones: true });
const grok = (await must("get_state")).accounts.find((a) => a.provider === "grok");
await must("create_agent", {
  req: { provider: "grok", accountId: grok.id, projectPath: project, prompt: "", title: "Browser check", worktree: false },
});

step("GPT-Live: start talking");
await click("Talk to Kvistcode");
let conn = await nth(0);
const started = await sentTo(conn, "session.start");
expect(conn.headers.authorization === `Bearer ${KEY}`, "the key goes to OpenAI");
expect(started.session.model === "gpt-live-1.2", "the chosen model is asked for");
await waitFor("the panel to listen", panelSays("Listening"));
await waitFor("the model's name in the panel", panelSays("GPT-Live 1.2"));
expect(true, "the panel shows GPT-Live 1.2");
await until("the microphone", () => conn.loud > 0);
{
  const [from, t0] = [conn.heard, Date.now()];
  await sleep(3000);
  const rate = (conn.heard - from) / ((Date.now() - t0) / 1000);
  expect(Math.abs(rate / RATE - 1) < 0.15, `the microphone arrives in full (${Math.round(rate)} samples a second)`);
}

step("a reply is spoken and written once");
await played();
let sent = await liveSays(conn, "Your storefront agent is done.", 4);
expect(await js(panelSays("Speaking")), "the panel says Speaking");
await waitFor("the caption", panelSays("Your storefront agent is done."));
await sleep(1800);
checkSound(await played(), sent, "GPT-Live");
expect((await captions("Your storefront agent is done.")) === 1, "one caption");
await waitFor("the panel to listen again", panelSays("Listening"));

step("type a question; a tool answers it");
await type("What are my agents doing?");
await sentTo(conn, "response.item.create", (e) => JSON.stringify(e.item).includes("What are my agents doing?"));
await sentTo(conn, "session.thinking.append", (e) => e.content.includes("Reply to that aloud now"));
expect((await js("document.querySelector('[data-va-type] input').value")) === "", "the field is empty again");
conn.send({ type: "session.delegation.created", offset_ms: 1, delegation: { id: "d1", type: "delegation", target: "responses", response_id: "r1" } });
conn.backend({ type: "response.created", response: { id: "r1" } });
const call = (callId, name, args) =>
  conn.backend({ type: "response.output_item.done", item: { type: "function_call", id: `fc_${callId}`, call_id: callId, name, arguments: JSON.stringify(args) } });
const completed = (rid) =>
  conn.backend({ type: "response.completed", response: { id: rid, output: [], usage: { input_tokens: 1000, input_tokens_details: { cached_tokens: 0 }, output_tokens: 100 } } });
const output = async (callId) =>
  (await sentTo(conn, "response.item.create", (e) => e.item.type === "function_call_output" && e.item.call_id === callId)).item.output;
call("c1", "list_agents", {});
expect((await output("c1")).includes("Browser check"), "list_agents names the agent");
completed("r1");
await sentTo(conn, "response.create"); // every result is in: go on
conn.backend({ type: "response.created", response: { id: "r2" } });
completed("r2");
await liveSays(conn, "One agent, and it is waiting.", 1);
await waitFor("the answer's caption", panelSays("One agent, and it is waiting."));
expect((await captions("What are my agents doing?")) === 1, "the question is in the conversation once");

step("a new agent waits for Confirm");
const titles = async () => (await must("get_state")).agents.map((a) => a.title);
const before = (await titles()).length;
conn.backend({ type: "response.created", response: { id: "r3" } });
call("c2", "start_agent", { provider: "grok", project: project.split("/").pop(), prompt: "Say hello" });
completed("r3");
await waitFor("the card", panelSays("Needs your OK"));
await output("c2");
await sleep(500);
expect((await titles()).length === before, "nothing starts before the OK");
{
  await sleep(300);
  const shot = await send("Page.captureScreenshot", { format: "png" });
  writeFileSync(shotPath, Buffer.from(shot.data, "base64"));
}
await click("Confirm", PANEL);
await until("the new agent", async () => (await titles()).length === before + 1);
await waitFor("the action in the conversation", `!!${PANEL}.querySelector('[data-va-action=done]')`);
expect(await js(`!${panelSays("Needs your OK")}`), "the card is gone");

step("mute closes the microphone and the connection; unmute goes on");
await click("Mute microphone", PANEL);
await waitFor("the panel to rest", panelSays("Nothing is sent to OpenAI."));
await until("the connection to close", () => !conn.open);
const quiet = conn.heard;
await sleep(1200);
expect(conn.heard === quiet && conns.length === 1, "nothing is sent while muted");
await click("Unmute", PANEL);
conn = await nth(1);
const again = await sentTo(conn, "session.start");
expect(JSON.stringify(again.session.input ?? "").includes("One agent, and it is waiting."), "the new connection knows the conversation");
await waitFor("the panel to listen", panelSays("Listening"));
await until("the microphone again", () => conn.loud > 0);

step("reload: the conversation goes on");
await send("Page.reload");
await waitFor("the page", "document.body.innerText.includes('New agent')", 30000);
await waitFor("the panel", panelSays("One agent, and it is waiting."));
await waitFor("the model's name", panelSays("GPT-Live 1.2"));
// The browser may hold the sound back until a click.
if (await waitFor("a note to click", panelSays("Click anywhere"), 2500).catch(() => false)) {
  for (const type of ["mousePressed", "mouseReleased"])
    await send("Input.dispatchMouseEvent", { type, x: 700, y: 900, button: "left", clickCount: 1 });
  await waitFor("the note to go", `!${panelSays("Click anywhere")}`);
}
const heardThen = conn.loud;
await until("the microphone after the reload", () => conn.loud > heardThen);
expect(conn.open && conns.length === 2, "the same connection to OpenAI");
await played();
sent = await liveSays(conn, "Still here.", 2);
await waitFor("its caption", panelSays("Still here."));
await sleep(1800);
checkSound(await played(), sent, "after a reload");

step("OpenAI's connection breaks: it comes back by itself");
conn.drop();
conn = await nth(2);
await sentTo(conn, "session.start");
await waitFor("the panel to listen", panelSays("Listening"));
await until("the microphone again", () => conn.loud > 0);
expect((await captions("Still here.")) === 1, "the conversation isn't doubled");

step("End");
await click("End voice assistant", PANEL);
await until("the goodbye", () => conn.events.some((e) => e.type === "session.close"));
await waitFor("the panel to say so", panelSays("Ended"));
expect((await must("va_active")) === false, "the session is over on the server");
const usage = await must("va_usage");
expect(usage.costUsd > 0 && usage.sessions === 1, `its cost was written down (${JSON.stringify(usage)})`);

step("GPT-Realtime: a reply that comes in one burst");
await voiceSettings({ model: "gpt-realtime-2.1" });
await click("Talk again", PANEL);
conn = await nth(3);
await sentTo(conn, "session.update");
await waitFor("the model's name", panelSays("GPT-Realtime 2.1"));
await waitFor("the panel to listen", panelSays("Listening"));
await until("the microphone", () => conn.loud > 0);
await type("Say something");
await sentTo(conn, "conversation.item.create", (e) => JSON.stringify(e.item).includes("Say something"));
await sentTo(conn, "response.create");
function realtimeSays(rid, text, secs) {
  const pcm = tone(secs);
  const item = `item_${rid}`;
  conn.send({ type: "response.created", response: { id: rid } });
  for (const piece of pieces(pcm)) conn.send({ type: "response.output_audio.delta", response_id: rid, item_id: item, delta: piece.toString("base64") });
  conn.send({ type: "response.output_audio_transcript.delta", item_id: item, delta: text });
  conn.send({ type: "response.output_audio.done", item_id: item });
  conn.send({ type: "response.output_audio_transcript.done", item_id: item, transcript: text });
  conn.send({ type: "response.done", response: { id: rid, status: "completed", usage: { input_tokens: 100, output_tokens: 100 } } });
  return pcm.length / 2;
}
await played();
sent = realtimeSays("r1", "Here is something.", 4);
await waitFor("the caption", panelSays("Here is something."));
await sleep(5500);
checkSound(await played(), sent, "GPT-Realtime");
expect((await captions("Here is something.")) === 1, "one caption");

step("talk over a long reply: it stops at once");
realtimeSays("r2", "This is a long story.", 20);
await until("the voice", () => js("window.__va.pieces.length > 0"));
await sleep(3000);
const spokeAt = Date.now();
conn.send({ type: "input_audio_buffer.speech_started", audio_start_ms: 0, item_id: "u1" });
await waitFor("the voice to stop", "window.__va.stops > 0", 3000);
console.log(`  stopped after about ${Date.now() - spokeAt} ms`);
const cut = await sentTo(conn, "conversation.item.truncate");
expect(cut.item_id === "item_r2" && cut.audio_end_ms > 1500 && cut.audio_end_ms < 4500, `OpenAI is told how much was heard (${cut.audio_end_ms} ms)`);
await sleep(1000);
await played();
await sleep(1500);
expect((await played()).played === 0, "nothing of it is played later");

step("End again, and look back");
await click("End voice assistant", PANEL);
await until("the connection to close", () => !conn.open);
await waitFor("the panel to say so", panelSays("Ended"));
expect(conns.length === 4, `no connection too many (${conns.length})`);
expect(!readFileSync(stack.serverLog, "utf8").includes(KEY), "the key isn't in the server's log");
expect(!(await js("document.documentElement.outerHTML")).includes(KEY), "nor in the page");

console.log(problems.length ? `problems:\n  ${[...new Set(problems)].join("\n  ")}` : "no page errors");
ws.close();
openai.close();
openai.closeAllConnections();
for (const c of conns) c.socket.destroy();
const ok = !failures.length && !problems.length;
console.log(ok ? "PASS" : `FAIL${failures.length ? `: ${failures.join("; ")}` : ""}`);
process.exit(ok ? 0 : 1);
