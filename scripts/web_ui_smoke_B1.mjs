// Chunk B1's real-browser check of the agent view on kvistcode-server: the composer's mode menu
// (every mode can be picked at phone level too), helpers (spawn, the helper model menu, tiled
// helpers), a side question (/btw), fork, remembered defaults, the budget and auto-review
// commands, and that a retried create_agent with its idempotency key makes one agent.
//
// Self-contained: starts a scratch kvistcode-server (memory secrets, no tool updates, the ACP mock
// as Grok, a temp data dir) and a headless Chrome with a temp profile, then kills both by pid and
// removes the scratch folder. Build first: `npm run build:web` in apps/desktop, then
// `cargo build -p kvistcode-server`.
//
//   node scripts/web_ui_smoke_B1.mjs [server-port=48120] [cdp-port=48121] [screenshot=target/web-ui-B1.png]
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";
import { findChrome, patience, removeDir, retry } from "./web_ui_smoke_lib.mjs";

const root = resolve(import.meta.dirname, "..");
const [
  serverPort = "48120",
  cdpPort = "48121",
  shotPath = join(root, "target/web-ui-B1.png"),
] = process.argv.slice(2);
const scratch = mkdtempSync(join(homedir(), ".cache", "kvt-b1-smoke."));
const data = join(scratch, "data");
const project = join(scratch, "project");
mkdirSync(project, { recursive: true });
const env = {
  ...process.env,
  KVISTCODE_SECRETS: "memory",
  DBUS_SESSION_BUS_ADDRESS: "unix:path=/nonexistent/bus",
  KVISTCODE_GROK_COMMAND: `python3 ${join(root, "crates/kvistcode-core/tests/mock_acp.py")}`,
  TMPDIR: scratch,
  GIT_CONFIG_GLOBAL: "/dev/null",
  GIT_AUTHOR_NAME: "Smoke",
  GIT_AUTHOR_EMAIL: "smoke@example.invalid",
  GIT_COMMITTER_NAME: "Smoke",
  GIT_COMMITTER_EMAIL: "smoke@example.invalid",
};
// Helpers need a git project (local only, no remote).
for (const args of [
  ["init", "-q", "-b", "main"],
  ["add", "."],
  ["commit", "-q", "--allow-empty", "-m", "init"],
]) {
  if (args[0] === "add") writeFileSync(join(project, "README.md"), "# smoke\n");
  execFileSync("git", args, { cwd: project, env });
}

const server = join(root, "target/debug/kvistcode-server");
const children = [];
const problems = [];
const step = (s) => console.log(`- ${s}`);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
/** Stops the server and Chrome (by pid), waits for them, removes the scratch folder and exits. */
async function finish(code) {
  await Promise.all(
    children.map(
      (c) =>
        new Promise((resolve) => {
          if (c.exitCode !== null || c.signalCode !== null) return resolve();
          c.once("exit", resolve);
          try {
            process.kill(c.pid, "SIGTERM");
          } catch {
            resolve();
          }
          setTimeout(() => {
            try {
              process.kill(c.pid, "SIGKILL");
            } catch {
              // gone
            }
            resolve();
          }, 10_000);
        }),
    ),
  );
  removeDir(scratch);
  process.exit(code);
}
// A failed top-level await may exit without finish(): never leave the server or Chrome running.
process.on("exit", () => {
  for (const c of children)
    if (c.exitCode === null && c.signalCode === null) c.kill("SIGKILL");
  removeDir(scratch);
});

