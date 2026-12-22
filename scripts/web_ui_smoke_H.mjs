// Chunk H in a real browser: the desktop web UI served by kvistcode-server doing what the desktop
// app's shell does (docs/WEB-UI.md). Over the Chrome DevTools Protocol like web_ui_smoke.mjs (no
// dependencies: Node 22+'s WebSocket). Checks:
//   - Settings → Notifications: "Allow notifications", then "Send test" shows a page notification
//   - alerts: a permission request and a finished turn show browser notifications (and the
//     permission one closes once answered); the page fetches and decodes the alert sounds
//   - a conversation export downloads; the tab's title and icon carry the "needs you" count
//   - a phone-level pairing: refused a typed push address (re-pair with --full), allowed exports,
//     custom sounds only if they are audio
//   - the connection: the offline banner while the server is down, back without a reload;
//     the update pill (the server's updater faked in the browser: this never asks GitHub),
//     "Install & restart", the restarting banner, and the reload once the server is back
//   - the browser keeps its own zoom keys (CSS zoom throws popovers off, so there is none)
// Screenshots: <shot> (the update pill) and <shot minus .png>-notifications.png.
//
// Starts its own scratch server (the ACP mock as Grok, --no-tool-updates) and headless Chrome with
// a temp profile (scripts/web_ui_smoke_lib.mjs); the server is stopped and restarted here by pid,
// and everything is stopped and removed at the end. Needs `npm run build:web` in apps/desktop,
// then `cargo build -p kvistcode-server`.
//
// node scripts/web_ui_smoke_H.mjs [server port=48260] [cdp port=48261] [shot=target/web-ui-H.png]
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { needsFullChrome, patience, root, startStack } from "./web_ui_smoke_lib.mjs";

const [serverPort = "48260", cdpPort = "48261", shotPath = join(root, "target/web-ui-H.png")] = process.argv.slice(2);
const stack = await startStack({ name: "H", serverPort, cdpPort, chromeArgs: ["--autoplay-policy=no-user-gesture-required"] });
writeFileSync(join(stack.project, "README.md"), "hello\n");
const env = { DOWNLOADS: join(stack.scratch, "downloads") };
mkdirSync(env.DOWNLOADS);
const port = stack.cdpPort;
const project = stack.project;
const url = stack.pair(true);
const origin = new URL(url).origin;
// A phone-level device token: a `--pair` link's code, exchanged here.
const phoneToken = await (async () => {
  const code = decodeURIComponent(new URL(stack.pair(false)).hash.replace(/^#pair=/, ""));
  const res = await fetch(`${origin}/api/pair`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ code, deviceName: "smoke phone" }) });
  return (await res.json()).token;
})();
const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
const ws = new WebSocket(list.find((t) => t.type === "page").webSocketDebuggerUrl);
await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = j)));
let id = 0;
const pending = new Map();
const problems = [];
const failures = [];
const downloads = [];
const send = (method, params = {}) =>
  new Promise((resolve, reject) => {
    const n = ++id;
    pending.set(n, (m) => (m.error ? reject(new Error(JSON.stringify(m.error))) : resolve(m.result)));
    ws.send(JSON.stringify({ id: n, method, params }));
  });

// The server's updater, faked in the browser (the real one would ask GitHub).
const fakeUpdate = { phase: "idle", current: "1.0.6", latest: "9.9.9", installs: 0, gets: 0 };
function updateStatus() {
  return {
    current: fakeUpdate.current,
    latest: fakeUpdate.latest
      ? { version: fakeUpdate.latest, notes: "## What's new\n- Faster everything", url: "https://example.invalid/release" }
      : null,
    installed: fakeUpdate.phase === "idle" ? null : fakeUpdate.latest,
    checkedAt: Date.now(),
    phase: fakeUpdate.phase,
    waitingOn: 0,
    error: null,
    canInstall: true,
    reason: null,
    auto: true,
  };
}
function onUpdateRequest(p) {
  const { request } = p;
  if (request.method === "POST" && !request.url.endsWith("/check")) {
    fakeUpdate.installs++;
    fakeUpdate.phase = "downloading";
  } else if (request.method === "GET") {
    fakeUpdate.gets++;
    if (fakeUpdate.phase === "downloading") fakeUpdate.phase = "restarting";
  }
  const body = Buffer.from(JSON.stringify(updateStatus())).toString("base64");
  void send("Fetch.fulfillRequest", {
    requestId: p.requestId,
    responseCode: 200,
    responseHeaders: [{ name: "Content-Type", value: "application/json" }],
    body,
  });
}

