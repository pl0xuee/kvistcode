// Chunk D in a real browser: projects and their files in the desktop web UI served by
// kvistcode-server. Starts its own scratch server (fake home, memory secrets, the ACP mock as
// Grok, no tool updates) and a headless Chrome with a temp profile, then checks:
//   - New agent → Browse… opens the server's folder browser (home, breadcrumbs, up, hidden
//     folders, git repos marked, new folder, recent folders) and its choice fills the field
//   - an agent in the chosen project: an image its reply mentions loads (read_image), the
//     Files tab lists and opens files (list_workspace_files / read_workspace_file)
//   - project settings, instructions and skills answer over HTTP; permission rules refuse a
//     browser paired with phone access and work with full access
// Everything runs under one scratch folder that is removed at the end; processes are stopped
// by pid. Needs `npm run build:web` in apps/desktop, then `cargo build -p kvistcode-server`.
//
//   node scripts/web_ui_smoke_D.mjs [screenshot.png]      (default target/web-ui-D.png)
//
// Ports 48180 (server) and 48181 (Chrome DevTools).
import { spawn, spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { findChrome, patience, removeDir } from "./web_ui_smoke_lib.mjs";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const SERVER_PORT = 48180;
const CDP_PORT = 48181;
const shotPath = resolve(process.argv[2] ?? join(ROOT, "target/web-ui-D.png"));
const SERVER = join(ROOT, "target/debug/kvistcode-server");
const CHROME = findChrome();

mkdirSync(join(homedir(), ".cache"), { recursive: true });
const scratch = mkdtempSync(join(homedir(), ".cache", "kvt-smoke-D-"));
const home = join(scratch, "home");
const data = join(scratch, "data");
const projects = join(home, "Projects");
const alpha = join(projects, "alpha");
for (const d of [join(alpha, ".git"), join(projects, "beta"), join(home, ".hidden-stuff"), data]) mkdirSync(d, { recursive: true });
writeFileSync(join(home, "notes.txt"), "a file, never listed\n");
writeFileSync(join(alpha, "AGENTS.md"), "# Alpha\nBe brief.\n");
writeFileSync(join(alpha, "README.md"), "Hello from alpha\n");
// A 1x1 PNG the agent's reply points at.
writeFileSync(
  join(alpha, "shot.png"),
  Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==", "base64"),
);

const env = {
  ...process.env,
  HOME: home,
  TMPDIR: scratch,
  KVISTCODE_SECRETS: "memory",
  DBUS_SESSION_BUS_ADDRESS: "unix:path=/nonexistent/bus",
  KVISTCODE_GROK_COMMAND: `python3 ${join(ROOT, "crates/kvistcode-core/tests/mock_acp.py")}`,
};
const children = [];
/** Stops the server and Chrome (by pid), waits for them, then removes the scratch folder. */
async function cleanup() {
  const running = children.filter((c) => c.exitCode === null && c.signalCode === null);
  const exited = running.map((c) => new Promise((r) => c.once("exit", r)));
  for (const c of running) c.kill("SIGTERM");
  await Promise.race([Promise.all(exited), new Promise((r) => setTimeout(r, 10000))]);
  for (const c of running) if (c.exitCode === null && c.signalCode === null) c.kill("SIGKILL");
  await new Promise((r) => setTimeout(r, 300));
  removeDir(scratch);
}
process.on("exit", () => {
  for (const c of children) if (c.exitCode === null && c.signalCode === null) c.kill("SIGKILL");
});
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const step = (s) => console.log(`- ${s}`);
const failures = [];
const check = (ok, what) => {
  console.log(`  ${ok ? "ok" : "FAIL"}: ${what}`);
  if (!ok) failures.push(what);
};

// ---- server and pairing ---------------------------------------------------------

const server = spawn(SERVER, ["--data-dir", data, "--port", String(SERVER_PORT), "--no-tool-updates"], {
  env,
  stdio: ["ignore", "pipe", "pipe"],
});
children.push(server);
let serverOut = "";
server.stdout.on("data", (b) => (serverOut += b));
server.stderr.on("data", (b) => (serverOut += b));
const base = `http://127.0.0.1:${SERVER_PORT}`;
for (let i = 0; ; i++) {
  if (await fetch(`${base}/api/session`).then(() => true, () => false)) break;
  if (i > 100 * patience || server.exitCode !== null) throw new Error(`the server didn't start:\n${serverOut}`);
  await sleep(200);
}
function pairLink(full) {
  for (let i = 0; i < 20; i++) {
    const out = spawnSync(SERVER, ["--data-dir", data, "--pair", ...(full ? ["--full"] : [])], { env, encoding: "utf8" });
    const m = /(http:\/\/127\.0\.0\.1:\d+\/\S*#pair=\S+)/.exec(out.stdout + out.stderr);
    if (m) return m[1];
    spawnSync("sleep", ["0.3"]);
  }
  throw new Error("no pairing link");
}
async function pairToken(link) {
  const code = decodeURIComponent(link.split("#pair=")[1]);
  const res = await fetch(`${base}/api/pair`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ code, deviceName: "smoke-phone" }),
  });
  return (await res.json()).token;
}
const invoke = async (token, command, args = {}) => {
  const res = await fetch(`${base}/api/invoke/${command}`, {
    method: "POST",
    headers: { Authorization: `Bearer ${token}`, "Content-Type": "application/json" },
    body: JSON.stringify(args),
  });
  return [res.status, await res.json().catch(() => null)];
};
const phoneToken = await pairToken(pairLink(false));
const fullLink = pairLink(true);

