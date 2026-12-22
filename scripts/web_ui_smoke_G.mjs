// Chunk G of the web UI in a real browser: the bottom-panel terminal, a preview served under the
// server's own origin, and what a browser paired with phone access sees instead. Starts its own
// scratch server (the ACP mock as Grok) and headless Chrome with a temp profile, like
// scripts/web_ui_smoke.mjs (scripts/web_ui_smoke_lib.mjs), pairs one browser with full access and
// one with phone access, and stops both by pid at the end. Needs `npm run build:web` in
// apps/desktop, then `cargo build -p kvistcode-server`.
//
// node scripts/web_ui_smoke_G.mjs [server port=48240] [cdp port=48241] [free port=48242] [screenshot=target/web-ui-G.png]
//
// The free port (or one of the 7 after it) runs a stand-in dev server for the preview check.
import { createServer } from "node:http";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { patience, retry, root, startStack } from "./web_ui_smoke_lib.mjs";

const [serverPort = "48240", cdpPort = "48241", devPort = "48242", shotPath = join(root, "target/web-ui-G.png")] = process.argv.slice(2);
const stack = await startStack({ name: "G", serverPort, cdpPort });
const { project } = stack;
writeFileSync(join(project, "package.json"), '{"name":"demo","scripts":{"hello":"echo hi"}}\n');
writeFileSync(join(project, "README.md"), "# demo\n");
const port = stack.cdpPort;
const fullLink = stack.pair(true).replace("/#pair=", "/desktop/#pair=");
const phoneLink = stack.pair(false).replace("/#pair=", "/desktop/#pair=");
const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
const ws = new WebSocket(list.find((t) => t.type === "page").webSocketDebuggerUrl);
await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = j)));
let id = 0;
const pending = new Map();
const problems = [];
const termCalls = [];
const previewNet = [];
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
  } else if (m.method === "Page.javascriptDialogOpening") {
    send("Page.handleJavaScriptDialog", { accept: true, promptText: project });
  } else if (m.method === "Runtime.exceptionThrown") {
    problems.push(`exception: ${m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text}`);
  } else if (m.method === "Runtime.consoleAPICalled" && m.params.type === "error") {
    problems.push(`console.error: ${m.params.args.map((a) => a.value ?? a.description).join(" ")}`);
  } else if (m.method === "Network.requestWillBeSent" && (m.params.documentURL ?? "").includes("/preview/")) {
    previewNet.push(`${m.params.request.method} ${m.params.request.url} referer=${m.params.request.headers.Referer ?? "-"} redirect=${m.params.redirectResponse?.status ?? "-"}`);
  } else if (m.method === "Network.loadingFailed") {
    previewNet.push(`failed ${m.params.requestId} ${m.params.errorText} ${m.params.corsErrorStatus ? JSON.stringify(m.params.corsErrorStatus) : ""}`);
  } else if (m.method === "Network.requestWillBeSent" && m.params.request.url.includes("/api/invoke/terminal_")) {
    termCalls.push(`${m.params.request.url.split("/api/invoke/")[1]} ${m.params.request.postData ?? ""}`);
  } else if (m.method === "Network.responseReceived" && m.params.response.url.includes("/api/invoke/") && m.params.response.status >= 400) {
    problems.push(`${m.params.response.status} ${m.params.response.url.split("/api/invoke/")[1]}`);
  }
};
const js = async (expr) => {
  const r = await send("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
  return r.result.value;
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
async function waitFor(what, expr, ms = 20000) {
  const end = Date.now() + ms * patience;
  for (;;) {
    const v = await js(expr).catch(() => null);
    if (v) return v;
    if (Date.now() > end) {
      const page = await js("location.href + ' | ' + document.body.innerText.replace(/\\s+/g, ' ').slice(0, 1500)").catch(() => "?");
      console.log(`page: ${page}`);
      throw new Error(`timed out waiting for ${what}`);
    }
    await sleep(250);
  }
}
const step = (s) => console.log(`- ${s}`);
const check = (ok, what) => {
  if (!ok) throw new Error(`FAILED: ${what}`);
  step(`ok: ${what}`);
};
const clickLabel = (label) =>
  js(`(() => { const b = [...document.querySelectorAll('button,[role=menuitem],[role=option],[role=menuitemradio]')]
      .find(e => e.offsetParent && ((e.getAttribute('aria-label') || '').startsWith(${JSON.stringify(label)}) || e.innerText.trim().startsWith(${JSON.stringify(label)})));
      if (!b) return false; b.click(); return true; })()`);
async function mouseAt(expr) {
  const at = await js(`(() => { const e = ${expr}; if (!e) return null; const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
  if (!at) return false;
  for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
    await send("Input.dispatchMouseEvent", { type, x: at[0], y: at[1], button: "left", clickCount: 1 });
  }
  return true;
}
const key = async (k, code, vk, extra = {}) => {
  await send("Input.dispatchKeyEvent", { type: "keyDown", key: k, code, windowsVirtualKeyCode: vk, ...extra });
  await send("Input.dispatchKeyEvent", { type: "keyUp", key: k, code, windowsVirtualKeyCode: vk, modifiers: extra.modifiers ?? 0 });
};
const invoke = (command, args = {}) =>
  js(`fetch('/api/invoke/${command}', { method: 'POST', headers: { 'Content-Type': 'application/json', Authorization: 'Bearer ' + localStorage.getItem('armada.token') }, body: JSON.stringify(${JSON.stringify(args)}) })
      .then(async r => ({ status: r.status, body: await r.text() }))`);

async function openUi(link) {
  step(`open ${link.replace(/#pair=.*/, "#pair=…")}`);
  await send("Page.navigate", { url: link });
  // A fresh server starts with setup (onboarding): skip it.
  await waitFor("the desktop UI or setup", "location.pathname === '/desktop/' && /New agent|Skip setup/.test(document.body.innerText)");
  if (await js("document.body.innerText.includes('Skip setup')")) await clickLabel("Skip setup");
  await waitFor("the desktop UI", "location.pathname === '/desktop/' && document.body.innerText.includes('New agent')");
  if (await js("document.body.innerText.includes('Quick tour')")) {
    await clickLabel("Skip tour");
    await waitFor("the tour to close", "!document.body.innerText.includes('Quick tour')");
  }
}
const panelShown = "!!document.querySelector('[role=tablist][aria-label=Terminals]') || [...document.querySelectorAll('[role=note]')].some(n => n.innerText.includes(\"can't open a terminal\"))";
async function showTerminalPanel() {
  if (await js(panelShown)) return;
  // Ctrl+` (the workspace panel), else the header button.
  await js("document.body.focus()");
  await key("`", "Backquote", 192, { modifiers: 2 });
  await sleep(500);
  if (!(await js(panelShown))) await clickLabel("Terminal panel");
  await waitFor("the terminal panel", panelShown).catch(async (e) => {
    console.log(`page: ${await js("location.href + ' | ' + document.body.innerText.replace(/\\s+/g, ' ').slice(0, 1500)")}`);
    throw e;
  });
}

await send("Runtime.enable");
await send("Page.enable");
// The first-run tour opens a moment after load (later on a slow machine): mark it seen so it
// never covers the flow.
await send("Page.addScriptToEvaluateOnNewDocument", { source: "try { localStorage.setItem('kvistcode.tour.v1', '1') } catch {}" });
await send("Network.enable");
await send("Emulation.setFocusEmulationEnabled", { enabled: true });
await send("Emulation.setDeviceMetricsOverride", { width: 1600, height: 1000, deviceScaleFactor: 1, mobile: false });

// ---- Full access: start an agent in the project folder (as scripts/web_ui_smoke.mjs does).
await openUi(fullLink);
await mouseAt("[...document.querySelectorAll('button')].find(b => (b.getAttribute('aria-label')||'').startsWith('Agent: '))");
await waitFor("the agent picker", "!!document.querySelector('[role=menu]')");
const grok = "[...document.querySelectorAll('[role=menu] div')].find(e => e.children.length === 0 && e.textContent.trim() === 'Grok')?.parentElement?.querySelector('[role=menuitem]')";
if (!(await mouseAt(grok))) throw new Error("no Grok in the agent picker");
await waitFor("the picker to close", "!document.querySelector('[role=menu]')");
await mouseAt("[...document.querySelectorAll('button')].find(b => b.getAttribute('aria-label') === 'Choose a project folder' || (b.getAttribute('aria-label')||'').startsWith('Project folder: '))");
await waitFor("the folder popover", "[...document.querySelectorAll('button')].some(b => b.offsetParent && b.innerText.trim().startsWith('Browse'))");
await clickLabel("Browse");
// The server's folder browser (as scripts/web_ui_smoke.mjs): type the path, use it.
await waitFor("the folder browser", "!!document.querySelector('button[title=\"Type a path\"]:not(:disabled)')");
await js("document.querySelector('button[title=\"Type a path\"]').click()");
await waitFor("the path field", "!!document.querySelector('input[aria-label=\"Folder path\"]')");
await js("document.querySelector('input[aria-label=\"Folder path\"]').select()");
await send("Input.insertText", { text: project });
await key("Enter", "Enter", 13, { text: "\r" });
await waitFor("the project folder", `document.querySelector('button[title="Type a path"]:not(:disabled)')?.innerText.trim() === ${JSON.stringify(project.split("/").pop())}`);
await clickLabel("Use this folder");
await waitFor("the folder to be set","[...document.querySelectorAll('button')].some(b => (b.getAttribute('aria-label')||'').startsWith('Project folder: '))");
await key("Escape", "Escape", 27);
await sleep(300);
if (await js("[...document.querySelectorAll('button')].find(b => (b.getAttribute('aria-label')||'').startsWith('Isolated git worktree'))?.getAttribute('aria-pressed') === 'true'")) {
  await clickLabel("Isolated git worktree");
}
await js("document.querySelector('textarea').focus()");
await send("Input.insertText", { text: "Hello from chunk G" });
await sleep(200);
// A slow machine may still be loading the account or the folder: only an enabled button starts.
await waitFor("Start agent to be enabled", "[...document.querySelectorAll('button')].some(b => b.offsetParent && !b.disabled && ((b.getAttribute('aria-label') || '').startsWith('Start agent') || b.innerText.trim().startsWith('Start agent')))");
if (!(await clickLabel("Start agent"))) throw new Error("no Start agent button");
await waitFor("the agent to start", "document.body.innerText.includes('Hello from chunk G') && !document.body.innerText.includes('Start agent')");
const answered = await waitFor(
  "the reply or a permission card",
  "document.body.innerText.includes('You said: Hello from chunk G') ? 'replied' : ([...document.querySelectorAll('button')].find(b => b.offsetParent && b.innerText.trim().startsWith('Allow')) ? 'asked' : null)",
  30000,
);
if (answered === "asked") await clickLabel("Allow");
await waitFor("the reply", "document.body.innerText.includes('You said: Hello from chunk G')", 30000);
step("agent started and replied");

// ---- The bottom-panel terminal: a shell on the server, in the agent's folder, over SSE.
await showTerminalPanel();
await waitFor("a terminal", "!!document.querySelector('.xterm .xterm-rows')", 20000);
await waitFor("the shell prompt", "document.querySelector('.xterm .xterm-rows').innerText.trim().length > 0", 20000);
// A loaded machine is still starting the shell when its first prompt shows (it draws it again,
// and what was typed before that can be lost): wait until the screen holds still for a second.
const termText = () => js("document.querySelector('.xterm .xterm-rows').innerText");
for (let seen = await termText(), since = Date.now(), end = Date.now() + 10000 * patience; Date.now() - since < 1000 && Date.now() < end; ) {
  await sleep(200);
  const now = await termText();
  if (now !== seen) [seen, since] = [now, Date.now()];
}
await mouseAt("document.querySelector('.xterm .xterm-screen')");
await sleep(200);
await js("document.querySelector('.xterm-helper-textarea').focus()");
await send("Input.insertText", { text: "echo hello-from-$((6*7)) && pwd && ls" });
const t0 = Date.now();
// Enter again if the line is still waiting (a lost Enter, as above); the output is checked below.
await retry(
  () => key("Enter", "Enter", 13, { text: "\r" }),
  async () => (await termText()).includes("hello-from-42"),
  { tries: 2, ms: 8000, what: "the command's output" },
);
await waitFor("the command's output", "document.querySelector('.xterm .xterm-rows').innerText.includes('hello-from-42')", 15000).catch(async (e) => {
  console.log(`terminal shows:\n${await js("document.querySelector('.xterm .xterm-rows').innerText")}\nterminal calls: ${termCalls.join("; ")}\nactive: ${await js("document.activeElement?.outerHTML.slice(0, 200) + ' | ' + document.activeElement?.innerText")}\nproblems: ${problems.join("; ")}`);
  throw e;
});
const rows = await js("document.querySelector('.xterm .xterm-rows').innerText");
check(rows.includes(project.split("/").pop()), `terminal ran a command in the agent's folder (output in ${Date.now() - t0} ms)`);
await sleep(600);
const shot = await send("Page.captureScreenshot", { format: "png" });
writeFileSync(shotPath, Buffer.from(shot.data, "base64"));
step(`screenshot: ${shotPath}`);

// ---- Preview: mounted at /preview/<secret>/ on the server's origin, in an opaque sandbox.
const seen = [];
const dev = createServer((req, res) => {
  seen.push(req.url);
  if (req.url === "/") {
    res.writeHead(200, { "Content-Type": "text/html" });
    res.end(`<!doctype html><html><head><title>dev</title></head><body><h1>dev page</h1><img src="/pic.svg">
<script>
  const leak = (() => { try { return String(parent.document.title || 'leak'); } catch { return 'blocked'; } })();
  const store = (() => { try { return localStorage.getItem('armada.token') ? 'leak' : 'empty'; } catch { return 'blocked'; } })();
  Promise.all([
    fetch('/api/invoke/get_state', { method: 'POST' }).then((r) => r.text(), (e) => 'error: ' + e),
    import('/mod.js').then((m) => m.v, (e) => 'error: ' + e),
  ]).then(([t, mod]) => parent.postMessage({ probe: t, mod, leak, store, at: location.pathname }, '*'));
</script>`);
  } else if (req.url === "/mod.js") {
    res.writeHead(200, { "Content-Type": "text/javascript" });
    res.end('export const v = "module loaded";');
  } else if (req.url === "/api/invoke/get_state") {
    res.writeHead(200, { "Content-Type": "text/plain" });
    res.end("answered by the dev server");
  } else if (req.url === "/pic.svg") {
    res.writeHead(200, { "Content-Type": "image/svg+xml" });
    res.end('<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"/>');
  } else {
    res.writeHead(404).end();
  }
});
// A busy machine may have the port as some connection's source port for a moment: try the next few.
let devAt = 0;
for (let p = Number(devPort); !devAt && p < Number(devPort) + 8; p++) {
  devAt = await new Promise((r) => {
    dev.once("error", () => r(0));
    dev.listen(p, "127.0.0.1", () => r(p));
  });
}
if (!devAt) throw new Error(`no free port from ${devPort}`);
const agentId = await js("fetch('/api/invoke/get_state', { method: 'POST', headers: { Authorization: 'Bearer ' + localStorage.getItem('armada.token') } }).then(r => r.json()).then(s => s.agents[0].id)");
const started = await invoke("preview_proxy_start", { agentId, target: `http://localhost:${devAt}/` });
check(started.status === 200, `preview_proxy_start answered ${started.status}`);
const info = JSON.parse(started.body);
check(/^\/preview\/[0-9a-f]{64}\/$/.test(new URL(info.url, "http://x").pathname), `preview mounted under a secret path (${info.url.replace(/[0-9a-f]{64}/, "<secret>")})`);
const probe = await js(`new Promise((resolve) => {
  const f = document.createElement('iframe');
  f.setAttribute('sandbox', 'allow-scripts allow-forms');
  f.style.cssText = 'position:fixed;left:0;top:0;width:10px;height:10px;opacity:0';
  addEventListener('message', (e) => { if (e.source === f.contentWindow && e.data?.probe) { f.remove(); resolve(e.data); } });
  setTimeout(() => resolve({ probe: 'timeout' }), 10000);
  f.src = new URL(${JSON.stringify(info.url)}, location.origin).href;
  document.body.appendChild(f);
})`);
if (probe.probe !== "answered by the dev server") console.log(`preview requests:\n  ${previewNet.join("\n  ")}\ndev server saw: ${seen.join(" ")}`);
check(probe.probe === "answered by the dev server", `a root-relative request from the page stayed inside the preview (got "${probe.probe}")`);
check(probe.mod === "module loaded", `a root-relative module import stayed inside the preview (got "${probe.mod}")`);
check(probe.leak === "blocked" && probe.store === "blocked", "the page can't read the app's window or storage");
check(seen.includes("/pic.svg"), "subresources load through the preview");
const direct = await js(`fetch(new URL(${JSON.stringify(info.url)}, location.origin)).then(r => r.headers.get('content-security-policy'))`);
check((direct ?? "").startsWith("sandbox"), `mounted responses carry "${direct}"`);
await invoke("preview_proxy_stop", { agentId });
const ended = await js(`fetch(new URL(${JSON.stringify(info.url)}, location.origin)).then(r => r.status)`);
check(ended === 404, "a stopped preview's address is gone");
dev.close();

// ---- Phone access: the same UI explains how to pair again; the server refuses the commands.
await js("localStorage.removeItem('armada.token')");
await send("Page.navigate", { url: "about:blank" }); // else only the #fragment changes: no new page
await sleep(300);
await openUi(phoneLink).catch(async (e) => {
  console.log(`at ${await js("location.href")}: ${await js("document.body.innerText.slice(0, 300)")}`);
  throw e;
});
const refused = await invoke("workspace_terminal_open", { agentId });
check(refused.status === 403 && refused.body.includes("--pair --full"), `workspace_terminal_open refused for phone access (${refused.status})`);
const save = await invoke("save_workspace_file", { agentId, path: "notes.txt", content: "x" });
check(save.status === 403, `save_workspace_file refused for phone access (${save.status})`);
// Ctrl+1: the first agent.
await js("document.body.focus()");
await key("1", "Digit1", 49, { modifiers: 2 });
await waitFor("the agent", "document.body.innerText.includes('You said: Hello from chunk G')");
await showTerminalPanel();
const note = await waitFor("the re-pair notice", "[...document.querySelectorAll('[role=note]')].map(n => n.innerText).find(t => t.includes('kvistcode-server --pair --full'))");
check(note.includes("This browser can't open a terminal on the server"), "the terminal panel shows the re-pair notice");

// The refusals above are expected; anything else counts.
const unexpected = [...new Set(problems)].filter((p) => !/^403 (workspace_terminal_open|save_workspace_file)/.test(p));
console.log(unexpected.length ? `problems:\n  ${unexpected.join("\n  ")}` : "no page errors");
ws.close();
process.exit(unexpected.length ? 1 : 0);
