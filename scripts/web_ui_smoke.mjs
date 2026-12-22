// Drives the desktop web UI served by kvistcode-server through a real browser, over the
// Chrome DevTools Protocol (no dependencies: Node 22+'s WebSocket). One session, so the page
// keeps focus and CSS animations run. Starts its own scratch server (the ACP mock as Grok,
// memory secrets, no tool updates, a temp HOME and data dir) and a headless Chrome with a temp
// profile (scripts/web_ui_smoke_lib.mjs), pairs with `kvistcode-server --pair`, and stops both
// by pid at the end. Needs `npm run build:web` in apps/desktop, then `cargo build -p kvistcode-server`.
//
// node scripts/web_ui_smoke.mjs [server port=48080] [cdp port=48081] [screenshot=target/web-ui-base.png]
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { patience, root, startStack } from "./web_ui_smoke_lib.mjs";

const [serverPort = "48080", cdpPort = "48081", shotPath = join(root, "target/web-ui-base.png")] = process.argv.slice(2);
const stack = await startStack({ name: "base", serverPort, cdpPort });
const port = stack.cdpPort;
const url = stack.pair(false);
const project = stack.project;
const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
const ws = new WebSocket(list.find((t) => t.type === "page").webSocketDebuggerUrl);
await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = j)));
let id = 0;
const pending = new Map();
const problems = [];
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
    console.log(`dialog: ${m.params.type} "${m.params.message}" -> ${project}`);
    send("Page.handleJavaScriptDialog", { accept: true, promptText: project });
  } else if (m.method === "Runtime.exceptionThrown") {
    problems.push(`exception: ${m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text}`);
  } else if (m.method === "Runtime.consoleAPICalled" && m.params.type === "error") {
    problems.push(`console.error: ${m.params.args.map((a) => a.value ?? a.description).join(" ")}`);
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
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(250);
  }
}
const step = (s) => console.log(`- ${s}`);
const clickLabel = (label) =>
  js(`(() => { const b = [...document.querySelectorAll('button,[role=menuitem],[role=option],[role=menuitemradio]')]
      .find(e => e.offsetParent && ((e.getAttribute('aria-label') || '').startsWith(${JSON.stringify(label)}) || e.innerText.trim().startsWith(${JSON.stringify(label)})));
      if (!b) return false; b.click(); return true; })()`);

await send("Runtime.enable");
await send("Page.enable");
await send("Network.enable");
await send("Emulation.setFocusEmulationEnabled", { enabled: true });
await send("Emulation.setDeviceMetricsOverride", { width: 1600, height: 1000, deviceScaleFactor: 1, mobile: false });
// The first-run tour opens a moment after load; mark it seen so it never covers the flow.
await send("Page.addScriptToEvaluateOnNewDocument", { source: "try { localStorage.setItem('kvistcode.tour.v1', '1') } catch {}" });

step(`open ${url.replace(/#pair=.*/, "#pair=…")}`);
await send("Page.navigate", { url });
// A fresh server starts with setup (onboarding): skip it.
await waitFor("the desktop UI or setup", "location.pathname === '/desktop/' && /New agent|Skip setup/.test(document.body.innerText)");
if (await js("document.body.innerText.includes('Skip setup')")) {
  step("setup shown: skip it");
  await clickLabel("Skip setup");
}
await waitFor("the desktop UI", "location.pathname === '/desktop/' && document.body.innerText.includes('New agent')");
step(`at ${await js("location.href")} (wide screen → desktop UI), paired: ${await js("!!localStorage.getItem('armada.token')")}`);
if (await js("document.body.innerText.includes('Quick tour')")) {
  await clickLabel("Skip tour");
  await waitFor("the tour to close", "!document.body.innerText.includes('Quick tour')");
}
const agentCount = () =>
  js("fetch('/api/invoke/get_state', { method: 'POST', headers: { Authorization: 'Bearer ' + localStorage.getItem('armada.token') } }).then(r => r.json()).then(s => s.agents.length)");
const agentsBefore = await agentCount();
step(`agent list rendered: ${await js("document.querySelector('aside, nav')?.innerText.replace(/\\s+/g, ' ').slice(0, 120)")} (${agentsBefore} agents on the server)`);

// Provider: the mock answers as Grok. Radix menus open on real pointer events.
async function mouseAt(expr) {
  const at = await js(`(() => { const e = ${expr}; if (!e) return null; const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`);
  if (!at) return false;
  for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
    await send("Input.dispatchMouseEvent", { type, x: at[0], y: at[1], button: "left", clickCount: 1 });
  }
  return true;
}
await mouseAt("[...document.querySelectorAll('button')].find(b => (b.getAttribute('aria-label')||'').startsWith('Agent: '))");
await waitFor("the agent picker", "!!document.querySelector('[role=menu]')");
const grok = "[...document.querySelectorAll('[role=menu] div')].find(e => e.children.length === 0 && e.textContent.trim() === 'Grok')?.parentElement?.querySelector('[role=menuitem]')";
if (!(await mouseAt(grok))) throw new Error("no Grok in the agent picker");
await waitFor("the picker to close", "!document.querySelector('[role=menu]')");
step(`provider: ${await js("[...document.querySelectorAll('button')].find(b => (b.getAttribute('aria-label')||'').startsWith('Agent: '))?.getAttribute('aria-label')")}`);