const srv = spawn(
  server,
  ["--data-dir", data, "--port", serverPort, "--no-tool-updates"],
  {
    env,
    stdio: ["ignore", "ignore", "inherit"],
  },
);
children.push(srv);
const base = `http://127.0.0.1:${serverPort}`;
for (let i = 0; ; i++) {
  if (
    await fetch(`${base}/`)
      .then((r) => r.ok)
      .catch(() => false)
  )
    break;
  if (i > 200 || srv.exitCode !== null) {
    console.error("the server didn't start");
    await finish(1);
  }
  await sleep(100);
}
// `--pair` talks to the server over data/admin.sock, which it opens just after the HTTP port.
for (let i = 0; !existsSync(join(data, "admin.sock")); i++) {
  if (i > 200) {
    console.error("the server never opened its admin socket");
    await finish(1);
  }
  await sleep(100);
}
const pairLink = (full) => {
  const out = execFileSync(
    server,
    ["--data-dir", data, "--pair", ...(full ? ["--full"] : [])],
    { env },
  ).toString();
  const link = out.match(/https?:\/\/\S+#pair=\S+/)?.[0];
  if (!link) throw new Error(`no pairing link in: ${out}`);
  // The link names the server's LAN address; this check uses loopback.
  return link.replace(/^https?:\/\/[^/]+/, base);
};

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
    "about:blank",
  ],
  { env, stdio: "ignore" },
);
children.push(chrome);
let list;
for (let i = 0; ; i++) {
  list = await fetch(`http://127.0.0.1:${cdpPort}/json/list`)
    .then((r) => r.json())
    .catch(() => null);
  if (list?.some((t) => t.type === "page")) break;
  if (i > 100 * patience) throw new Error("Chrome didn't start");
  await sleep(100);
}

// ---- the DevTools session (as in scripts/web_ui_smoke.mjs) ----
const ws = new WebSocket(
  list.find((t) => t.type === "page").webSocketDebuggerUrl,
);
await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = j)));
let id = 0;
const pending = new Map();
const send = (method, params = {}) =>
  new Promise((resolve, reject) => {
    const n = ++id;
    pending.set(n, (m) =>
      m.error ? reject(new Error(JSON.stringify(m.error))) : resolve(m.result),
    );
    ws.send(JSON.stringify({ id: n, method, params }));
  });
/** Refusals this check provokes on purpose (the phone-level part). */
const expected = new Set();
ws.onmessage = (e) => {
  const m = JSON.parse(e.data);
  if (m.id && pending.has(m.id)) {
    pending.get(m.id)(m);
    pending.delete(m.id);
  } else if (m.method === "Runtime.exceptionThrown") {
    problems.push(
      `exception: ${m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text}`,
    );
  } else if (
    m.method === "Runtime.consoleAPICalled" &&
    m.params.type === "error"
  ) {
    problems.push(
      `console.error: ${m.params.args.map((a) => a.value ?? a.description).join(" ")}`,
    );
  } else if (
    m.method === "Network.responseReceived" &&
    m.params.response.url.includes("/api/invoke/")
  ) {
    const what = `${m.params.response.status} ${m.params.response.url.split("/api/invoke/")[1]}`;
    if (m.params.response.status >= 400 && !expected.has(what))
      problems.push(what);
  }
};
const js = async (expr) => {
  const r = await send("Runtime.evaluate", {
    expression: expr,
    awaitPromise: true,
    returnByValue: true,
  });
  if (r.exceptionDetails)
    throw new Error(
      r.exceptionDetails.exception?.description ?? r.exceptionDetails.text,
    );
  return r.result.value;
};
async function waitFor(what, expr, ms = 20000, soft = false) {
  const end = Date.now() + ms * patience;
  for (;;) {
    const v = await js(expr).catch(() => null);
    if (v) return v;
    if (Date.now() > end) {
      if (soft) return null;
      await failShot(new Error(`timed out waiting for ${what}`));
    }
    await sleep(250);
  }
}
/** Polls `check` (in Node) until it is truthy. */
async function until(what, check, ms = 20000) {
  const end = Date.now() + ms * patience;
  for (;;) {
    const v = await check().catch(() => null);
    if (v) return v;
    if (Date.now() > end)
      await failShot(new Error(`timed out waiting for ${what}`));
    await sleep(250);
  }
}
async function failShot(e) {
  try {
    const shot = await send("Page.captureScreenshot", { format: "png" });
    writeFileSync(
      shotPath.replace(/\.png$/, "-fail.png"),
      Buffer.from(shot.data, "base64"),
    );
    console.log((await js("document.body.innerText")).slice(0, 3000));
  } catch {
    // no page
  }
  console.error(e);
  await finish(1);
}
process.on("unhandledRejection", failShot);
async function mouseAt(expr) {
  const at = await js(
    `(() => { const e = ${expr}; if (!e) return null; e.scrollIntoView({ block: 'nearest' }); const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`,
  );
  if (!at) return false;
  for (const type of ["mouseMoved", "mousePressed", "mouseReleased"])
    await send("Input.dispatchMouseEvent", {
      type,
      x: at[0],
      y: at[1],
      button: "left",
      clickCount: 1,
    });
  return true;
}
const key = async (k, code, vk, text) => {
  await send("Input.dispatchKeyEvent", {
    type: "keyDown",
    key: k,
    code,
    windowsVirtualKeyCode: vk,
    text,
  });
  await send("Input.dispatchKeyEvent", {
    type: "keyUp",
    key: k,
    code,
    windowsVirtualKeyCode: vk,
  });
};
const escape = () => key("Escape", "Escape", 27);
const byLabel = (prefix) =>
  `[...document.querySelectorAll('button')].find(b => b.offsetParent && (b.getAttribute('aria-label')||'').startsWith(${JSON.stringify(prefix)}))`;
