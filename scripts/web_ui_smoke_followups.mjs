// Follow-ups to the chunk smoke checks, in a real browser against kvistcode-server's desktop web UI:
//   - an agent's HTML artifact preview renders and runs (the sandboxed frame measures itself)
//   - the Files tab in the web layout: the tree, a file's text; "Editor" is greyed with a reason
//   - open_path ("Reveal", "Open folder"): a file in an agent's folder opens in its Files tab, a
//     folder outside every agent's folder shows where it is with a Copy button (no error)
//   - the helper model menu on a Claude agent (the ACP mock as Claude), saved per agent
//   - Copy buttons in a non-secure page (plain-HTTP LAN: no navigator.clipboard) still copy
//   - a conversation export downloads Markdown, and JSON from the toast, as the desktop offers both
//
// Starts its own scratch server and headless Chrome (scripts/web_ui_smoke_lib.mjs) and stops both
// by pid at the end. Needs `npm run build:web` in apps/desktop, then `cargo build -p kvistcode-server`.
//
// node scripts/web_ui_smoke_followups.mjs [server port=48340] [cdp port=48341] [shot=target/web-ui-followups.png]
import { execFileSync } from "node:child_process";
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { mockAcp, needsFullChrome, patience, retry, root, startStack } from "./web_ui_smoke_lib.mjs";

const [serverPort = "48340", cdpPort = "48341", shotPath = join(root, "target/web-ui-followups.png")] = process.argv.slice(2);
const stack = await startStack({
  name: "followups",
  serverPort,
  cdpPort,
  env: { KVISTCODE_CLAUDE_COMMAND: `python3 ${mockAcp}` },
});
const { project } = stack;
{
  const g = (...args) => execFileSync("git", ["-c", "init.defaultBranch=main", "-C", project, ...args], { env: stack.env, stdio: "ignore" });
  g("init", "-q");
  g("config", "user.name", "Test");
  g("config", "user.email", "test@kvistcode.invalid");
  g("config", "commit.gpgsign", "false");
  writeFileSync(join(project, "README.md"), "# followups\n\nHello from the Files tab.\n");
  g("add", ".");
  g("commit", "-q", "-m", "first");
}
const url = stack.pair(true);
const origin = stack.origin;
const port = stack.cdpPort;
const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
const ws = new WebSocket(list.find((t) => t.type === "page").webSocketDebuggerUrl);
await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = j)));
let id = 0;
const pending = new Map();
const problems = [];
const failures = [];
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
  } else if (m.method === "Log.entryAdded" && m.params.entry.level === "error" && m.params.entry.source !== "network") {
    // CSP refusals (a blocked frame or script) land here, not in the console API.
    problems.push(`log: ${m.params.entry.text}`);
  } else if (m.method === "Network.responseReceived" && m.params.response.url.includes("/api/invoke/") && m.params.response.status >= 400) {
    problems.push(`${m.params.response.status} ${m.params.response.url.split("/api/invoke/")[1]}`);
  }
};
const js = async (expr) => {
  const r = await send("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true, userGesture: true });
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
      const text = await js("document.body.innerText.replace(/\\s+/g, ' ').slice(0, 800)").catch(() => "?");
      throw new Error(`timed out waiting for ${what}; the page says: ${text}`);
    }
    await sleep(200);
  }
}
const step = (s) => console.log(`- ${s}`);
function check(ok, what) {
  console.log(`  ${ok ? "ok  " : "FAIL"} ${what}`);
  if (!ok) failures.push(what);
}
const visible = (sel, text) =>
  `[...document.querySelectorAll(${JSON.stringify(sel)})].find(e => e.offsetParent !== null && ((e.getAttribute('aria-label') || '').startsWith(${JSON.stringify(text)}) || e.innerText.trim().startsWith(${JSON.stringify(text)})))`;