ws.onmessage = (e) => {
  const m = JSON.parse(e.data);
  if (m.id && pending.has(m.id)) {
    pending.get(m.id)(m);
    pending.delete(m.id);
  } else if (m.method === "Fetch.requestPaused") {
    onUpdateRequest(m.params);
  } else if (m.method === "Browser.downloadWillBegin") {
    downloads.push(m.params.suggestedFilename);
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
    if (Date.now() > end) {
      const text = await js("document.body.innerText.replace(/\\s+/g, ' ').slice(0, 600)").catch(() => "?");
      throw new Error(`timed out waiting for ${what}; the page says: ${text}`);
    }
    await sleep(250);
  }
}
const step = (s) => console.log(`- ${s}`);
function check(ok, what) {
  console.log(`  ${ok ? "ok  " : "FAIL"} ${what}`);
  if (!ok) failures.push(what);
}
const clickLabel = (label) =>
  js(`(() => { const b = [...document.querySelectorAll('button,[role=menuitem],[role=option],[role=menuitemradio],[role=tab]')]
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
const key = async (k, code, vk, modifiers = 0) => {
  await send("Input.dispatchKeyEvent", { type: "keyDown", key: k, code, windowsVirtualKeyCode: vk, modifiers });
  await send("Input.dispatchKeyEvent", { type: "keyUp", key: k, code, windowsVirtualKeyCode: vk, modifiers });
};
const token = () => js("localStorage.getItem('armada.token')");
async function invoke(command, args, bearer) {
  const t = bearer ?? (await token());
  const res = await fetch(`${origin}/api/invoke/${command}`, {
    method: "POST",
    headers: { Authorization: `Bearer ${t}`, "Content-Type": "application/json" },
    body: JSON.stringify(args ?? {}),
  });
  const text = await res.text();
  let body = null;
  try {
    body = text ? JSON.parse(text) : null;
  } catch {
    body = text;
  }
  return { status: res.status, body };
}
// Records every notification the page shows (and closes), keeping the real one working.
const RECORD_NOTIFICATIONS = `(() => {
  if (window.__notes) return true;
  window.__notes = [];
  const Real = window.Notification;
  window.Notification = class extends Real {
    constructor(title, opts) {
      super(title, opts);
      const rec = { title, body: opts?.body ?? "", tag: opts?.tag ?? "", closed: false };
      window.__notes.push(rec);
      (window.__noteObjs ??= []).push(this);
      const close = this.close.bind(this);
      this.close = () => { rec.closed = true; close(); };
    }
  };
  return true;
})()`;
// Records which sound files the page fetched (and whether they decoded).
const RECORD_SOUNDS = `(() => {
  if (window.__sounds) return true;
  window.__sounds = [];
  const realFetch = window.fetch.bind(window);
  window.fetch = (input, init) => {
    const u = typeof input === "string" ? input : input.url;
    if (u.includes("/sounds/")) window.__sounds.push(u.slice(u.indexOf("/sounds/")));
    return realFetch(input, init);
  };
  const decode = AudioContext.prototype.decodeAudioData;
  AudioContext.prototype.decodeAudioData = function (b) {
    return decode.call(this, b).then((buf) => { window.__decoded = (window.__decoded || 0) + 1; return buf; });
  };
  return true;
})()`;

await send("Runtime.enable");
await send("Page.enable");
// The first-run tour opens a moment after load (later on a slow machine): mark it seen so it
// never covers the flow.
await send("Page.addScriptToEvaluateOnNewDocument", { source: "try { localStorage.setItem('kvistcode.tour.v1', '1') } catch {}" });
await send("Network.enable");
await send("Emulation.setFocusEmulationEnabled", { enabled: true });
await send("Emulation.setDeviceMetricsOverride", { width: 1600, height: 1000, deviceScaleFactor: 1, mobile: false });
await send("Fetch.enable", { patterns: [{ urlPattern: "*/api/server-update*" }] });
// Downloads are the browser's business: set where they go on the browser target (a page session
// can't), and hear about them there.
const browserWs = new WebSocket((await (await fetch(`http://127.0.0.1:${port}/json/version`)).json()).webSocketDebuggerUrl);
await new Promise((r, j) => ((browserWs.onopen = r), (browserWs.onerror = j)));
browserWs.onmessage = (ev) => {
  const m = JSON.parse(ev.data);
  if (m.method === "Browser.downloadWillBegin") downloads.push(m.params.suggestedFilename);
  if (m.method === "Browser.downloadProgress" && m.params.state !== "inProgress") step(`download ${m.params.state}`);
  if (m.error) problems.push(`download setup: ${JSON.stringify(m.error)}`);
};
browserWs.send(JSON.stringify({ id: 1, method: "Browser.setDownloadBehavior", params: { behavior: "allow", downloadPath: env.DOWNLOADS, eventsEnabled: true } }));
// Records the links the page clicks to download (what the page did, apart from Chrome saving it).
const RECORD_DOWNLOADS = `(() => { const click = HTMLAnchorElement.prototype.click; HTMLAnchorElement.prototype.click = function () { if (this.download) (window.__dl ??= []).push(this.download); return click.call(this); }; return true; })()`;
await send("Page.addScriptToEvaluateOnNewDocument", { source: `${RECORD_NOTIFICATIONS};${RECORD_SOUNDS};${RECORD_DOWNLOADS};` });

step("open the pairing link (full access)");
await send("Page.navigate", { url });
// A fresh server starts with setup (onboarding): skip it.
await waitFor("the desktop UI or setup", "location.pathname === '/desktop/' && /New agent|Skip setup/.test(document.body.innerText)");
if (await js("document.body.innerText.includes('Skip setup')")) await clickLabel("Skip setup");
await waitFor("the desktop UI", "location.pathname === '/desktop/' && document.body.innerText.includes('New agent')");
if (await js("document.body.innerText.includes('Quick tour')")) {
  await clickLabel("Skip tour");
  await waitFor("the tour to close", "!document.body.innerText.includes('Quick tour')");
}

// ---- Settings → Notifications --------------------------------------------------------------
step("Settings → Notifications");
await key(",", "Comma", 188, 2);
if (!(await js("document.body.innerText.includes('Smart mute')"))) {
  await waitFor("the Settings sections", "!!document.querySelector('nav[aria-label=\"Settings sections\"]')");
  await clickLabel("Alerts & sounds");
}
await waitFor("the Notifications section", "document.body.innerText.includes('Smart mute')");
// The headless shell denies notifications whatever is granted: the notification checks need full Chrome.
const noNotes = needsFullChrome("browser notifications: allow, Send test, an agent's alerts");
if (!noNotes) {
  check(await js("document.body.innerText.includes('Allow notifications')"), "asks to allow notifications before they are allowed");
  await send("Browser.grantPermissions", { origin, permissions: ["notifications"] });
  await clickLabel("Allow notifications");
  await waitFor("the permission to show as allowed", "document.body.innerText.includes('Allowed')");
  check(true, "after Allow notifications the row says Allowed");
}
await sleep(800); // the Settings menu highlight slides into place
if (await js("document.body.innerText.includes('Quick tour')")) {
  await clickLabel("Skip tour");
  await waitFor("the tour to close", "!document.body.innerText.includes('Quick tour')");
  await sleep(400);
}
const notifShot = shotPath.replace(/\.png$/, "-notifications.png");
writeFileSync(notifShot, Buffer.from((await send("Page.captureScreenshot", { format: "png" })).data, "base64"));
step(`screenshot: ${notifShot}`);
if (!noNotes) {
  await clickLabel("Send test");
  await waitFor("the test notification", "window.__notes.some(n => n.title === 'Kvistcode')");
  check(true, "Send test shows a browser notification");
}

// ---- alerts from an agent ------------------------------------------------------------------
step("an agent asks, then finishes, while Settings is on screen");
const state = (await invoke("get_state")).body;
const account = state.accounts.find((a) => a.provider === "grok");
const created = await invoke("create_agent", {
  req: {
    provider: "grok",
    accountId: account?.id ?? "",
    projectPath: project,
    prompt: "Please list the files",
    title: "Smoke H",
    worktree: false,
    model: null,
    groupId: null,
    customAgentId: null,
    attachments: [],
  },
});
check(created.status === 200, `create_agent (${created.status})`);
const agentId = created.body?.id;
const projectName = project.split("/").filter(Boolean).pop();
const pendingPerm = async () => {
  const items = (await invoke("list_items", { agentId, beforeSeq: null, limit: null })).body ?? [];
  return (Array.isArray(items) ? items : items.items ?? []).find((i) => i.kind === "permission" && !i.resolution);
};
if (!noNotes) {
  await waitFor("the permission notification", "window.__notes.some(n => n.tag.endsWith(':permission'))", 30000);
  const permNote = await js("window.__notes.find(n => n.tag.endsWith(':permission'))");
  check(permNote.title.includes(projectName), `the permission notification names the project ("${permNote.title}")`);
} else {
  for (const end = Date.now() + 30000 * patience; !(await pendingPerm()) && Date.now() < end; ) await sleep(300);
}
const badged = "document.title.startsWith('(1)') && document.querySelector('link[rel~=icon]').href.startsWith('data:image/png')";
await waitFor("the tab badge", badged, 5000).catch(() => null);
check(await js(badged), `the tab's title and icon show 1 agent needs you (${await js("document.title")})`);
const perm = await pendingPerm();
const answered = perm ? await invoke("respond_permission", { agentId, requestId: perm.requestId, optionId: "yes" }) : { status: 0 };
check(answered.status === 200, `answered the permission request (${answered.status})`);
if (!noNotes) {
  await waitFor("the permission notification to close", "window.__notes.find(n => n.tag.endsWith(':permission')).closed", 15000);
  check(true, "the permission notification closed once answered");
  await waitFor("the finished notification", "window.__notes.some(n => n.tag.endsWith(':done'))", 30000);
  check(true, "a finished turn shows a notification");
} else {
  const idle = async () => (await invoke("get_state")).body.agents.find((a) => a.id === agentId)?.status === "idle";
  for (const end = Date.now() + 30000 * patience; !(await idle()) && Date.now() < end; ) await sleep(300);
}
await waitFor("the sound to load", "window.__sounds.length > 0 && window.__decoded > 0", 10000).catch(() => null);
check(await js("window.__sounds.length > 0 && window.__decoded > 0"), `alert sounds fetched and decoded (${await js("JSON.stringify(window.__sounds)")})`);

// ---- export downloads --------------------------------------------------------------------
step("export the conversation from the command palette");
// Clicking the "finished" notification opens that agent (the palette's agent actions are for the
// agent on screen).
if (!noNotes) {
  await js("window.__noteObjs.find(n => n.tag.endsWith(':done')).onclick?.(new Event('click'))");
  await waitFor("the agent to open", "document.body.innerText.includes('Please list the files')", 5000);
  check(!(await js("!!document.querySelector('nav[aria-label=\"Settings sections\"]')")), "clicking the notification opens the agent");
} else {
  await key("Escape", "Escape", 27);
  await waitFor(
    "Smoke H in the sidebar",
    `(() => { const e = [...document.querySelectorAll('aside *, nav *')].find(e => e.children.length === 0 && e.textContent.trim() === 'Smoke H'); if (!e) return false; e.click(); return true; })()`,
  );
  await waitFor("the agent to open", "document.body.innerText.includes('Please list the files')", 10000);
}
await sleep(500);
if (await js("document.body.innerText.includes('Quick tour')")) {
  await clickLabel("Skip tour");
  await waitFor("the tour to close", "!document.body.innerText.includes('Quick tour')");
}
await key("k", "KeyK", 75, 2);
await waitFor("the command palette", "!!document.querySelector('[cmdk-input], [role=dialog] input')");
await send("Input.insertText", { text: "Export conversation" });
// The list filters as it is typed into: Enter once the export is the one picked.
await waitFor(
  "the export action to be picked",
  "/Export conversation/.test(document.querySelector('[cmdk-item][data-selected=true], [cmdk-item][aria-selected=true]')?.innerText ?? '')",
  5000,
).catch(() => {});
const picked = await js("document.querySelector('[cmdk-item][data-selected=true], [cmdk-item][aria-selected=true]')?.innerText ?? '(none)'");
await key("Enter", "Enter", 13);
const end = Date.now() + 10000 * patience;
const hasFile = () => readdirSync(env.DOWNLOADS).some((f) => f.endsWith(".md"));
while (!(downloads.length && hasFile()) && Date.now() < end) await sleep(200);
if (!downloads.length) step(`picked "${picked}"; page clicked: ${await js("JSON.stringify(window.__dl ?? [])")}; problems: ${problems.join(' / ')}; toasts: ${await js("[...document.querySelectorAll('[data-sonner-toast]')].map(t => t.innerText).join(' / ')")}; files: ${readdirSync(env.DOWNLOADS).join(', ')}`);
check(downloads.some((d) => d.endsWith(".md")), `the export downloads (${downloads.join(", ") || "nothing"})`);
// Chrome writes the file under a temporary name first: wait for the finished one.
const savedText = () => {
  const f = readdirSync(env.DOWNLOADS).find((f) => f.endsWith(".md"));
  return f ? readFileSync(`${env.DOWNLOADS}/${f}`, "utf8") : "";
};
for (const end = Date.now() + 5000 * patience; !savedText().includes("Please list the files") && Date.now() < end; ) await sleep(200);
const saved = readdirSync(env.DOWNLOADS).find((f) => f.endsWith(".md"));
check(!!saved && readFileSync(`${env.DOWNLOADS}/${saved}`, "utf8").includes("Please list the files"), "the downloaded file holds the transcript");

// ---- a phone-level pairing ---------------------------------------------------------------
step("a phone-level browser");
const typed = await invoke("test_notification", { ntfyUrl: "https://ntfy.sh/secret-topic" }, phoneToken);
check(typed.status === 403 && /--pair --full/.test(typed.body?.error ?? ""), `a typed push address needs full access (${typed.status})`);
const exported = await invoke("export_agent", { agentId }, phoneToken);
check(exported.status === 200 && exported.body?.fileName?.endsWith(".md"), `exports work at phone level (${exported.status})`);
const notAudio = await invoke("upload_sound", { reason: "done", data: Buffer.from("-----BEGIN OPENSSH PRIVATE KEY-----").toString("base64") }, phoneToken);
check(notAudio.status === 400, `an upload that isn't audio is refused (${notAudio.status})`);
const wav = readFileSync(new URL("../apps/desktop/src-tauri/sounds/done.wav", import.meta.url));
const up = await invoke("upload_sound", { reason: "done", data: wav.toString("base64") }, phoneToken);
check(up.status === 200 && /custom-done\.wav$/.test(up.body ?? ""), `a custom sound uploads (${up.status} ${up.body})`);

// ---- zoom is the browser's ---------------------------------------------------------------
// CSS zoom throws Radix popovers off, so the page leaves Ctrl/Cmd +/-/0 to the browser.
step("interface zoom is left to the browser");
const zoomKeyTaken = await js(`(() => { const e = new KeyboardEvent('keydown', { key: '=', code: 'Equal', ctrlKey: true, metaKey: navigator.platform.startsWith('Mac'), bubbles: true, cancelable: true });
  document.body.dispatchEvent(e); return e.defaultPrevented; })()`);
check(!zoomKeyTaken, "Ctrl + = reaches the browser's own zoom");

// ---- the update pill ---------------------------------------------------------------------
step("the update pill");
await waitFor("the update pill", "[...document.querySelectorAll('button')].some(b => (b.getAttribute('aria-label')||'').startsWith('Update 9.9.9'))", 15000);
const pill = "[...document.querySelectorAll('button')].find(b => (b.getAttribute('aria-label')||'').startsWith('Update 9.9.9'))";
await mouseAt(pill);
await waitFor("the update popover", "document.body.innerText.includes('Kvistcode 9.9.9 is available')");
await sleep(400);
writeFileSync(shotPath, Buffer.from((await send("Page.captureScreenshot", { format: "png" })).data, "base64"));
step(`screenshot: ${shotPath}`);

// ---- offline, then back (no reload) --------------------------------------------------------
step("the server goes away, then comes back");
await key("Escape", "Escape", 27);
await js("window.__marker = 'before'");
// Same command line, environment and data dir; stopped and started by pid (the lib tracks it).
const startServer = () => stack.startServer();
let serverPid = stack.serverPid;
const stopServer = () => stack.stopServer();
await stopServer();
await waitFor("the offline banner", "document.body.innerText.includes(\"Can't reach the Kvistcode server\")", 30000);
check(true, "the offline banner shows while the server is down");
serverPid = startServer();
await js(`(() => { const b = [...document.querySelectorAll('button')].find(b => b.innerText.trim() === 'Retry now'); b?.click(); return !!b; })()`);
await waitFor("the banner to go", "!document.body.innerText.includes(\"Can't reach the Kvistcode server\")", 30000);
check((await js("window.__marker")) === "before", "back online without a reload");

// ---- install: restarting banner, then the reload -------------------------------------------
step("Install & restart");
await mouseAt(pill);
await waitFor("the update popover", "document.body.innerText.includes('Kvistcode 9.9.9 is available')");
await clickLabel("Install & restart");
if (await js("document.body.innerText.includes('Install the update now?')")) await clickLabel("Install now");
await waitFor("the restarting banner", "document.body.innerText.includes('The server is restarting into the update')", 15000);
check(fakeUpdate.installs === 1, "the install went to the server's updater");
check(true, "the restarting banner shows");
fakeUpdate.phase = "idle";
fakeUpdate.current = "9.9.9";
fakeUpdate.latest = null;
await stopServer();
serverPid = startServer();
await waitFor("the page to reload", "window.__marker === undefined && document.body.innerText.includes('New agent')", 40000);
check(true, "the page reloaded once the server was back");
check(!(await js("[...document.querySelectorAll('button')].some(b => (b.getAttribute('aria-label')||'').startsWith('Update '))")), "no update pill after the update");

console.log(`server pid now ${serverPid}`);
const unexpected = [...new Set(problems)].filter((p) => !/^4\d\d (test_notification|upload_sound|export_agent)$/.test(p) && !/Failed to load resource/.test(p));
console.log(unexpected.length ? `page problems:\n  ${unexpected.join("\n  ")}` : "no page errors");
console.log(failures.length ? `${failures.length} FAILED:\n  ${failures.join("\n  ")}` : "all checks passed");
ws.close();
browserWs.close();
process.exit(failures.length ? 1 : 0);