const menuItem = (text) =>
  `[...document.querySelectorAll('[role=menuitem],[role=menuitemcheckbox]')].find(e => e.innerText.trim().split('\\n')[0] === ${JSON.stringify(text)})`;
/** A command over the same transport the page uses (token from this browser's pairing). */
const invoke = (command, args = {}) =>
  js(
    `fetch('/api/invoke/${command}', { method: 'POST', headers: { Authorization: 'Bearer ' + localStorage.getItem('armada.token'), 'Content-Type': 'application/json' }, body: ${JSON.stringify(JSON.stringify(args))} }).then(async r => ({ status: r.status, body: await r.json().catch(() => null) }))`,
  );
const agentState = (agentId) =>
  invoke("get_state").then((r) => r.body.agents.find((a) => a.id === agentId));

/** The first-run tour shows up on its own (also after the first agent starts): close it. */
async function skipTour() {
  if (await js("document.body.innerText.includes('Quick tour')")) {
    await mouseAt(
      "[...document.querySelectorAll('button')].find(b => b.innerText.trim().startsWith('Skip tour'))",
    );
    await waitFor(
      "the tour to close",
      "!document.body.innerText.includes('Quick tour')",
    );
  }
}
async function open(link) {
  await send("Page.navigate", { url: link });
  // A fresh server starts with setup (onboarding): skip it.
  await waitFor(
    "the desktop UI or setup",
    "location.pathname === '/desktop/' && /New agent|Skip setup/.test(document.body.innerText)",
  );
  if (await js("document.body.innerText.includes('Skip setup')")) {
    await js(
      "[...document.querySelectorAll('button')].find(b => b.innerText.trim().startsWith('Skip setup')).click()",
    );
  }
  await waitFor(
    "the desktop UI",
    "location.pathname === '/desktop/' && document.body.innerText.includes('New agent')",
  );
  await skipTour();
}
async function openAgent(agentId, title) {
  await skipTour();
  await js(
    `(() => { const e = [...document.querySelectorAll('aside *, nav *')].find(e => e.children.length === 0 && e.textContent.trim() === ${JSON.stringify(title)}); if (!e) return false; e.click(); return true; })()`,
  );
  await waitFor(
    `agent ${title}`,
    `!!document.querySelector('textarea') && document.body.innerText.includes(${JSON.stringify(title)})`,
  );
}
async function allowPermissions(agentId) {
  // The mock asks before each `ls`; answer from the card when it shows.
  for (let i = 0; i < 3; i++) {
    const a = await agentState(agentId);
    if (!a?.pendingPermissions) return;
    await mouseAt(
      "[...document.querySelectorAll('button')].find(b => b.offsetParent && b.innerText.trim().startsWith('Allow'))",
    );
    await sleep(500);
  }
}

await send("Runtime.enable");
await send("Page.enable");
// The first-run tour opens a moment after load (later on a slow machine): mark it seen so it
// never covers the flow.
await send("Page.addScriptToEvaluateOnNewDocument", {
  source: "try { localStorage.setItem('kvistcode.tour.v1', '1') } catch {}",
});
await send("Network.enable");
await send("Emulation.setFocusEmulationEnabled", { enabled: true });
await send("Emulation.setDeviceMetricsOverride", {
  width: 1600,
  height: 1000,
  deviceScaleFactor: 1,
  mobile: false,
});

// ---- a browser paired with full access ----
await open(pairLink(true));
step(
  `paired with full access: ${await js("!!localStorage.getItem('armada.token')")}`,
);
const accounts = (await invoke("get_state")).body.accounts;
const grok = accounts.find((a) => a.provider === "grok");
const req = {
  provider: "grok",
  accountId: grok.id,
  projectPath: project,
  prompt: "",
  worktree: false,
  attachments: [],
  title: "Main agent",
};