const BUTTONS = "button,a,[role=button],[role=menuitem],[role=menuitemcheckbox],[role=option],[role=tab]";
async function mouseAt(expr) {
  const at = await js(
    `(() => { const e = ${expr}; if (!e) return null; e.scrollIntoView({ block: 'nearest' }); const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`,
  );
  if (!at) return false;
  for (const type of ["mouseMoved", "mousePressed", "mouseReleased"]) {
    await send("Input.dispatchMouseEvent", { type, x: at[0], y: at[1], button: "left", clickCount: 1 });
  }
  return true;
}
async function click(text, what = text, sel = BUTTONS) {
  await waitFor(what, `!!${visible(sel, text)}`);
  if (!(await mouseAt(visible(sel, text)))) throw new Error(`no ${what}`);
}
const key = async (k, code, vk, modifiers = 0) => {
  await send("Input.dispatchKeyEvent", { type: "keyDown", key: k, code, windowsVirtualKeyCode: vk, modifiers });
  await send("Input.dispatchKeyEvent", { type: "keyUp", key: k, code, windowsVirtualKeyCode: vk, modifiers });
};
const escape = () => key("Escape", "Escape", 27);
async function invoke(command, args) {
  const t = await js("localStorage.getItem('armada.token')");
  const res = await fetch(`${origin}/api/invoke/${command}`, {
    method: "POST",
    headers: { Authorization: `Bearer ${t}`, "Content-Type": "application/json" },
    body: JSON.stringify(args ?? {}),
  });
  return { status: res.status, body: await res.json().catch(() => null) };
}
async function shot(path) {
  writeFileSync(path, Buffer.from((await send("Page.captureScreenshot", { format: "png" })).data, "base64"));
  step(`screenshot: ${path}`);
}
const toasts = () => js("[...document.querySelectorAll('[data-sonner-toast]')].map(t => t.innerText.replace(/\\s+/g, ' ').trim())");

await send("Runtime.enable");
await send("Page.enable");
await send("Network.enable");
await send("Log.enable");
await send("Emulation.setFocusEmulationEnabled", { enabled: true });
await send("Emulation.setDeviceMetricsOverride", { width: 1600, height: 1000, deviceScaleFactor: 1, mobile: false });
await send("Page.addScriptToEvaluateOnNewDocument", { source: "try { localStorage.setItem('kvistcode.tour.v1', '1') } catch {}" });

step("open the pairing link (full access)");
await send("Page.navigate", { url });
await waitFor("the desktop UI or setup", "location.pathname === '/desktop/' && /New agent|Skip setup/.test(document.body.innerText)");
if (await js("document.body.innerText.includes('Skip setup')")) await click("Skip setup");
await waitFor("the desktop UI", "location.pathname === '/desktop/' && document.body.innerText.includes('New agent')");

const state = (await invoke("get_state")).body;
step(`accounts: ${state.accounts.map((a) => `${a.provider}:${a.status?.loggedIn}`).join(", ")}`);
const claude = state.accounts.find((a) => a.provider === "claude");
check(!!claude, "a Claude account (the ACP mock as Claude)");
const created = await invoke("create_agent", {
  req: { provider: "claude", accountId: claude.id, projectPath: project, prompt: "", title: "Claude mock", worktree: false, attachments: [] },
});
check(created.status === 200, `create a Claude agent: ${created.status} ${created.body?.error ?? ""}`);
const agent = created.body;
async function openAgent(title) {
  await waitFor(
    `${title} in the sidebar`,
    `(() => { const e = [...document.querySelectorAll('aside *, nav *')].find(e => e.children.length === 0 && e.textContent.trim() === ${JSON.stringify(title)}); if (!e) return false; e.click(); return true; })()`,
  );
}
await openAgent("Claude mock");
await waitFor("the agent view", "!!document.querySelector('textarea')");
const agentState = async () => (await invoke("get_state")).body.agents.find((a) => a.id === agent.id);

