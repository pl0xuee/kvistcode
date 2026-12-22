// Settings and setup in the desktop web UI served by kvistcode-server, through a real browser
// (Chrome DevTools Protocol, no dependencies: Node 22+). Same approach as web_ui_smoke.mjs, but it
// starts everything itself, on scratch data, and stops it by pid:
//   - a fresh server (setup shows; walk it to the end),
//   - every Settings page renders, greyed controls listed with their reasons,
//   - a setting changes from the browser, "Unpair all" pairs this browser again,
//   - a phone-level pairing: the full-only commands are refused, the UI says how to get full access.
//
// node scripts/web_ui_smoke_A.mjs [server binary] [screenshot dir]
// Defaults: target/debug/kvistcode-server (after `npm run build:web` in apps/desktop) and target/.
// Ports 48100 (server) and 48101 (Chrome). Needs google-chrome-stable, chromium or $CHROME.
import { spawn, execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, mkdirSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { findChrome, patience, removeDir, retry } from "./web_ui_smoke_lib.mjs";

const repo = resolve(import.meta.dirname, "..");
const bin = resolve(process.argv[2] ?? join(repo, "target/debug/kvistcode-server"));
const shots = resolve(process.argv[3] ?? join(repo, "target"));
const SERVER_PORT = 48100;
const CDP_PORT = 48101;
const base = `http://127.0.0.1:${SERVER_PORT}`;

const scratch = mkdtempSync(join(tmpdir(), "kvt-smoke-A-"));
const dataDir = join(scratch, "data");
const home = join(scratch, "home");
const project = join(scratch, "project");
for (const d of [dataDir, home, project]) mkdirSync(d, { recursive: true });
// Nothing real: no keyring, no session bus, no ~/.claude or ~/.codex, no tool installs.
const env = {
  ...process.env,
  HOME: home,
  XDG_CONFIG_HOME: join(home, ".config"),
  XDG_DATA_HOME: join(home, ".local/share"),
  KVISTCODE_SECRETS: "memory",
  DBUS_SESSION_BUS_ADDRESS: "unix:path=/nonexistent/bus",
  KVISTCODE_GROK_COMMAND: `python3 ${join(repo, "crates/kvistcode-core/tests/mock_acp.py")}`,
  KVISTCODE_NO_TOOL_UPDATES: "1",
};
const children = [];
function stopAll() {
  for (const c of children.reverse()) {
    try {
      process.kill(c.pid, "SIGTERM");
    } catch {
      // already gone
    }
  }
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const step = (s) => console.log(`- ${s}`);
const problems = [];
const failures = [];
const check = (ok, what) => {
  console.log(`  ${ok ? "ok" : "FAIL"}: ${what}`);
  if (!ok) failures.push(what);
};

async function until(what, fn, ms = 20000) {
  const end = Date.now() + ms * patience;
  for (;;) {
    const v = await Promise.resolve()
      .then(fn)
      .catch(() => null);
    if (v) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(250);
  }
}

function pairLink(full) {
  const out = execFileSync(bin, ["--data-dir", dataDir, "--pair", ...(full ? ["--full"] : [])], { env, encoding: "utf8" });
  const link = out.match(/https?:\/\/\S+#pair=\S+/)?.[0];
  if (!link) throw new Error(`no pairing link in: ${out}`);
  return link;
}

/** POST /api/invoke/<command> with `token`, from Node (not the page): status and body. */
async function invoke(token, command, args = {}) {
  const res = await fetch(`${base}/api/invoke/${command}`, {
    method: "POST",
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: JSON.stringify(args),
  });
  const text = await res.text();
  let body = null;
  try {
    body = JSON.parse(text);
  } catch {
    body = text;
  }
  return { status: res.status, body };
}

async function main() {
  step(`server on ${base}, data in ${scratch}`);
  const server = spawn(bin, ["--data-dir", dataDir, "--port", String(SERVER_PORT), "--no-tool-updates"], {
    env,
    stdio: ["ignore", "ignore", "pipe"],
  });
  children.push(server);
  let serverLog = "";
  server.stderr.on("data", (d) => (serverLog += d));
  await until("the server", async () => (await fetch(`${base}/api/health`).catch(() => fetch(base))).status < 500);
  // `--pair` talks to the server over data/admin.sock, which it opens just after the HTTP port.
  await until("the admin socket", () => existsSync(join(dataDir, "admin.sock")));

  const chrome = findChrome();
  const browser = spawn(
    chrome,
    [
      "--headless=new",
      `--remote-debugging-port=${CDP_PORT}`,
      `--user-data-dir=${join(scratch, "chrome")}`,
      "--password-store=basic",
      "--use-mock-keychain",
      "--no-first-run",
      "--no-default-browser-check",
      "about:blank",
    ],
    { env, stdio: "ignore" },
  );
  children.push(browser);
  const list = await until("Chrome", async () => (await fetch(`http://127.0.0.1:${CDP_PORT}/json/list`)).json());
  const ws = new WebSocket(list.find((t) => t.type === "page").webSocketDebuggerUrl);
  await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = j)));

  // CDP plumbing, as in web_ui_smoke.mjs.
  let id = 0;
  const pending = new Map();
  let confirmDialogs = true;
  const send = (method, params = {}) =>
    new Promise((resolve, reject) => {
      const n = ++id;
      pending.set(n, (m) => (m.error ? reject(new Error(JSON.stringify(m.error))) : resolve(m.result)));
      ws.send(JSON.stringify({ id: n, method, params }));
    });
  const expected403 = new Set();
  ws.onmessage = (e) => {
    const m = JSON.parse(e.data);
    if (m.id && pending.has(m.id)) {
      pending.get(m.id)(m);
      pending.delete(m.id);
    } else if (m.method === "Page.javascriptDialogOpening") {
      send("Page.handleJavaScriptDialog", { accept: confirmDialogs, promptText: project });
    } else if (m.method === "Runtime.exceptionThrown") {
      problems.push(`exception: ${m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text}`);
    } else if (m.method === "Runtime.consoleAPICalled" && m.params.type === "error") {
      problems.push(`console.error: ${m.params.args.map((a) => a.value ?? a.description).join(" ")}`);
    } else if (m.method === "Network.responseReceived" && m.params.response.url.includes("/api/invoke/")) {
      const cmd = m.params.response.url.split("/api/invoke/")[1];
      if (m.params.response.status >= 400 && !expected403.has(cmd)) problems.push(`${m.params.response.status} ${cmd}`);
    }
  };
  const js = async (expr) => {
    const r = await send("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result.value;
  };
  const waitFor = (what, expr, ms) => until(what, () => js(expr), ms);
  const text = () => js("document.body.innerText");
  const clickLabel = (label, scope = "document") =>
    js(`(() => { const b = [...${scope}.querySelectorAll('button,[role=menuitem],[role=option],[role=switch],[role=radio]')]
        .find(e => e.offsetParent && !e.disabled && !e.closest('[inert]') && ((e.getAttribute('aria-label') || '').startsWith(${JSON.stringify(label)}) || e.innerText.trim().startsWith(${JSON.stringify(label)})));
        if (!b) return false; b.click(); return true; })()`);
  const shot = async (name) => {
    const r = await send("Page.captureScreenshot", { format: "png" });
    const path = join(shots, name);
    writeFileSync(path, Buffer.from(r.data, "base64"));
    step(`screenshot: ${path}`);
  };
  const token = () => js("localStorage.getItem('armada.token')");
  const pageInvoke = (command, args = {}) =>
    js(`fetch('/api/invoke/${command}', { method: 'POST', headers: { Authorization: 'Bearer ' + localStorage.getItem('armada.token'), 'Content-Type': 'application/json' }, body: ${JSON.stringify(JSON.stringify(args))} }).then(async r => ({ status: r.status, body: await r.json().catch(() => null) }))`);
  /** Greyed-out controls on the page now: their reasons, counted. */
  const greyed = () =>
    js(`(() => { const m = {}; for (const e of document.querySelectorAll('[aria-disabled=true][aria-label]')) {
        if (!e.offsetParent) continue; const what = (e.innerText.trim() || e.querySelector('[aria-label]')?.getAttribute('aria-label') || e.querySelector('input')?.id || '?').replace(/\\s+/g, ' ').slice(0, 40);
        const k = what + ': ' + e.getAttribute('aria-label'); m[k] = (m[k] || 0) + 1; } return m; })()`);

  await send("Runtime.enable");
  await send("Page.enable");
  // The first-run tour opens a moment after load (later on a slow machine): mark it seen so it
  // never covers the flow.
  await send("Page.addScriptToEvaluateOnNewDocument", { source: "try { localStorage.setItem('kvistcode.tour.v1', '1') } catch {}" });
  await send("Network.enable");
  await send("Emulation.setFocusEmulationEnabled", { enabled: true });
  await send("Emulation.setDeviceMetricsOverride", { width: 1600, height: 1000, deviceScaleFactor: 1, mobile: false });

  // 1. A fresh server: setup shows (the spike skipped it), walk it to the end.
  const fullLink = pairLink(true);
  step("open the full-access pairing link");
  await send("Page.navigate", { url: fullLink });
  await waitFor("setup", "location.pathname === '/desktop/' && document.body.innerText.includes('Skip setup')");
  check(true, "setup shows on a fresh server");
  // Each step slides in: a click that lands while it is still moving (or the old step is still
  // inert) does nothing. Click the way on again, only while the next step isn't there yet.
  const onTo = async (label, scope, what, next) => {
    const there = `document.body.innerText.includes(${JSON.stringify(next)})`;
    const act = async () => (await js(there).catch(() => false)) || (await clickLabel(label, scope));
    if (!(await retry(act, () => js(there), { what }))) await waitFor(what, there);
  };
  await onTo("Get started", "document", "the providers step", "Your AI tools");
  const providerGreyed = await greyed();
  step(`providers step, greyed: ${JSON.stringify(providerGreyed)}`);
  await shot("web-ui-A-setup-providers.png");
  // Move on without installing: "Skip for now" (install not served) or the step's own way on.
  const footer = "document.querySelector('footer')";
  const accountsStep = "document.body.innerText.includes('Sign in once')";
  let onward = null;
  const pressOnward = async () =>
    (await js(accountsStep).catch(() => false)) ||
    (onward = await js(`(() => { const bs = [...${footer}.querySelectorAll('button')].filter(b => b.offsetParent && !b.disabled && !b.closest('[inert]') && !/Back/.test(b.innerText) && !/Install/.test(b.innerText));
      const b = bs[bs.length - 1]; if (!b) return null; b.click(); return b.innerText.trim(); })()`) ?? onward);
  const movedOn = await retry(pressOnward, () => js(accountsStep), { what: "the accounts step" });
  step(`providers step: pressed "${onward}"`);
  if (!movedOn) await waitFor("the accounts step", accountsStep);
  step(`accounts step, greyed: ${JSON.stringify(await greyed())}`);
  await onTo("Continue", footer, "the agents step", "How much can agents do on their own?");
  step(`agents step, greyed: ${JSON.stringify(await greyed())}`);
  await onTo("Continue", footer, "the alerts step", "Attention, not babysitting");
  step(`alerts step, greyed: ${JSON.stringify(await greyed())}`);
  await onTo("Continue", footer, "the last step", "Launch Kvistcode");
  await onTo("Launch Kvistcode", "document", "the desktop UI", "New agent");
  const state = await pageInvoke("get_state");
  check(state.body?.settings?.onboarded === true, "finishing setup saved onboarded on the server");
  // The quick tour follows setup (after a moment): skip it.
  if (await waitFor("the quick tour", "document.body.innerText.includes('Quick tour')", 5000).catch(() => false)) {
    await clickLabel("Skip tour");
    await waitFor("the tour to close", "!document.body.innerText.includes('Quick tour')");
  }

  // 2. Every Settings page renders.
  const walkSettings = async (label) => {
    if (await js("document.body.innerText.includes('Quick tour')")) await clickLabel("Skip tour");
    const opened = await clickLabel("Settings");
    await waitFor(`Settings (clicked: ${opened})`, "!!document.querySelector('nav [role=group] button[aria-current=page]')");
    const pages = await js("[...document.querySelectorAll('nav button')].filter(b => b.offsetParent && b.closest('[role=group]')).map(b => b.innerText.trim())");
    step(`${label}: pages ${JSON.stringify(pages)}`);
    const seen = {};
    for (const p of pages) {
      await js(`[...document.querySelectorAll('nav [role=group] button')].find(b => b.innerText.trim() === ${JSON.stringify(p)}).click()`);
      await waitFor(`Settings → ${p}`, `document.querySelector('nav [role=group] button[aria-current=page]')?.innerText.trim() === ${JSON.stringify(p)}`);
      await sleep(500);
      const words = await js("(document.querySelector('main') ?? document.body).innerText.length");
      check(words > 80, `${label}: Settings → ${p} renders`);
      const notes = await js("[...document.querySelectorAll('[role=note]')].filter(e => e.offsetParent).map(e => e.innerText.slice(0, 70))");
      seen[p] = { ...(await greyed()), ...Object.fromEntries(notes.map((n) => [`note: ${n}`, 1])) };
      if (p !== "Tools & MCP" && p !== "Project rules") continue;
      // Both have tabs of their own (MCP servers and the local MCP server, worktrees, sandbox...).
      const tabs = await js("[...document.querySelectorAll('[role=radio]')].filter(b => b.offsetParent && !b.disabled && /^(Instructions|MCP|Skills|Permissions|Hooks|Worktrees|Sandbox|Second)/.test(b.innerText.trim())).map(b => b.innerText.trim().split(/\\s/)[0])");
      for (const t of tabs) {
        await js(`[...document.querySelectorAll('[role=radio]')].find(b => b.innerText.trim().startsWith(${JSON.stringify(t)})).click()`);
        await sleep(600);
        const words = await js("(document.querySelector('main') ?? document.body).innerText.length");
        check(words > 80, `${label}: Settings → ${p} → ${t} renders`);
        const notes = await js("[...document.querySelectorAll('[role=note]')].filter(e => e.offsetParent).map(e => e.innerText.slice(0, 70))");
        seen[`${p} → ${t}`] = { ...(await greyed()), ...Object.fromEntries(notes.map((n) => [`note: ${n}`, 1])) };
      }
    }
    return seen;
  };
  const fullPages = await walkSettings("full");
  for (const [p, g] of Object.entries(fullPages)) if (Object.keys(g).length) step(`full: ${p} greyed: ${JSON.stringify(g)}`);

  // General: screenshot, and a setting changed from the browser lands on the server.
  await js(`[...document.querySelectorAll('nav [role=group] button')].find(b => b.innerText.trim() === 'General').click()`);
  await sleep(600);
  await shot("web-ui-A-settings-general.png");
  const themeBefore = (await pageInvoke("get_state")).body.settings.theme;
  await js("document.getElementById('theme-system').click()");
  const themeAfter = await until("the theme to save", async () => {
    const t = (await pageInvoke("get_state")).body.settings.theme;
    return t !== themeBefore ? t : null;
  });
  check(themeAfter !== themeBefore, `theme saved from the browser (${themeBefore} → ${themeAfter})`);
  await js("document.getElementById('theme-system').click()");
  await sleep(500);

  // Phone & remote: this browser is marked; "Unpair all" pairs it again instead of locking it out.
  await js(`[...document.querySelectorAll('nav [role=group] button')].find(b => b.innerText.trim() === 'Phone & remote').click()`);
  await waitFor("the device list", "document.body.innerText.includes('This browser')");
  check(true, "Phone & remote marks this browser");
  await shot("web-ui-A.png");
  const before = await token();
  await clickLabel("Unpair all");
  await waitFor("the confirm dialog", "!!document.querySelector('[role=alertdialog]')");
  await clickLabel("Unpair all", "document.querySelector('[role=alertdialog]')");
  const after = await until("a new pairing", async () => {
    const t = await token();
    return t && t !== before ? t : null;
  });
  await waitFor("the desktop UI again", "document.body.innerText.includes('New agent') && !document.body.innerText.includes('Pair this browser')");
  check(after !== before, "Unpair all: this browser paired again with a new token");
  check((await invoke(before, "get_state")).status === 401, "Unpair all: the old token is refused");
  check((await invoke(after, "get_state")).status === 200, "Unpair all: the new token works");

  // Share links from the browser (an agent to share: the Grok mock).
  const grokAccount = (await pageInvoke("get_state")).body.accounts?.find((a) => a.provider === "grok");
  const created = await pageInvoke("create_agent", {
    req: {
      provider: "grok",
      accountId: grokAccount?.id ?? "",
      projectPath: project,
      prompt: "hello",
      title: null,
      worktree: false,
      model: null,
      groupId: null,
      customAgentId: null,
      attachments: [],
    },
  });
  if (created.status === 200) {
    const agentId = created.body?.id ?? created.body?.agent?.id;
    const link = await pageInvoke("create_share_link", { agentId, hours: 1 });
    check(link.status === 200, "create_share_link from the browser");
    const linkId = link.body?.id ?? link.body?.link?.id;
    if (linkId) check((await pageInvoke("revoke_share_link", { id: linkId })).status === 200, "revoke_share_link from the browser");
  } else {
    step(`(no agent to share: create_agent → ${created.status} ${JSON.stringify(created.body)})`);
  }

  // 3. A phone-level pairing: full-only commands refused, the UI says how to get full access.
  const phoneLink = pairLink(false);
  for (const c of ["remote_rotate_token", "remote_revoke_device", "local_mcp_rotate_token", "update_settings"]) expected403.add(c);
  step("open the phone-access pairing link");
  await send("Page.navigate", { url: phoneLink });
  await waitFor("the desktop UI as a phone-level browser", "location.pathname === '/desktop/' && document.body.innerText.includes('New agent')");
  const phone = await token();
  check(phone && phone !== after, "paired with phone access");
  check((await invoke(phone, "remote_rotate_token")).status === 403, "phone: remote_rotate_token refused");
  check((await invoke(phone, "local_mcp_rotate_token")).status === 403, "phone: local_mcp_rotate_token refused");
  check((await invoke(phone, "remote_revoke_device", { id: "x" })).status === 403, "phone: remote_revoke_device refused");
  const st = (await invoke(phone, "get_state")).body;
  const sneaky = { ...st.settings, projectWorktrees: { [project]: { setupCommand: "touch pwned" } } };
  const refused = await invoke(phone, "update_settings", { settings: sneaky, baseRev: st.settingsRevision });
  check(refused.status >= 400, `phone: a worktree setup command refused (${refused.status} ${JSON.stringify(refused.body).slice(0, 120)})`);
  const phonePages = await walkSettings("phone");
  for (const [p, g] of Object.entries(phonePages)) if (Object.keys(g).length) step(`phone: ${p} greyed: ${JSON.stringify(g)}`);
  await js(`[...document.querySelectorAll('nav [role=group] button')].find(b => b.innerText.trim() === 'Phone & remote').click()`);
  await sleep(600);
  check((await text()).includes("kvistcode-server --pair --full") || Object.keys(await greyed()).some((r) => r.includes("--pair --full")), "phone: Phone & remote explains re-pairing with full access");
  await shot("web-ui-A-phone-remote.png");
  await js(`[...document.querySelectorAll('nav [role=group] button')].find(b => b.innerText.trim() === 'Project rules').click()`);
  await sleep(600);

  ws.close();
  const unexpected = [...new Set(problems)];
  console.log(unexpected.length ? `page problems:\n  ${unexpected.join("\n  ")}` : "no page errors");
  if (failures.length) {
    console.log(`server log tail:\n${serverLog.split("\n").slice(-20).join("\n")}`);
    throw new Error(`${failures.length} check(s) failed`);
  }
}

let code = 0;
try {
  await main();
  console.log("smoke A: all checks passed");
} catch (e) {
  console.error(`smoke A failed: ${e.message}`);
  code = 1;
} finally {
  stopAll();
  await sleep(500);
  removeDir(scratch);
}
process.exit(code);