// Folder (the server's folder browser: type the path, use it), no worktree (the folder isn't a git repo).
await mouseAt("[...document.querySelectorAll('button')].find(b => b.getAttribute('aria-label') === 'Choose a project folder' || (b.getAttribute('aria-label')||'').startsWith('Project folder: '))");
await waitFor("the folder popover", "[...document.querySelectorAll('button')].some(b => b.offsetParent && b.innerText.trim().startsWith('Browse'))");
await clickLabel("Browse");
await waitFor("the folder browser", "!!document.querySelector('button[title=\"Type a path\"]:not(:disabled)')");
await js("document.querySelector('button[title=\"Type a path\"]').click()");
await waitFor("the path field", "!!document.querySelector('input[aria-label=\"Folder path\"]')");
await js("document.querySelector('input[aria-label=\"Folder path\"]').select()");
await send("Input.insertText", { text: project });
await send("Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" });
await send("Input.dispatchKeyEvent", { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 });
await waitFor("the project folder", `document.querySelector('button[title="Type a path"]:not(:disabled)')?.innerText.trim() === ${JSON.stringify(project.split("/").pop())}`);
await clickLabel("Use this folder");
await waitFor("the folder to be set", "[...document.querySelectorAll('button')].some(b => (b.getAttribute('aria-label')||'').startsWith('Project folder: '))");
step(`folder: ${await js("[...document.querySelectorAll('button')].find(b => (b.getAttribute('aria-label')||'').startsWith('Project folder: ')).getAttribute('aria-label')")}`);
await send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
await send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
await sleep(300);
if (await js("[...document.querySelectorAll('button')].find(b => (b.getAttribute('aria-label')||'').startsWith('Isolated git worktree'))?.getAttribute('aria-pressed') === 'true'")) {
  await clickLabel("Isolated git worktree");
}

await js("document.querySelector('textarea').focus()");
await send("Input.insertText", { text: "Hello from the browser" });
await sleep(200);
step("start agent");
await clickLabel("Start agent");
await waitFor("the agent to start", "document.querySelectorAll('textarea').length > 0 && document.body.innerText.includes('Hello from the browser')");

// The mock asks before running `ls`.
const answered = await waitFor(
  "the reply or a permission card",
  "document.body.innerText.includes('You said: Hello from the browser') ? 'replied' : ([...document.querySelectorAll('button')].find(b => b.offsetParent && b.innerText.trim().startsWith('Allow')) ? 'asked' : null)",
  30000,
);
if (answered === "asked") {
  step("permission card shown: Allow");
  await clickLabel("Allow");
}
await waitFor("the first reply", "document.body.innerText.includes('You said: Hello from the browser')", 30000);
step(`first reply streamed in over SSE (${await agentCount()} agents on the server now)`);

// A second prompt from the agent's own composer (send_prompt).
await waitFor("the composer to be idle", "!!document.querySelector('textarea') && !document.querySelector('textarea').disabled");
await js("document.querySelector('textarea').focus()");
await send("Input.insertText", { text: "And a follow-up" });
await sleep(200);
await send("Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" });
await send("Input.dispatchKeyEvent", { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 });
const second = await waitFor(
  "the follow-up reply or a permission card",
  "document.body.innerText.includes('You said: And a follow-up') ? 'replied' : ([...document.querySelectorAll('button')].find(b => b.offsetParent && b.innerText.trim().startsWith('Allow')) ? 'asked' : null)",
  30000,
);
if (second === "asked") {
  step("permission card shown: Allow");
  await clickLabel("Allow");
}
await waitFor("the follow-up reply", "document.body.innerText.includes('You said: And a follow-up')", 30000);
step("follow-up reply streamed in");
await sleep(1500);
const r = await send("Page.captureScreenshot", { format: "png" });
writeFileSync(shotPath, Buffer.from(r.data, "base64"));
step(`screenshot: ${shotPath}`);
const windowControls = await js("[...document.querySelectorAll('button')].filter(b => /^(Minimize|Maximize|Close window)/.test(b.getAttribute('aria-label')||'')).length");
step(`window controls shown: ${windowControls}`);
console.log(problems.length ? `problems:\n  ${[...new Set(problems)].join("\n  ")}` : "no page errors");
ws.close();
process.exit(problems.length ? 1 : 0);