// ---- the helper model menu, on a Claude agent ---------------------------------------------------
step("the helper model menu (Claude)");
await waitFor("the Sub-agents chip", `!!${visible("button", "Sub-agents: ")}`);
await mouseAt(visible("button", "Sub-agents: "));
await waitFor("the helper menu", `!!${visible("[role=menuitem]", "Haiku")}`);
const items = await js(`[...document.querySelectorAll('[role=menu] [role=menuitem]')].map(e => e.innerText.split('\\n')[0].trim())`);
step(`helper menu: ${items.join(" | ")}`);
await mouseAt(visible("[role=menuitem]", "Haiku"));
await waitFor("the chip to say Haiku", `(${visible("button", "Sub-agents: ")}?.getAttribute('aria-label') || '').includes('Haiku')`);
check((await agentState())?.subagentModel === "haiku", "picking Haiku saves it on the agent (set_agent_subagents)");

// ---- an HTML artifact from the agent ------------------------------------------------------------
step("an HTML artifact in the agent's reply");
const page = "<!doctype html><html><body style=\"margin:0\"><div id=box style=\"height:300px;font:24px sans-serif\">waiting</div><script>document.getElementById('box').textContent='script ran'</script></body></html>";
await js("document.querySelector('textarea').focus()");
await send("Input.insertText", { text: "Show this:\n```html\n" + page + "\n```" });
await key("Enter", "Enter", 13);
// Allow what it asks for until its preview is there (a slow runner may not even have started the
// turn a second or two in).
for (let i = 0; i < 60 * patience && !(await js("!!document.querySelector('iframe[title=Preview]')")); i++) {
  const a = await agentState();
  if (a?.pendingPermissions) {
    await mouseAt(visible("button", "Allow"));
  }
  await sleep(500);
}
await waitFor("the preview frame", "!!document.querySelector('iframe[title=Preview]')", 30000);
const src = await js("document.querySelector('iframe[title=Preview]').getAttribute('src')");
check(src.startsWith("/desktop/artifact.html#"), `the preview frame loads the server's preview page (${src.slice(0, 32)}…)`);
// The page measures itself (the default height is 240; this page is 300 px tall): its script ran
// and its message came back.
const measured = await waitFor(
  "the preview to measure itself",
  "(() => { const h = document.querySelector('iframe[title=Preview]').parentElement.getBoundingClientRect().height; return h !== 240 && h; })()",
  15000,
).catch(() => 0);
check(measured === 300, `the preview sized itself to its page (${measured}px)`);
/** Evaluates in the preview frame (sandboxed, so Chrome runs it in a process of its own: its own target). */
async function inPreview(expression) {
  // Its target shows up in the list a moment after the frame does (later on a slow machine).
  let t = null;
  for (const end = Date.now() + 10000 * patience; !t && Date.now() < end; ) {
    t = (await (await fetch(`http://127.0.0.1:${port}/json/list`)).json()).find((t) => t.url.includes("/desktop/artifact.html"));
    if (!t) await sleep(250);
  }
  if (!t) return null;
  const w = new WebSocket(t.webSocketDebuggerUrl);
  await new Promise((r, j) => ((w.onopen = r), (w.onerror = j)));
  const r = await new Promise((res) => {
    w.onmessage = (e) => {
      const m = JSON.parse(e.data);
      if (m.id === 1) res(m.result?.result?.value ?? null);
    };
    w.send(JSON.stringify({ id: 1, method: "Runtime.evaluate", params: { expression, returnByValue: true } }));
  });
  w.close();
  return r;
}
const ran = await inPreview("document.getElementById('box')?.textContent");
// The headless shell runs the sandboxed frame without a target of its own: nothing to look inside.
if (ran !== null || !needsFullChrome("looking inside the preview frame: its script, colours, origin")) {
  check(ran === "script ran", `the agent's script ran inside the preview (${ran})`);
  // The frame sits in a white box: unstyled text is dark, whatever the system theme.
  await send("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "dark" }] });
  const color = await inPreview("getComputedStyle(document.getElementById('box')).color");
  check(color === "rgb(0, 0, 0)", `unstyled text in the preview is dark (${color})`);
  const previewOrigin = await inPreview("self.origin");
  check(previewOrigin === "null", `the preview runs on an opaque origin, away from the site's token (${previewOrigin})`);
}
const csp = (await fetch(`${origin}/desktop/artifact.html`)).headers.get("content-security-policy") ?? "";
check(csp.includes("default-src 'none'") && !csp.includes("connect-src"), "the preview page allows no network");
await shot(shotPath);

// ---- the Files tab and open_path ----------------------------------------------------------------
step("the Files tab in the web layout");
// The agent's "Open folder" (open_path on its own folder): its Files tab, as the file manager can't open.
await click("More actions", "the agent's More menu");
await click("Open folder", "Open folder", "[role=menuitem]");
await waitFor("the Files tab", `!!document.querySelector('#ws-tab-files[aria-selected=true]')`);
check(true, "Open folder on the agent's folder opens its Files tab");
await waitFor("README.md in the tree", `!!${visible("button", "README.md")}`);
await mouseAt(visible("button", "README.md"));
await waitFor("the file's text", "document.body.innerText.includes('Hello from the Files tab.')");
check(true, "the Files tab lists the folder and shows a file");
const editorGreyed = await js(
  `[...document.querySelectorAll('[aria-disabled=true]')].some(e => e.innerText.includes('Editor'))`,
);
check(editorGreyed, "the Files tab's Editor button is greyed out (no editor on the server)");

// A folder outside every agent's folder: an agent on a worktree, its project's "Open folder".
const other = join(stack.scratch, "other");
mkdirSync(other);
{
  const g = (...args) => execFileSync("git", ["-c", "init.defaultBranch=main", "-C", other, ...args], { env: stack.env, stdio: "ignore" });
  g("init", "-q");
  g("-c", "user.name=T", "-c", "user.email=t@kvistcode.invalid", "commit", "-q", "--allow-empty", "-m", "first");
}
const grok = state.accounts.find((a) => a.provider === "grok");
const second = await invoke("create_agent", {
  req: { provider: "grok", accountId: grok.id, projectPath: other, prompt: "", title: "On a worktree", worktree: true, attachments: [] },
});
check(second.status === 200 && second.body.cwd !== other, `an agent on a worktree of another project (${second.body?.cwd})`);
await openAgent("On a worktree");
await waitFor("the second agent", `document.querySelector('header')?.innerText.includes('On a worktree') || document.body.innerText.includes('On a worktree')`);
await click("More actions", "the agent's More menu");
await click("Project settings", "Project settings…", "[role=menuitem]");
await waitFor("the project's Open folder", `!!${visible("button", "Open folder")}`);
await mouseAt(visible("button", "Open folder"));
await waitFor("where the folder is", `[...document.querySelectorAll('[data-sonner-toast]')].some(t => t.innerText.includes(${JSON.stringify(other)}))`, 5000).catch(() => null);
const shown = await toasts();
step(`toasts: ${JSON.stringify(shown)}`);
check(shown.some((t) => t.includes("On the server at") && t.includes(other) && t.includes("Copy path")), "a folder outside every agent's folder: where it is, with Copy path");
check(!shown.some((t) => /couldn't/i.test(t)), "no error for it");
await send("Browser.grantPermissions", { origin, permissions: ["clipboardReadWrite", "clipboardSanitizedWrite"] });
// The toast may still be sliding in, so a click can land beside the button: click again
// until the path is on the clipboard (or give up and report what is there).
const readClip = () => js("navigator.clipboard.readText().catch(e => 'error: ' + e.message)");
await retry(
  () => mouseAt(visible("[data-sonner-toast] button", "Copy path")),
  async () => (await readClip()) === other,
  { tries: 3, ms: 2000, what: "Copy path" },
);
const pasted = await readClip();
check(pasted === other, `Copy path copies it (${pasted})`);
await escape();

// ---- export ---------------------------------------------------------------------------------
step("export: Markdown, then JSON from the toast");
await openAgent("Claude mock");
await waitFor("the agent view", "!!document.querySelector('textarea')");
await js("window.__dl = []; if (!window.__dlHooked) { window.__dlHooked = 1; const c = HTMLAnchorElement.prototype.click; HTMLAnchorElement.prototype.click = function () { if (this.download) window.__dl.push(this.download); return c.call(this); }; }");
// The menu opens with an animation; if the click on its item missed, open it again.
await retry(
  async () => {
    if (!(await js(`!!${visible("[role=menuitem]", "Export conversation")}`))) await click("More actions", "the agent's More menu");
    await click("Export conversation", "Export conversation…", "[role=menuitem]");
  },
  () => js("window.__dl.some(n => n.endsWith('.md'))"),
  { tries: 3, ms: 5000, what: "the Markdown download" },
);
await waitFor("the Markdown download", "window.__dl.some(n => n.endsWith('.md'))", 10000);
await retry(
  () => click("Download JSON", "the toast's Download JSON", "[data-sonner-toast] button"),
  () => js("window.__dl.some(n => n.endsWith('.json'))"),
  { tries: 3, ms: 3000, what: "the JSON download" },
);
await waitFor("the JSON download", "window.__dl.some(n => n.endsWith('.json'))", 10000).catch(() => null);
const dl = await js("window.__dl");
check(dl.some((n) => n.endsWith(".md")) && dl.some((n) => n.endsWith(".json")), `downloads: ${dl.join(", ")}`);

// ---- copy in a page that isn't a secure context (plain-HTTP LAN) -----------------------------
step("Copy buttons without navigator.clipboard (a plain-HTTP page)");
await send("Page.addScriptToEvaluateOnNewDocument", {
  source: `Object.defineProperty(Navigator.prototype, "clipboard", { get: () => undefined, configurable: true });
    window.__copied = [];
    document.addEventListener("copy", (e) => { const t = e.target; window.__copied.push(t && "value" in t ? t.value.slice(t.selectionStart, t.selectionEnd) : String(getSelection())); }, true);`,
});
await send("Page.reload");
await waitFor("the desktop UI", "location.pathname === '/desktop/' && document.body.innerText.includes('New agent')");
check(await js("navigator.clipboard === undefined"), "no navigator.clipboard (as over plain HTTP)");
await openAgent("Claude mock");
await waitFor("the agent's message", `!!${visible("button", "Copy message")}`);
// The view slides in after the reload: click once nothing finite is animating.
await waitFor("animations to settle", "document.getAnimations().every(a => a.playState !== 'running' || a.effect?.getTiming().iterations === Infinity)", 5000);
await sleep(100);
await mouseAt(visible("button", "Copy message"));
await waitFor("Copied", `!!${visible("button", "Copied")}`, 3000).catch(() => null);
const copiedMsg = await js("window.__copied.at(-1) ?? ''");
check(copiedMsg.startsWith("You said:") && copiedMsg.includes("Show this:"), `Copy message copies the message (${JSON.stringify(copiedMsg.slice(0, 30))}…)`);
// Inside a dialog (its focus trap): the share link.
await click("More actions", "the agent's More menu");
await click("Share live view", "Share live view…", "[role=menuitem]");
await waitFor("the share dialog", `!!document.querySelector('[role=dialog]')`);
if (!(await js(`!!${visible("[role=dialog] button", "Copy link")}`))) await click("Create link", "Create link", "[role=dialog] button");
await click("Copy link", "the share dialog's Copy link", "[role=dialog] button");
await waitFor("Copied", `!!${visible("[role=dialog] button", "Copied")}`, 3000).catch(() => null);
const copiedLink = await js("window.__copied.at(-1) ?? ''");
check(/^https?:\/\/\S+#token=/.test(copiedLink) || /^https?:\/\/\S+token=/.test(copiedLink), `the share dialog's Copy link copies the link (${copiedLink.replace(/token=.*/, "token=…")})`);
check(!(await toasts()).some((t) => t.includes("Couldn't copy")), "no \"Couldn't copy\" toast");
await escape();
ws.close();
const unique = [...new Set(problems)];
console.log(unique.length ? `problems:\n  ${unique.join("\n  ")}` : "no page errors");
console.log(failures.length ? `FAILED:\n  ${failures.join("\n  ")}` : "all checks passed");
process.exit(failures.length || unique.length ? 1 : 0);
