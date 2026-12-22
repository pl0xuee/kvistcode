// Automation in the desktop web UI served by kvistcode-server, through a real browser over the
// Chrome DevTools Protocol (no dependencies: Node 22+'s WebSocket): Automations (schedules and triggers)
// (webhook listener and address), the Mission Control board, terminal-session import, diagnostics
// and the Usage page, then what a phone-level browser is refused. Helpers copied from
// web_ui_smoke.mjs. Starts its own scratch server (temp data dir and HOME, the ACP mock as Claude
// and Grok) and headless Chrome with a temp profile (scripts/web_ui_smoke_lib.mjs), and stops both
// by pid at the end. Needs `npm run build:web` in apps/desktop, then `cargo build -p kvistcode-server`.
//
// node scripts/web_ui_smoke_F.mjs [server port=48221] [cdp port=48222] [hook port=48223] [shot=target/web-ui-F.png]
// The webhook listener goes on <hook port>.
import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { mockAcp, patience, retry, root, startStack } from "./web_ui_smoke_lib.mjs";

const [serverPort = "48221", cdpPort = "48222", hookPort = "48223", shotPath = join(root, "target/web-ui-F.png")] = process.argv.slice(2);
const stack = await startStack({ name: "F", serverPort, cdpPort, env: { KVISTCODE_CLAUDE_COMMAND: `python3 ${mockAcp}` } });
const { project, home } = stack;
const port = stack.cdpPort;
const fullLink = stack.pair(true);
const phoneLink = stack.pair(false);
const origin = new URL(fullLink).origin;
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
    // Folders are chosen in the server's folder browser; a window prompt is a bug.
    problems.push(`window ${m.params.type}: "${m.params.message}"`);
    send("Page.handleJavaScriptDialog", { accept: false });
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
      const seen = await js("[...document.querySelectorAll('[data-sonner-toast], [role=dialog]')].map(e => e.innerText.replace(/\\s+/g, ' ').slice(0, 400)).join(' | ') || location.pathname + ': ' + document.body.innerText.replace(/\\s+/g, ' ').slice(0, 600)").catch(() => "");
      throw new Error(`timed out waiting for ${what}; at ${await js("location.href").catch(() => "?")}; on screen: ${seen}\n${problems.join("\n")}`);
    }
    await sleep(250);
  }
}
const step = (s) => console.log(`- ${s}`);
const fails = [];
const check = (ok, what) => {
  console.log(`  ${ok ? "ok" : "FAIL"}: ${what}`);
  if (!ok) fails.push(what);
};
const clickLabel = (label) =>
  js(`(() => { const b = [...document.querySelectorAll('button,[role=menuitem],[role=option],[role=radio]')]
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
async function typeInto(selector, text) {
  await js(`(() => { const e = document.querySelector(${JSON.stringify(selector)}); e.focus(); e.select?.(); })()`);
  await send("Input.insertText", { text });
  await sleep(100);
}
const bodyHas = (text) => js(`document.body.innerText.includes(${JSON.stringify(text)})`);
// The server's folder browser (components/server/FolderBrowser.tsx), opened by "Browse…".
const BROWSER = "[...document.querySelectorAll('[role=dialog]')].find(d => d.innerText.includes('Choose a folder'))";
async function chooseFolder(path, field) {
  await waitFor("the server's folder browser", `!!${BROWSER}?.querySelector('nav[aria-label="Folder path"] [aria-current=location]')`);
  // The last breadcrumb turns into a path field.
  await js(`${BROWSER}.querySelector('nav[aria-label="Folder path"] [aria-current=location]').click()`);
  await waitFor("the path field", `!!${BROWSER}?.querySelector('input[aria-label="Folder path"]')`);
  await typeInto("input[aria-label='Folder path']", path);
  await send("Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" });
  await send("Input.dispatchKeyEvent", { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 });
  await waitFor("the folder to open", `!${BROWSER}.querySelector('input[aria-label="Folder path"]')`);
  await clickLabel("Use this folder");
  await waitFor("the folder browser to close", `!${BROWSER}`);
  await waitFor("the folder in the field", `document.querySelector(${JSON.stringify(field)}).value === ${JSON.stringify(path)}`);
  check(await js(dialogOpen), "the folder browser closes on its own, the dialog behind it stays");
}
// Whether the schedule dialog's "Run without asking" option is disabled (undefined: not found).
// The dialog's "Run without asking" switch (components/RunWithoutAsking.tsx); undefined if missing.
const skipAskingDisabled = `document.querySelector('[role=dialog] [role=switch][aria-label="Run without asking"]')?.disabled`;
const dialogOpen = "!!document.querySelector('[role=dialog]')";
const dialogClosed = "!document.querySelector('[role=dialog]')";
async function call(token, command, args = {}) {
  const res = await fetch(`${origin}/api/invoke/${command}`, {
    method: "POST",
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: JSON.stringify(args),
  });
  const text = await res.text();
  let body = text;
  try {
    body = JSON.parse(text);
  } catch {}
  return { status: res.status, body };
}
/**
 * Clicks `label` until `ready` holds (it is clicked only while it doesn't): on a slow runner the
 * button can be there before its view takes clicks, or a tab still be switching.
 */
async function clickUntil(label, ready, what) {
  const act = async () => (await js(ready).catch(() => false)) || (await clickLabel(label));
  if (!(await retry(act, () => js(ready), { what }))) await waitFor(what, ready);
}
async function openView(label, ready) {
  if (!(await mouseAt(`document.querySelector('nav[aria-label=Primary] [aria-label=${JSON.stringify(label)}]')`))) {
    await clickLabel(label);
  }
  await waitFor(`the ${label} page`, ready);
}

await send("Runtime.enable");
await send("Page.enable");
await send("Network.enable");
await send("Emulation.setFocusEmulationEnabled", { enabled: true });
await send("Emulation.setDeviceMetricsOverride", { width: 1600, height: 1000, deviceScaleFactor: 1, mobile: false });
await send("Browser.grantPermissions", { origin, permissions: ["clipboardReadWrite", "clipboardSanitizedWrite"] }).catch(() => {});

// The quick tour would cover the page: mark it seen before any page loads (its own key,
// lib/tour.ts). Opening "/" first and then the link is only a hash change on a page that may not
// have moved on yet: the pairing never ran in the headless shell.
await send("Page.addScriptToEvaluateOnNewDocument", { source: "try { localStorage.setItem('kvistcode.tour.v1', '1') } catch {}" });
step(`open ${fullLink.replace(/#pair=.*/, "#pair=…")} (full access)`);
await send("Page.navigate", { url: fullLink });
// A fresh server starts with setup (onboarding): skip it.
await waitFor("the desktop UI or setup", "location.pathname === '/desktop/' && /New agent|Skip setup/.test(document.body.innerText)");
if (await bodyHas("Skip setup")) await clickLabel("Skip setup");
await waitFor("the desktop UI","location.pathname === '/desktop/' && document.body.innerText.includes('New agent')");
if (await bodyHas("Quick tour")) {
  await clickLabel("Skip tour");
  await waitFor("the tour to close", "!document.body.innerText.includes('Quick tour')");
}
const token = await js("localStorage.getItem('armada.token')");
const state = (await call(token, "get_state")).body;
const account = state.accounts.find((a) => a.provider === "claude");
step(`paired; accounts on the server: ${state.accounts.map((a) => `${a.provider}/${a.name}`).join(", ") || "none"}`);
if (!account) throw new Error("the server has no Claude account to schedule with");

// ---- terminal-session import (gives the board a project, as on the desktop) ----
const sessionId = "smoke-session-1";
const dir = join(home, ".claude", "projects", project.replace(/[^A-Za-z0-9]/g, "-"));
mkdirSync(dir, { recursive: true });
writeFileSync(
  join(dir, `${sessionId}.jsonl`),
  [
    { type: "user", cwd: project, timestamp: "2026-12-01T10:00:00Z", message: { content: "Tidy the README" } },
    { type: "assistant", cwd: project, message: { content: [{ type: "text", text: "Tidied it." }] } },
  ]
    .map((l) => JSON.stringify(l))
    .join("\n") + "\n",
);
const sessions = await call(token, "list_external_sessions", { provider: "claude", projectPath: project });
check(sessions.status === 200 && sessions.body.some((s) => s.id === sessionId), `list_external_sessions finds the terminal session (${sessions.status})`);
const imported = await call(token, "import_external_session", {
  req: { provider: "claude", accountId: account.id, projectPath: project, sessionId },
});
check(imported.status === 200 && imported.body.title === "Tidy the README", `import_external_session made an agent: "${imported.body.title}"`);
await waitFor("the imported agent in the sidebar", "document.body.innerText.includes('Tidy the README')");
step("imported agent shows in the sidebar");

// ---- Automations: Schedules ----
step("Schedules: new schedule");
// Wait for the page's own Schedules/Triggers switch: the rail button's tooltip also says "Automations".
await openView("Automations", "!!document.querySelector('[role=radiogroup][aria-label=Automations]') && !document.querySelector('[aria-label=\"Loading schedules\"]')");
await clickUntil("New schedule", dialogOpen, "the schedule dialog");
await typeInto("#sch-name", "Nightly dependency audit");
await typeInto("#sch-project", "");
await clickLabel("Browse…");
await chooseFolder(project, "#sch-project");
await typeInto("[role=dialog] textarea", "Check for outdated dependencies and list them.");
const autoDisabled = await js(skipAskingDisabled);
check(autoDisabled === false, "full access: \"Run without asking\" can be chosen");
await clickLabel("Create schedule");
await waitFor("the schedule to be saved", `${dialogClosed} && document.body.innerText.includes('Nightly dependency audit')`);
const schedules = (await call(token, "list_schedules")).body;
check(schedules.length === 1 && schedules[0].projectPath === project, `list_schedules has it (${schedules.length})`);

// ---- Triggers: the listener, a webhook trigger and its address ----
step("Triggers: incoming webhooks on port " + hookPort);
await clickUntil("Triggers", "!!document.querySelector('[aria-label=\"Incoming webhooks port\"]')", "the Triggers tab");
await typeInto("[aria-label='Incoming webhooks port']", hookPort);
// Turned on once: a click only while it is still off (a second one would turn it off again).
const listening = "document.body.innerText.includes('Taking webhooks at') || document.body.innerText.includes('Listening on the server only')";
const listenerOn = "document.querySelector('[aria-label=\"Incoming webhooks\"]')?.getAttribute('aria-checked') === 'true'";
const switchOn = async () => (await js(`${listenerOn} || (${listening})`)) || (await mouseAt("document.querySelector('[aria-label=\"Incoming webhooks\"]')"));
if (!(await retry(switchOn, () => js(listening), { what: "the listener" }))) await waitFor("the listener to run", listening);
step(`listener: ${await js("[...document.querySelectorAll('section[aria-label=\"Triggers\"] span')].map(s => s.innerText).find(t => t.startsWith('Taking webhooks') || t.startsWith('Listening on'))")}`);
await clickUntil("New trigger", dialogOpen, "the trigger dialog");
await typeInto("#trg-name", "Deploy hook");
await js(`[...document.querySelectorAll('[role=dialog] [aria-label="Event source"] [role=radio]')].find(e => e.innerText.trim() === 'Webhook').click()`);
await clickLabel("Browse…");
await chooseFolder(project, "#trg-project");
await typeInto("[role=dialog] textarea", "A deploy finished; check the logs.");
await clickLabel("Create trigger");
await waitFor("the trigger to be saved", `${dialogClosed} && document.body.innerText.includes('Deploy hook')`);
await clickUntil("Edit Deploy hook", dialogOpen, "the trigger dialog");
await clickLabel("Show address and secret");
const hookUrl = await waitFor("the webhook address", "[...document.querySelectorAll('[role=dialog] *')].map(e => e.childElementCount === 0 ? e.innerText : '').find(t => /^https?:\\/\\/.*\\/hook\\//.test(t ?? ''))");
step(`webhook address: ${hookUrl.replace(/\/hook\/.*/, "/hook/…")}`);
const triggers = (await call(token, "list_triggers")).body;
const trig = triggers.triggers.find((t) => t.name === "Deploy hook");
const reachable = triggers.webhook.reachableAt;
check(
  reachable ? hookUrl.startsWith(`${reachable}/hook/`) : hookUrl.startsWith(`http://127.0.0.1:${hookPort}/hook/`),
  reachable ? `the address is the server's own (${reachable}), not localhost` : "loopback server: the address is the local listener",
);
const info = (await call(token, "trigger_webhook_info", { triggerId: trig.id })).body;
// A wrong secret is refused, at the address the UI shows.
const wrong = await fetch(info.url, { method: "POST", headers: { Authorization: "Bearer not-the-secret" }, body: "{}" });
check([401, 403].includes(wrong.status), `a wrong secret is refused at that address (${wrong.status})`);
await send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
await send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
await waitFor("the dialog to close", dialogClosed);

// ---- Mission Control board ----
step("Mission Control: board card");
await openView("Mission Control", "!!document.querySelector('[aria-label=\"Mission Control\"][role=radiogroup]')");
await clickUntil("Board", "!!document.querySelector('[aria-label=\"New card\"]')", "the board");
await clickUntil("New card", dialogOpen, "the card dialog");
await typeInto("#card-title", "Upgrade the test runner");
await typeInto("#card-notes", "Vitest 4, then fix what breaks.");
await clickLabel("Add card");
await waitFor("the card", `${dialogClosed} && document.body.innerText.includes('Upgrade the test runner')`);
const cards = (await call(token, "board_cards", { projectPath: project })).body;
check(cards.length === 1 && cards[0].title === "Upgrade the test runner", `board_cards has it (${cards.length})`);
await sleep(800);
mkdirSync(join(shotPath, ".."), { recursive: true });
writeFileSync(shotPath, Buffer.from((await send("Page.captureScreenshot", { format: "png" })).data, "base64"));
step(`screenshot: ${shotPath}`);

// ---- Usage and diagnostics ----
await openView("Usage", "document.body.innerText.includes('What your agents used since') || document.body.innerText.includes('No usage yet')");
step("Usage page rendered");
await openView("Settings", "!!document.querySelector('[aria-label=\"Settings sections\"]')");
await js("[...document.querySelectorAll('[aria-label=\"Settings sections\"] button')].find(b => b.innerText.trim() === 'About').click()");
await waitFor("the About page", "document.body.innerText.includes('Copy diagnostics')");
await clickLabel("Copy diagnostics");
await waitFor("the copy notice", "/Diagnostics|copied|Couldn't copy/i.test([...document.querySelectorAll('[data-sonner-toast]')].map(t => t.innerText).join(' '))", 15000);
step(`copy notice: ${await js("[...document.querySelectorAll('[data-sonner-toast]')].map(t => t.innerText.replace(/\\s+/g, ' ')).join(' | ')")}`);
const report = (await call(token, "diagnostics")).body;
const pairCode = phoneLink.split("#pair=")[1];
check(typeof report === "string" && report.includes("kvistcode-server"), "diagnostics: a report from the server");
check(!report.includes(token) && !report.includes(info.secret) && !report.includes(trig.pathToken ?? "\u0000") && !report.includes(pairCode), "diagnostics: no device token, webhook secret or URL token, or pairing code");

// ---- a phone-level browser ----
step("phone-level pairing");
const paired = await (await fetch(`${origin}/api/pair`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ code: pairCode, deviceName: "smoke phone" }) })).json();
const phone = paired.token;
for (const [command, args] of [
  ["set_trigger_webhook", { enabled: false, port: null }],
  ["trigger_webhook_info", { triggerId: trig.id }],
  ["regenerate_trigger_webhook", { triggerId: trig.id }],
]) {
  const r = await call(phone, command, args);
  check(r.status === 403, `phone: ${command} refused (${r.status})`);
}
const phoneTriggers = (await call(phone, "list_triggers")).body;
check(phoneTriggers.triggers.every((t) => t.pathToken === "\u2022".repeat(8)), "phone: webhook URL tokens are masked");
const auto = await call(phone, "save_schedule", { schedule: { ...schedules[0], permissionMode: "auto" } });
check(auto.status === 200 && auto.body?.permissionMode === "auto", `phone: can turn on running without asking (${auto.status})`);
check((await call(phone, "board_cards", { projectPath: project })).status === 200, "phone: the board works");
// The pairing code is spent: this browser takes the phone-level token directly.
await js(`localStorage.clear(); localStorage.setItem('kvistcode.tour.v1', '1');
  localStorage.setItem('armada.token', ${JSON.stringify(phone)}); localStorage.setItem('armada.tokenScope', 'owner')`);