// Idempotency: the same key twice is one agent.
const k = "smoke-" + Date.now();
const c1 = await invoke("create_agent", { req, idempotencyKey: k });
const c2 = await invoke("create_agent", { req, idempotencyKey: k });
if (c1.status !== 200 || c1.body.id !== c2.body.id)
  throw new Error(
    `a retried create made two agents: ${JSON.stringify([c1, c2])}`,
  );
const main = c1.body;
step(`create_agent retried with one key: one agent (${main.id.slice(0, 8)})`);
await waitFor(
  "the agent list",
  `document.body.innerText.includes('Main agent')`,
);
await openAgent(main.id, "Main agent");
await waitFor("the mode chip", `!!${byLabel("Permissions: ")}`);

// The composer's mode menu: Run without asking (set_agent_config, full device).
// On a slow runner the menu may still be closing from the last pick, so a click on
// the chip can miss or close it: open it only while it is shut, click the item once
// it is there, and go round again until the chip says so.
const modeIs = (mode) =>
  `(${byLabel("Permissions: ")}?.getAttribute('aria-label')||'').includes(${JSON.stringify(mode)})`;
async function pickMode(mode, what) {
  await retry(
    async () => {
      if (!(await js(`!!${menuItem(mode)}`))) {
        await mouseAt(byLabel("Permissions: "));
        await retry(
          async () => {},
          () => js(`!!${menuItem(mode)}`),
          { tries: 1, ms: 3000, what: "the mode menu" },
        );
      }
      await mouseAt(menuItem(mode));
    },
    () => js(modeIs(mode)),
    { tries: 4, ms: 3000, what },
  );
  await waitFor(what, modeIs(mode));
}
await pickMode("Run without asking", "the mode to change");
step(
  `mode menu: ${await js(`${byLabel("Permissions: ")}.getAttribute('aria-label')`)}`,
);
await pickMode("Ask first", "the mode to change back");

// A first prompt, so the agent is busy (the mock waits for a permission answer) and has a session.
await js("document.querySelector('textarea').focus()");
await send("Input.insertText", { text: "Look around" });
await key("Enter", "Enter", 13, "\r");
await until(
  "the agent to ask",
  async () => (await agentState(main.id))?.pendingPermissions > 0,
  30000,
);

// A side question (/btw) from the composer.
await js("document.querySelector('textarea').focus()");
await send("Input.insertText", { text: "/btw what is this project?" });
await key("Enter", "Enter", 13, "\r");
await sleep(1500);
step(
  `side question: ${(await js("document.body.innerText")).includes("what is this project?") ? "shown" : "sent (no dock text)"}`,
);

// Helpers: start one in parallel with the busy agent (spawn_helper).
const h = await invoke("spawn_helper", {
  parentId: main.id,
  prompt: "Help with the README",
  attachments: [],
  idempotencyKey: "h-" + k,
});
if (h.status !== 200) throw new Error(`spawn_helper: ${JSON.stringify(h)}`);
step(`helper started: ${h.body.title}`);
// Tiled beside the main agent by itself (the helpers panel).
await waitFor(
  "the helper beside its main agent",
  `[...document.querySelectorAll('header, h1, h2, [class*=header]')].some(e => e.innerText.includes('Help with the README'))`,
  20000,
);
const sync = await invoke("sync_helper", { helperId: h.body.id });
step(`sync_helper: ${sync.status}`);

