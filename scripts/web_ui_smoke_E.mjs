// Chunk E in a real browser: signing in to an account from the desktop web UI served by
// kvistcode-server, with a fake `claude` that prints a sign-in link and waits for a pasted code.
// Starts its own server and headless Chrome on ports 48200-48201, in a temp folder with a temp
// HOME (never the real ~/.claude, keyring or data), and stops both by pid. Needs a server built
// after `npm run build:web` in apps/desktop (`cargo build -p kvistcode-server`).
//
//   node scripts/web_ui_smoke_E.mjs [screenshot.png]   (default target/web-ui-E.png)
//
// Over the Chrome DevTools Protocol with Node 22+'s WebSocket, like scripts/web_ui_smoke.mjs.
import { spawn, spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { findChrome, patience, removeDir } from "./web_ui_smoke_lib.mjs";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const shotPath = resolve(process.argv[2] ?? join(root, "target/web-ui-E.png"));
const SERVER_PORT = 48200;
const CDP_PORT = 48201;
const server = join(root, "target/debug/kvistcode-server");
const chrome = findChrome();

// A short path, as the other scripts: Chrome's lock socket (TMPDIR/.org.chromium.*/SingletonSocket)
// must fit the 107-byte Unix socket limit, which the runner's TMPDIR plus this name overflowed.
mkdirSync(join(homedir(), ".cache"), { recursive: true });
const scratch = mkdtempSync(join(homedir(), ".cache", "kvt-smoke-E-"));
const home = join(scratch, "home");
const bin = join(scratch, "bin");
const data = join(scratch, "data");
for (const d of [home, bin, data]) mkdirSync(d, { recursive: true });

// The fake Claude Code: `auth login` prints a link and takes a code; `auth status` reports it.
writeFileSync(
  join(bin, "claude"),
  `#!/bin/sh
dir="\${CLAUDE_CONFIG_DIR:-$HOME/.claude}"
case "$1 $2" in
  "--version "*) echo "2.1.0 (Claude Code)"; exit 0 ;;
  "auth status")
    if [ -f "$dir/fake-signed-in" ]; then
      echo '{"loggedIn":true,"email":"me@example.com","authMethod":"claude.ai","subscriptionType":"max"}'
    else
      echo '{"loggedIn":false}'; exit 1
    fi ;;
  "auth login")
    echo "Opening browser to sign in…"
    printf 'Browser didn'"'"'t open? Use the url below to sign in:\\n\\n'
    echo "https://claude.ai/oauth/authorize?code=true&client_id=fake-client&response_type=code&state=smoke123"
    echo
    printf "Paste code here if prompted > "
    read code
    if [ "$code" = "good-code#smoke123" ]; then
      mkdir -p "$dir" && touch "$dir/fake-signed-in"
      echo "Login successful."
      exit 0
    fi
    echo "OAuth error: invalid code"; exit 1 ;;
  *) echo "fake claude: $*" >&2; exit 2 ;;
esac
`,
);
chmodSync(join(bin, "claude"), 0o755);

const env = {
  ...process.env,
  HOME: home,
  XDG_CONFIG_HOME: join(home, ".config"),
  XDG_DATA_HOME: join(home, ".local/share"),
  PATH: `${bin}:${process.env.PATH}`,
  KVISTCODE_SECRETS: "memory",
  DBUS_SESSION_BUS_ADDRESS: "unix:path=/nonexistent/bus",
  TMPDIR: scratch,
};

const children = [];
/** Stops the server and Chrome by pid, waits for them, removes the temp folder. */
async function cleanUp() {
  await Promise.all(
    children.map(
      (c) =>
        new Promise((done) => {
          if (c.exitCode !== null || c.signalCode !== null) return done();
          c.once("exit", done);
          try {
            process.kill(c.pid, "SIGTERM");
          } catch {
            return done();
          }
          setTimeout(() => {
            try {
              process.kill(c.pid, "SIGKILL");
            } catch {
              // gone
            }
          }, 5000);
        }),
    ),
  );
  removeDir(scratch);
}
async function finish(code) {
  await cleanUp().catch((e) => console.log(`cleanup: ${e}`));
  process.exit(code);
}
// A failed top-level await exits without the handler below: never leave the server or Chrome running.
process.on("exit", () => {
  for (const c of children) if (c.exitCode === null && c.signalCode === null) c.kill("SIGKILL");
  removeDir(scratch);
});
process.on("unhandledRejection", (e) => {
  console.log(e instanceof Error ? e.stack : e);
  void finish(1);
});

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const step = (s) => console.log(`- ${s}`);
async function until(what, fn, ms = 30000) {
  const end = Date.now() + ms * patience;
  for (;;) {
    const v = await fn().catch(() => null);
    if (v) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(250);
  }
}

const srv = spawn(server, ["--data-dir", data, "--port", String(SERVER_PORT), "--no-tool-updates"], {
  env,
  stdio: ["ignore", "ignore", "pipe"],
});
children.push(srv);
let serverLog = "";
srv.stderr.on("data", (d) => (serverLog += d));
const base = `http://127.0.0.1:${SERVER_PORT}`;
await until("the server", async () => (await fetch(`${base}/desktop/`)).ok);
// `--pair` talks to the server over data/admin.sock, which it opens just after the HTTP port.
await until("the admin socket", async () => existsSync(join(data, "admin.sock")));
step(`server up on ${base} (pid ${srv.pid})`);

function pair(full) {
  const out = spawnSync(server, ["--data-dir", data, "--pair", ...(full ? ["--full"] : [])], { env, encoding: "utf8" });
  const link = /(https?:\/\/\S+#pair=\S+)/.exec(out.stdout)?.[1];
  if (!link) throw new Error(`no pairing link: ${out.stdout}${out.stderr}`);
  return link.replace(/^https?:\/\/[^/]+/, base);
}

async function invoke(token, command, args = {}) {
  const res = await fetch(`${base}/api/invoke/${command}`, {
    method: "POST",
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: JSON.stringify(args),
  });
  return { status: res.status, body: await res.json().catch(() => null) };
}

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
step(`chrome up (pid ${browser.pid})`);

const ws = new WebSocket(list.find((t) => t.type === "page").webSocketDebuggerUrl);
await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = j)));
let id = 0;
const pending = new Map();
const problems = [];
const send = (method, params = {}) =>
  new Promise((ok, fail) => {
    const n = ++id;
    pending.set(n, (m) => (m.error ? fail(new Error(JSON.stringify(m.error))) : ok(m.result)));
    ws.send(JSON.stringify({ id: n, method, params }));
  });