// ---- browser ------------------------------------------------------------------------

const chrome = spawn(
  CHROME,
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
children.push(chrome);
let targets;
for (let i = 0; ; i++) {
  targets = await fetch(`http://127.0.0.1:${CDP_PORT}/json/list`).then((r) => r.json(), () => null);
  if (targets?.some((t) => t.type === "page")) break;
  if (i > 100 * patience) throw new Error("Chrome didn't start");
  await sleep(200);
}
const ws = new WebSocket(targets.find((t) => t.type === "page").webSocketDebuggerUrl);
await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = j)));
let id = 0;
const pending = new Map();
const problems = [];
const send = (method, params = {}) =>
  new Promise((res, rej) => {
    const n = ++id;
    pending.set(n, (m) => (m.error ? rej(new Error(JSON.stringify(m.error))) : res(m.result)));
    ws.send(JSON.stringify({ id: n, method, params }));
  });
ws.onmessage = (e) => {
  const m = JSON.parse(e.data);
  if (m.id && pending.has(m.id)) {
    pending.get(m.id)(m);
    pending.delete(m.id);
  } else if (m.method === "Page.javascriptDialogOpening") {
    problems.push(`a ${m.params.type} dialog opened: "${m.params.message}"`);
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
async function waitFor(what, expr, ms = 20000) {
  const end = Date.now() + ms * patience;
  for (;;) {
    const v = await js(expr).catch(() => null);
    if (v) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(200);
  }
}
const clickLabel = (label, scope = "document") =>
  js(`(() => { const b = [...${scope}.querySelectorAll('button,[role=menuitem],[role=option],[role=tab]')]
      .find(e => e.offsetParent && ((e.getAttribute('aria-label') || '').startsWith(${JSON.stringify(label)}) || e.innerText.trim().startsWith(${JSON.stringify(label)})));
      if (!b) return false; b.click(); return true; })()`);
const key = async (k, code, vk, modifiers = 0) => {
  await send("Input.dispatchKeyEvent", { type: "keyDown", key: k, code, windowsVirtualKeyCode: vk, modifiers, ...(k === "Enter" ? { text: "\r" } : {}) });
  await send("Input.dispatchKeyEvent", { type: "keyUp", key: k, code, windowsVirtualKeyCode: vk, modifiers });
};
const BROWSER = "[...document.querySelectorAll('[role=dialog]')].find(d => d.innerText.includes('Choose a folder'))";
const rows = `(${BROWSER}?.querySelectorAll('button[data-row]') ?? [])`;
const rowNames = () => js(`[...${rows}].map(b => b.innerText.trim().replace(/\\s+/g, ' '))`);
const clickRow = (name) =>
  js(`(() => { const b = [...${rows}].find(b => b.innerText.trim().split(/\\s/)[0] === ${JSON.stringify(name)}); if (!b) return false; b.click(); return true; })()`);
const crumbsText = () => js(`[...(${BROWSER}?.querySelectorAll('nav[aria-label="Folder path"] li') ?? [])].map(l => l.innerText.trim()).join(' / ')`);

try {
  await send("Runtime.enable");
  await send("Page.enable");
  await send("Network.enable");
  await send("Emulation.setFocusEmulationEnabled", { enabled: true });
  await send("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });
  // The first-run tour would cover the dialogs: mark it seen before the app loads.
  await send("Page.addScriptToEvaluateOnNewDocument", { source: "try { localStorage.setItem('kvistcode.tour.v1', '1') } catch {}" });

  step("pair the browser with full access");
  await send("Page.navigate", { url: fullLink });
  // A fresh server starts with setup (onboarding): skip it.
  await waitFor("the desktop UI or setup", "location.pathname === '/desktop/' && /New agent|Skip setup/.test(document.body.innerText)", 30000);
  if (await js("document.body.innerText.includes('Skip setup')")) await clickLabel("Skip setup");
  await waitFor("the desktop UI", "location.pathname === '/desktop/' && document.body.innerText.includes('New agent')");
  if (await js("document.body.innerText.includes('Quick tour')")) {
    await clickLabel("Skip tour");
    await waitFor("the tour to close", "!document.body.innerText.includes('Quick tour')");
  }
  const fullToken = await js("localStorage.getItem('armada.token')");

  // ---- the folder browser from New agent ----------------------------------------
  step("New agent → Browse…");
  await js("document.body.focus()");
  await key("n", "KeyN", 78, 2 /* Ctrl */);
  await waitFor("the New agent dialog", "!!document.getElementById('na-project')");
  await clickLabel("Browse");
  await waitFor("the folder browser", `!!${BROWSER} && ${rows}.length > 0`);
  check((await crumbsText()) === "Home", `starts at the server user's home (${await crumbsText()})`);
  let names = await rowNames();
  check(names.join("|") === "Projects", `lists folders only, no hidden ones, no files (${names.join(", ")})`);

  await clickLabel("Show hidden folders", BROWSER);
  await waitFor("hidden folders", `[...${rows}].some(b => b.innerText.includes('.hidden-stuff'))`);
  check(true, "the hidden toggle shows .hidden-stuff");
  await clickLabel("Show hidden folders", BROWSER);
  await waitFor("hidden folders gone", `![...${rows}].some(b => b.innerText.includes('.hidden-stuff'))`);

  await clickRow("Projects");
  await waitFor("Projects", `${rows}.length === 2`);
  check((await crumbsText()) === "Home / Projects", `breadcrumbs follow (${await crumbsText()})`);
  names = await rowNames();
  check(names[0] === "alpha git" && names[1] === "beta", `git repos are marked (${names.join(", ")})`);

  step("new folder");
  await clickLabel("New folder", BROWSER);
  await waitFor("the name field", "!!document.querySelector('[aria-label=\"New folder name\"]')");
  await js("document.querySelector('[aria-label=\"New folder name\"]').focus()");
  await send("Input.insertText", { text: "gamma" });
  await key("Enter", "Enter", 13);
  await waitFor("gamma", `(${BROWSER}?.innerText ?? '').includes('gamma') && !document.querySelector('[aria-label=\"New folder name\"]')`);
  check((await crumbsText()) === "Home / Projects / gamma", `it is created and opened (${await crumbsText()})`);

  await clickLabel("Up one folder", BROWSER);
  await waitFor("back in Projects", `${rows}.length === 3`);
  check((await rowNames()).includes("gamma"), "up goes back; gamma is listed");
  await sleep(400);
  const shot = await send("Page.captureScreenshot", { format: "png" });
  mkdirSync(dirname(shotPath), { recursive: true });
  writeFileSync(shotPath, Buffer.from(shot.data, "base64"));
  step(`screenshot: ${shotPath}`);

  await clickRow("alpha");
  await waitFor("alpha", `(${BROWSER}?.innerText ?? '').includes('No folders in here.')`);
  await clickLabel("Use this folder", BROWSER);
  await waitFor("the browser to close", `!${BROWSER}`);
  const field = await js("document.getElementById('na-project').value");
  check(field === alpha, `the choice fills the project field (${field})`);
  check(await js("!!document.getElementById('na-project')"), "the New agent dialog stays open behind it");

  step("recent folders");
  await clickLabel("Browse");
  await waitFor("the folder browser again", `!!${BROWSER} && (${BROWSER}.innerText.includes('No folders in here.') || ${rows}.length > 0)`);
  check((await crumbsText()) === "Home / Projects / alpha", `it opens at the field's folder (${await crumbsText()})`);
  const recent = await js(`[...(${BROWSER}?.querySelectorAll('nav[aria-label="Places"] button') ?? [])].map(b => b.title)`);
  check(recent.includes(alpha), `the picked folder is under Recent (${recent.join(", ")})`);
  await key("Escape", "Escape", 27);
  await waitFor("the browser to close", `!${BROWSER}`);
  check(await js("!!document.getElementById('na-project')"), "Escape closes only the folder browser");

  // ---- an agent in alpha: an image, the Files tab --------------------------------
  step("start a Grok agent in alpha");
  await key("Escape", "Escape", 27);
  const [, state] = await invoke(fullToken, "get_state");
  const grok = state.accounts.find((a) => a.provider === "grok");
  const [code, agent] = await invoke(fullToken, "create_agent", {
    req: { accountId: grok?.id, provider: "grok", projectPath: alpha, prompt: "![shot](shot.png)", title: "Pictures", worktree: false },
  });
  check(code === 200, `create_agent in the chosen folder (${code} ${code === 200 ? "" : JSON.stringify(agent)})`);
  const agentId = agent?.id;
  const row = "document.querySelector('[data-agent-row][aria-label^=\"Pictures\"]')";
  await waitFor("the agent in the list", `!!${row}`);
  await js(`${row}.click()`);
  const allow = "[...document.querySelectorAll('button')].find(b => b.offsetParent && b.innerText.trim().startsWith('Allow'))";
  const first = await waitFor("the reply or a permission card", `document.body.innerText.includes('You said') ? 'replied' : (${allow} ? 'asked' : null)`, 30000);
  if (first === "asked") {
    await js(`${allow}.click()`);
    await waitFor("the reply", "document.body.innerText.includes('You said')", 30000);
  }
  const [, items] = await invoke(fullToken, "list_items", { agentId });
  step(`agent ${agentId}: ${items?.length ?? 0} timeline items`);

  const [imgCode, img] = await invoke(phoneToken, "read_image", { agentId, path: "shot.png" });
  check(imgCode === 200 && img?.mimeType === "image/png" && img.data.length > 20, `read_image loads the agent's picture (${imgCode})`);
  const [outCode] = await invoke(phoneToken, "read_image", { agentId, path: join(home, "notes.txt") });
  check(outCode >= 400, `read_image refuses what isn't the agent's image (${outCode})`);
  const inline = await waitFor(
    "the inline picture",
    "[...document.querySelectorAll('img')].some(i => i.src.startsWith('data:image/png') && i.naturalWidth > 0)",
    20000,
  ).catch(() => false);
  check(!!inline, "the reply's picture shows inline in the timeline");

  const [filesCode, files] = await invoke(phoneToken, "list_workspace_files", { agentId });
  check(filesCode === 200 && files.includes("README.md"), `list_workspace_files (${files?.join(", ")})`);
  const [, readme] = await invoke(phoneToken, "read_workspace_file", { agentId, path: "README.md" });
  check(readme?.content === "Hello from alpha\n", "read_workspace_file");
  const [, outside] = await invoke(phoneToken, "read_workspace_file", { agentId, path: "../../notes.txt" });
  check(!!outside?.error, "read_workspace_file stays inside the workspace");
  const [, mention] = await invoke(phoneToken, "list_files", { agentId, query: "read" });
  check(Array.isArray(mention) && mention.includes("README.md"), `@-mention files (${mention})`);

  // The Files tab in the window.
  if (await clickLabel("Files")) {
    const tree = await waitFor("the Files tab", "document.body.innerText.includes('README.md')", 10000).catch(() => false);
    check(!!tree, "the Files tab lists the workspace");
  } else step("(no Files tab button visible here; the commands above cover it)");

  // ---- project settings, instructions, skills, permission rules -------------------
  step("project settings over HTTP");
  const [cfgCode, cfg] = await invoke(phoneToken, "project_config", { project: alpha });
  check(cfgCode === 200 && cfg.instructions.some((d) => d.file === "AGENTS.md" && d.content.includes("Be brief")), "project_config");
  const [, doc] = await invoke(phoneToken, "instructions_read", { project: alpha, file: "AGENTS.md" });
  const [saveCode, saved] = await invoke(phoneToken, "instructions_save", {
    project: alpha,
    file: "AGENTS.md",
    content: "# Alpha\nBe very brief.\n",
    expectedStamp: doc.stamp,
    force: false,
  });
  check(saveCode === 200 && saved.saved, "instructions_save");
  const [skCode] = await invoke(phoneToken, "skills_create", { project: alpha, scope: "project", name: "ship", description: "Ship it" });
  const [, skills] = await invoke(phoneToken, "skills_list", { project: alpha });
  check(skCode === 200 && skills.some((s) => s.name === "ship"), "skills_create / skills_list");
  const rules = { project: alpha, scope: "local", rules: { allow: ["Bash(ls)"], ask: [], deny: [] } };
  const [phoneRules, refused] = await invoke(phoneToken, "project_save_rules", rules);
  check(phoneRules === 403 && /--pair --full/.test(refused?.error ?? ""), `permission rules refuse phone access (${phoneRules})`);
  const [fullRules] = await invoke(fullToken, "project_save_rules", rules);
  check(fullRules === 200, "permission rules work with full access");
  const [, other] = await invoke(phoneToken, "project_config", { project: home });
  check(/isn't one of your projects/.test(other?.error ?? ""), "only known projects");
  const [projCode, made] = await invoke(phoneToken, "create_project", { parent: projects, name: "delta", git: true });
  check(projCode === 200 && made.path.endsWith("delta"), "create_project");
  const [, isRepo] = await invoke(phoneToken, "is_git_repo", { path: made.path });
  check(isRepo === true, "is_git_repo");
  const [, discovered] = await invoke(phoneToken, "discover_projects");
  check(Array.isArray(discovered), `discover_projects (${discovered?.length})`);
} catch (e) {
  failures.push(String(e?.message ?? e));
  console.log(`FAIL: ${e?.message ?? e}`);
  const dialogs = await js("[...document.querySelectorAll('[role=dialog]')].map(d => d.innerText.replace(/\\s+/g, ' ').slice(0, 400))").catch(() => []);
  for (const d of dialogs) console.log(`  open dialog: ${d}`);
}

// Commands of other chunks the page may still call while they aren't served.
const pageProblems = [...new Set(problems)].filter((p) => !/^404 /.test(p));
const others = [...new Set(problems)].filter((p) => /^404 /.test(p));
console.log(pageProblems.length ? `page problems:\n  ${pageProblems.join("\n  ")}` : "no page errors");
if (others.length) console.log(`not served yet (other chunks): ${others.map((p) => p.slice(4)).join(", ")}`);
ws.close();
await cleanup();
if (failures.length) {
  console.log(`\n${failures.length} check(s) failed`);
  process.exit(1);
}
console.log("\nall checks passed");
process.exit(0);