// Remembered defaults, budget, auto-review over the same transport.
const sd = await invoke("set_config_defaults", {
  key: "claude",
  values: { model: "sonnet" },
});
const cd = await invoke("config_defaults");
step(
  `set/config_defaults: ${sd.status}/${cd.status} ${JSON.stringify(cd.body)}`,
);
const clr = await invoke("clear_config_defaults", { key: "claude" });
step(`clear_config_defaults: ${clr.status}`);
const bs = await invoke("budget_status");
step(`budget_status: ${bs.status} day ${bs.body?.day}`);
const br = await invoke("budget_resolve", {
  agentId: main.id,
  choice: { action: "stop" },
});
step(`budget_resolve (nothing held): ${br.status}`);
const ar = await invoke("set_agent_auto_review", {
  agentId: main.id,
  config: {
    enabled: true,
    provider: null,
    accountId: null,
    customAgentId: null,
    model: null,
    autoFixCritical: false,
  },
});
step(
  `set_agent_auto_review: ${ar.status} enabled=${ar.body?.autoReview?.enabled}`,
);
await invoke("set_agent_auto_review", { agentId: main.id, config: null });
const ack = await invoke("acknowledge_agent", { agentId: main.id });
const clr2 = await invoke("cancel_limit_resume", { agentId: main.id });
step(`acknowledge_agent / cancel_limit_resume: ${ack.status}/${clr2.status}`);
const fork = await invoke("fork_agent", {
  agentId: main.id,
  checkpointId: null,
  req: { title: "Forked agent" },
  idempotencyKey: "f-" + k,
});
step(
  `fork_agent: ${fork.status} ${fork.body?.title ?? JSON.stringify(fork.body)}`,
);

// The helpers panel (the main agent tiled with its helper): the screenshot.
await openAgent(main.id, "Main agent");
await allowPermissions(main.id);
await allowPermissions(h.body.id);
await sleep(1500);
const answered = await waitFor(
  "the side answer",
  "!document.body.innerText.includes('Thinking (read-only)')",
  30000,
  true,
);
step(`side answer in: ${!!answered}`);
// The dock must still show the question, with an answer rather than an error.
const dock = await js(
  "(() => { const b = [...document.querySelectorAll('span')].find(s => s.textContent.trim() === '/btw'); const e = b?.parentElement?.parentElement; return e ? e.innerText : ''; })()",
);
step(`side answer: ${JSON.stringify(dock.slice(0, 120))}`);
if (!answered) problems.push("the side answer never came in");
else if (!dock.includes("what is this project?"))
  problems.push("the side question isn't shown in its dock");
else if (/Couldn't answer|Thinking \(read-only\)/.test(dock))
  problems.push(`the side question wasn't answered: ${dock}`);
await skipTour();
const panes = await js(
  "[...document.querySelectorAll('textarea')].filter(t => t.offsetParent).length",
);
step(`helpers panel: ${panes} panes side by side`);
if (panes < 2) problems.push("the helper isn't tiled beside its main agent");
mkdirSync(join(root, "target"), { recursive: true });
const shot = await send("Page.captureScreenshot", { format: "png" });
writeFileSync(shotPath, Buffer.from(shot.data, "base64"));
step(`screenshot: ${shotPath}`);
await escape();

// ---- the same browser paired again with phone access ----
await js("localStorage.clear()");
await open(pairLink(false));
step(`paired with phone access`);
await openAgent(main.id, "Main agent");
// Phone level may pick any mode: back to Ask first over the API, then Run without asking from
// the menu (neither greyed out nor a re-pair note).
const okAsk = await invoke("set_agent_config", {
  agentId: main.id,
  optionId: "mode",
  value: "ask",
});
step(`phone level: set_agent_config ask → ${okAsk.status}`);
await waitFor(
  "the mode to change to Ask first",
  `!(${byLabel("Permissions: ")}?.getAttribute('aria-label')||'').includes('Run without asking')`,
);
await mouseAt(byLabel("Permissions: "));
await waitFor("the mode menu", `!!${menuItem("Run without asking")}`);
const greyed = await js(
  `${menuItem("Run without asking")}.getAttribute('data-disabled') !== null`,
);
const note = await js(
  "document.querySelector('[role=menu]')?.innerText.includes('--pair --full')",
);
step(
  `phone level: Run without asking greyed out ${greyed}, re-pair note ${note}`,
);
await mouseAt(menuItem("Run without asking"));
const picked = !!(await waitFor(
  "the mode to change to Run without asking",
  `(${byLabel("Permissions: ")}?.getAttribute('aria-label')||'').includes('Run without asking')`,
  20000,
  true,
));
step(`phone level: picked Run without asking from the menu: ${picked}`);
if (greyed || note || !picked || okAsk.status !== 200)
  problems.push("phone level can't pick every mode");

console.log(
  problems.length
    ? `problems:\n  ${[...new Set(problems)].join("\n  ")}`
    : "no page errors",
);
ws.close();
await finish(problems.length ? 1 : 0);