await send("Page.navigate", { url: `${origin}/desktop/` });
await waitFor("the desktop UI (phone level)", "location.pathname === '/desktop/' && document.body.innerText.includes('New agent')");
if (await bodyHas("Quick tour")) await clickLabel("Skip tour");
await openView("Automations", "!!document.querySelector('[role=radiogroup][aria-label=Automations]') && document.body.innerText.includes('Nightly dependency audit')");
await clickUntil("Triggers", "!!document.querySelector('[aria-label=\"Incoming webhooks\"]')", "the Triggers tab");
const listenerGreyed = await js("!!document.querySelector('[aria-label=\"Incoming webhooks\"]')?.closest('[aria-disabled=true]')");
check(listenerGreyed, "phone: the incoming webhooks switch is greyed out");
step(`its reason: ${await js("document.querySelector('[aria-label=\"Incoming webhooks\"]')?.closest('[aria-disabled=true]')?.getAttribute('aria-label')")}`);
await clickUntil("Schedules", "!document.querySelector('section[aria-label=Triggers]')", "the Schedules tab");
await clickUntil("New schedule", dialogOpen, "the schedule dialog");
const phoneAuto = await js(skipAskingDisabled);
check(phoneAuto === false, "phone: \"Run without asking\" can be chosen");
const phoneNote = await js("[...document.querySelectorAll('[role=dialog] p')].some(p => p.innerText.includes('--pair --full'))");
check(!phoneNote, "phone: no re-pairing note in the schedule dialog");

// Cleanup through the API (the data dir is scratch anyway).
await call(token, "delete_trigger", { triggerId: trig.id });
await call(token, "delete_schedule", { scheduleId: schedules[0].id });
await call(token, "delete_board_card", { id: cards[0].id });
await call(token, "set_trigger_webhook", { enabled: false, port: null });

// The phone-level 403s above are expected; anything else is a problem.
const expected = new Set();
const unexpected = [...new Set(problems)].filter((p) => !expected.has(p));
console.log(unexpected.length ? `problems:\n  ${unexpected.join("\n  ")}` : "no page errors");
console.log(fails.length ? `FAILED: ${fails.length}` : "all checks passed");
ws.close();
process.exit(fails.length || unexpected.length ? 1 : 0);