let expectRefusals = false;
ws.onmessage = (e) => {
  const m = JSON.parse(e.data);
  if (m.id && pending.has(m.id)) {
    pending.get(m.id)(m);
    pending.delete(m.id);
  } else if (m.method === "Runtime.exceptionThrown") {
    problems.push(`exception: ${m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text}`);
  } else if (m.method === "Runtime.consoleAPICalled" && m.params.type === "error") {
    problems.push(`console.error: ${m.params.args.map((a) => a.value ?? a.description).join(" ")}`);
  } else if (
    m.method === "Network.responseReceived" &&
    m.params.response.url.includes("/api/invoke/") &&
    m.params.response.status >= 400 &&
    !expectRefusals
  ) {
    problems.push(`${m.params.response.status} ${m.params.response.url.split("/api/invoke/")[1]}`);
  }
};
const js = async (expr) => {
  const r = await send("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
  if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
  return r.result.value;
};
const waitFor = (what, expr, ms = 20000) =>
  until(what, () => js(expr), ms).catch(async (e) => {
    console.log(`page:\n${(await text().catch(() => "")).slice(0, 1500)}`);
    throw e;
  });
const clickLabel = (label) =>
  js(`(() => { const b = [...document.querySelectorAll('button,a,[role=menuitem]')]
      .find(e => e.offsetParent && ((e.getAttribute('aria-label') || '').startsWith(${JSON.stringify(label)}) || e.innerText.trim().startsWith(${JSON.stringify(label)})));
      if (!b) return false; b.click(); return true; })()`);
const text = () => js("document.body.innerText");

await send("Runtime.enable");
await send("Page.enable");
// The first-run tour opens a moment after load (later on a slow machine): mark it seen so it
// never covers the flow.
await send("Page.addScriptToEvaluateOnNewDocument", { source: "try { localStorage.setItem('kvistcode.tour.v1', '1') } catch {}" });
await send("Network.enable");
await send("Emulation.setFocusEmulationEnabled", { enabled: true });
await send("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });

async function openUi(link) {
  await send("Page.navigate", { url: link });
  // A fresh server starts with setup (onboarding): skip it.
  await waitFor("the desktop UI or setup", "location.pathname === '/desktop/' && /New agent|Skip setup/.test(document.body.innerText)", 30000);
  if (await js("document.body.innerText.includes('Skip setup')")) await clickLabel("Skip setup");
  await waitFor("the desktop UI", "location.pathname === '/desktop/' && document.body.innerText.includes('New agent')");
  // The tour opens a moment after the first render.
  await waitFor("the tour", "document.body.innerText.includes('Skip tour')", 4000).catch(() => {});
  if (await js("document.body.innerText.includes('Skip tour')")) {
    await clickLabel("Skip tour");
    await waitFor("the tour to close", "!document.body.innerText.includes('Skip tour')");
  }
}
async function openAccounts() {
  await clickLabel("Accounts");
  // The rail's account menu: its last entry opens the page.
  await waitFor("the accounts menu", "[...document.querySelectorAll('button,[role=menuitem]')].some(e => e.offsetParent && e.innerText.trim() === 'Manage accounts')", 3000)
    .then(() => clickLabel("Manage accounts"))
    .catch(() => {});
}
const token = () => js("localStorage.getItem('armada.token')");

// ---- a browser paired with full access signs in ----
await openUi(pair(true));
const full = await token();
step(`paired with full access`);
for (const name of ["Work", "Home"]) {
  const r = await invoke(full, "create_account", {
    req: { provider: "claude", name, color: "#d97757", authKind: "oauth" },
  });
  if (r.status !== 200) throw new Error(`create_account: ${JSON.stringify(r.body)}`);
}
await openAccounts();
await waitFor("the Work account", "!!document.querySelector('[aria-label=\"Sign in to Work\"]')");
step("Accounts page shows the new accounts signed out");
await clickLabel("Sign in to Work");
await waitFor("the sign-in link", "!!document.querySelector('[data-testid=signin-url]')");
await waitFor("the code box", "!!document.querySelector('#signin-code')");
const shownUrl = await js("document.querySelector('[data-testid=signin-url]').textContent");
step(`sign-in link shown: ${shownUrl}`);
const open = await js(
  "(a => a && { href: a.href, target: a.target, rel: a.rel })([...document.querySelectorAll('a')].find(a => a.innerText.includes('Open sign-in page')))",
);
if (open?.href !== shownUrl || open?.target !== "_blank" || !open?.rel.includes("noopener"))
  problems.push(`the Open button: ${JSON.stringify(open)}`);
else step("Open sign-in page opens the link in a new tab");
await sleep(400);
mkdirSync(dirname(shotPath), { recursive: true });
const shot = await send("Page.captureScreenshot", { format: "png" });
writeFileSync(shotPath, Buffer.from(shot.data, "base64"));
step(`screenshot: ${shotPath}`);

await js("document.querySelector('#signin-code').focus()");
await send("Input.insertText", { text: "good-code#smoke123" });
await clickLabel("Send code");
await waitFor("the result", "document.querySelector('[data-testid=signin-result]')?.innerText ?? null", 30000);
const result = await js("document.querySelector('[data-testid=signin-result]').innerText");
step(`result: ${result}`);
const log = await js("document.querySelector('details pre')?.textContent ?? ''");
if (log.includes("good-code")) problems.push("the sent code shows in the log");
const accounts = (await invoke(full, "get_state")).body.accounts;
const work = accounts.find((a) => a.name === "Work");
if (!work?.status?.loggedIn) problems.push(`Work isn't signed in: ${JSON.stringify(work?.status)}`);
else step(`Work signed in as ${work.status.email} (${work.status.label})`);
await clickLabel("Done");
await waitFor("the dialog to close", "!document.querySelector('[data-testid=signin-result]')");
await waitFor("the row to update", "!document.querySelector('[aria-label=\"Sign in to Work\"]')");
step("Accounts row updated");

// An install's log streams to the page as terminal events (a Cursor update fails at once,
// without the network: Kvistcode doesn't install Cursor's tool).
const streamed = await js(`(async () => {
  const token = localStorage.getItem('armada.token');
  const ctl = new AbortController();
  const res = await fetch('/api/events?ui=desktop', { headers: { Authorization: 'Bearer ' + token }, signal: ctl.signal });
  const reader = res.body.getReader();
  const started = await fetch('/api/invoke/update_tool', {
    method: 'POST',
    headers: { Authorization: 'Bearer ' + token, 'Content-Type': 'application/json' },
    body: JSON.stringify({ provider: 'cursor' }),
  }).then(r => r.json());
  let text = '';
  const end = Date.now() + ${15000 * patience};
  while (Date.now() < end && !text.includes('"terminal_exit"')) {
    const { value, done } = await reader.read();
    if (done) break;
    text += new TextDecoder().decode(value);
  }
  ctl.abort();
  return { id: started, output: text.includes('"terminal_output"') && text.includes(started), exit: text.includes('"terminal_exit"') };
})()`);
if (!String(streamed.id).startsWith("task-") || !streamed.output || !streamed.exit)
  problems.push(`install events: ${JSON.stringify(streamed)}`);
else step(`install log and exit streamed to the page (${streamed.id.slice(0, 13)}…)`);

// ---- a browser paired as a phone is told to pair with full access ----
const phoneLink = pair(false);
await js("localStorage.clear()");
await openUi(phoneLink);
const phone = await token();
expectRefusals = true;
const refused = await invoke(phone, "login_account", { accountId: work.id });
step(`login_account for a phone device: ${refused.status}`);
if (refused.status !== 403) problems.push(`login_account for a phone answered ${refused.status}`);
for (const c of ["signin_status", "task_stop", "update_account_key"]) {
  const r = await invoke(phone, c, {});
  if (r.status !== 403) problems.push(`${c} for a phone answered ${r.status}`);
}
await openAccounts();
await waitFor("the Home account", "!!document.querySelector('[aria-label=\"Sign in to Home\"]')");
await clickLabel("Sign in to Home");
await waitFor("the re-pairing hint", "document.body.innerText.includes('--pair --full')", 8000).catch(() =>
  problems.push("no re-pairing hint for a phone-level browser"),
);
if (await js("!!document.querySelector('[data-testid=signin-url]')")) problems.push("a phone-level browser got a sign-in");
step("phone-level browser: told to pair with `kvistcode-server --pair --full`");

if (serverLog.includes("good-code")) problems.push("the server log has the code");
console.log(problems.length ? `problems:\n  ${[...new Set(problems)].join("\n  ")}` : "no page errors");
ws.close();
await finish(problems.length ? 1 : 0);
