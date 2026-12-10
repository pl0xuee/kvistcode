// Chunk C (GitHub) in a real browser: the desktop web UI served by kvistcode-server, with a
// fake `gh` on the server's PATH (never the real GitHub). Sets everything up itself in a scratch
// folder: a git project with a local "origin", the fake gh, a server on port 48160 (ACP mock as
// Grok, memory secrets, no tool updates, its own HOME), a headless Chrome on 48161 with a temp
// profile, a full pairing for the browser and a phone pairing for refusals. Then:
//   - a phone-level device is refused the sign-in (403, with the re-pair hint)
//   - GitHub dialog: sign in with the device code (code shown, github.com link), git connected
//   - Review: open a pull request (create_pr, base branches), the PR chip appears (pr_status)
//   - the PR chip's Fix CI and review prompts, merge from the chip
//   - the issues list, and starting an agent from an issue
//   - publishing a second project (gh repo create) from the GitHub dialog
// The Review sheet keeps its GitHub actions off until the diff loads; while the server doesn't
// serve get_diff (chunk B), the page gets a stand-in diff through CDP. Nothing else is faked.
// Screenshots: target/web-ui-C.png (issues list), target/web-ui-C-login.png, target/web-ui-C-pr.png.
//
//   npm --prefix apps/desktop run build:web && cargo build -p kvistcode-server
//   node scripts/web_ui_smoke_C.mjs [--keep]
//
// Exits non-zero on a failed step, a 4xx/5xx from /api/invoke the flow didn't expect, or a page error.
import { execFileSync, spawn } from "node:child_process";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const PORT = 48160;
const CDP = 48161;
const keep = process.argv.includes("--keep");
const SERVER = join(ROOT, "target/debug/kvistcode-server");
const CHROME = ["google-chrome-stable", "google-chrome", "chromium", "chromium-browser"].find((c) => {
  try {
    execFileSync("which", [c], { stdio: "ignore" });
    return true;
  } catch {
    return false;
  }
});
if (!existsSync(SERVER)) throw new Error("build target/debug/kvistcode-server first");
if (!CHROME) throw new Error("no Chrome/Chromium found");

const cacheDir = join(homedir(), ".cache");
mkdirSync(cacheDir, { recursive: true });
const scratch = mkdtempSync(join(cacheDir, "kvt-smokeC-"));
const home = join(scratch, "home");
const bin = join(scratch, "bin");
const ghState = join(scratch, "gh");
const project = join(scratch, "hello");
const origin = join(scratch, "origin.git");
// A second project with no git yet, to publish.
const solo = join(scratch, "solo");
for (const d of [home, bin, ghState, project, solo, join(scratch, "data"), join(scratch, "tmp")]) mkdirSync(d, { recursive: true });

const env = {
  ...process.env,
  HOME: home,
  XDG_CONFIG_HOME: join(home, ".config"),
  XDG_DATA_HOME: join(home, ".local/share"),
  TMPDIR: join(scratch, "tmp"),
  PATH: `${bin}:${process.env.PATH}`,
  KVISTCODE_SECRETS: "memory",
  DBUS_SESSION_BUS_ADDRESS: "unix:path=/nonexistent/bus",
  KVISTCODE_GROK_COMMAND: `python3 ${join(ROOT, "crates/kvistcode-core/tests/mock_acp.py")}`,
  FAKE_GH_STATE: ghState,
  GIT_CONFIG_NOSYSTEM: "1",
};
writeFileSync(
  join(home, ".gitconfig"),
  "[user]\n\tname = Smoke\n\temail = smoke@example.invalid\n[init]\n\tdefaultBranch = main\n",
);

// ---- the fake gh ------------------------------------------------------------------
const SHA = "3f2a9c1d5e7b4a6c8d0e1f2a3b4c5d6e7f8a9b0c";
const pr = (state, draft) =>
  JSON.stringify({
    number: 7,
    url: "https://github.com/octo/hello/pull/7",
    state,
    isDraft: draft,
    title: "Say hello",
    reviewDecision: "CHANGES_REQUESTED",
    mergeable: "MERGEABLE",
    mergeStateStatus: "CLEAN",
    baseRefName: "main",
    headRefOid: SHA,
    headRefName: "BRANCH",
    statusCheckRollup: [
      {
        __typename: "CheckRun",
        name: "tests",
        status: "COMPLETED",
        conclusion: "FAILURE",
        workflowName: "CI",
        detailsUrl: "https://github.com/octo/hello/actions/runs/123/job/456",
      },
      { __typename: "CheckRun", name: "lint", status: "COMPLETED", conclusion: "SUCCESS", workflowName: "CI" },
    ],
  });
writeFileSync(join(ghState, "pr-open.json"), pr("OPEN", false));
writeFileSync(join(ghState, "pr-merged.json"), pr("MERGED", false));
const issue = (number, title, labels, login) => ({
  number,
  title,
  url: `https://github.com/octo/hello/issues/${number}`,
  updatedAt: "2026-12-01T10:00:00Z",
  author: { login },
  labels: labels.map(([name, color]) => ({ name, color })),
});
const issues = [
  issue(42, "Login crashes on an empty password", [["bug", "d73a4a"]], "maria"),
  issue(41, "Dark mode for the settings page", [["enhancement", "a2eeef"]], "jon"),
  issue(37, "Typo in the README", [["docs", "0075ca"], ["good first issue", "7057ff"]], "sam"),
];
writeFileSync(join(ghState, "issues.json"), JSON.stringify(issues));
writeFileSync(
  join(ghState, "issue-42.json"),
  JSON.stringify({ ...issues[0], body: "Steps: open the app, leave the password empty, press Sign in.", state: "OPEN" }),
);
writeFileSync(
  join(ghState, "comments.json"),
  JSON.stringify([
    [{ path: "README.md", line: 1, body: "Please say hello to the world, not just hello.", user: { login: "maria" }, author_association: "OWNER" }],
  ]),
);
writeFileSync(join(ghState, "reviews.json"), JSON.stringify([[{ state: "CHANGES_REQUESTED", body: "Almost there.", user: { login: "maria" }, author_association: "OWNER" }]]));
writeFileSync(
  join(bin, "gh"),
  `#!/bin/sh
# A fake GitHub CLI for scripts/web_ui_smoke_C.mjs. Never talks to GitHub.
S="$FAKE_GH_STATE"
echo "$*" >> "$S/calls.log"
case "$1 $2" in
"auth status") [ -f "$S/logged-in" ] && { echo "Logged in to github.com account octocat" >&2; exit 0; }
  echo "You are not logged into any GitHub hosts." >&2; exit 1;;
"auth login")
  [ "$GH_PROMPT_DISABLED" = 1 ] || { echo "would prompt" >&2; exit 2; }
  echo "! First copy your one-time code: AB12-CD34" >&2
  echo "Open this URL to continue in your web browser: https://github.com/login/device" >&2
  i=0; while [ ! -f "$S/code-entered" ] && [ $i -lt 1200 ]; do sleep 0.1; i=$((i+1)); done
  [ -f "$S/code-entered" ] || { echo "the code expired" >&2; exit 1; }
  touch "$S/logged-in"; echo "✓ Authentication complete." >&2; echo "✓ Logged in as octocat" >&2; exit 0;;
"auth setup-git") git config --global credential.https://github.com.helper '!gh auth git-credential'; exit 0;;
"api user") echo octocat; exit 0;;
"issue list") cat "$S/issues.json"; exit 0;;
"issue view") cat "$S/issue-$3.json"; exit 0;;
"pr list") exit 0;;
"repo create")
  git init -q --bare "$S/published.git" && git remote add origin "$S/published.git" && git push -q -u origin HEAD >&2 || exit 1
  echo "https://github.com/octocat/$3"; exit 0;;
"pr create") touch "$S/pr-created"; echo "https://github.com/octo/hello/pull/7"; exit 0;;
"pr view")
  [ -f "$S/merged" ] && { sed "s|BRANCH|$3|" "$S/pr-merged.json"; exit 0; }
  [ -f "$S/pr-created" ] && { sed "s|BRANCH|$3|" "$S/pr-open.json"; exit 0; }
  echo "no pull requests found for branch \\"$3\\"" >&2; exit 1;;
"run view") echo "tests	Run cargo test	error: assertion failed: hello == world"; exit 0;;
"api graphql") echo '{"data":{"repository":{"pullRequest":{"reviewThreads":{"nodes":[{"isResolved":false}]}}}}}'; exit 0;;
"api -X") touch "$S/merged"; echo '{"merged":true,"message":"Pull Request successfully merged"}'; exit 0;;
"api repos/{owner}/{repo}/pulls/7/comments") cat "$S/comments.json"; exit 0;;
"api repos/{owner}/{repo}/pulls/7/reviews") cat "$S/reviews.json"; exit 0;;
esac
echo "fake gh: unexpected: $*" >&2
exit 1
`,
);
chmodSync(join(bin, "gh"), 0o755);

// ---- the project: a git repository with a local origin -----------------------------
const git = (cwd, ...args) => execFileSync("git", args, { cwd, env, encoding: "utf8" }).trim();
git(scratch, "init", "-q", "--bare", origin);
git(project, "init", "-q");
writeFileSync(join(project, "README.md"), "# hello\n");
git(project, "add", ".");
git(project, "commit", "-q", "-m", "First commit");
git(project, "remote", "add", "origin", origin);
git(project, "push", "-q", "-u", "origin", "main");

// ---- server and browser -------------------------------------------------------------
const children = [];
function start(cmd, args, name) {
  const child = spawn(cmd, args, { env, stdio: ["ignore", "pipe", "pipe"] });
  let out = "";
  child.stdout.on("data", (d) => (out += d));
  child.stderr.on("data", (d) => (out += d));
  child.on("exit", (code) => {
    if (!stopping) console.log(`${name} exited (${code})\n${out.slice(-2000)}`);
  });
  children.push(child);
  return () => out;
}
let stopping = false;
function cleanup() {
  stopping = true;
  for (const c of children) if (c.exitCode === null) c.kill("SIGTERM"); // by pid, never by pattern
  if (!keep) setTimeout(() => rmSync(scratch, { recursive: true, force: true }), 500);
}
process.on("exit", () => {
  stopping = true;
  for (const c of children) if (c.exitCode === null) c.kill("SIGKILL");
});

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const step = (s) => console.log(`- ${s}`);
let failed = false;
/** Saves what the page shows when a step fails (set once the browser is up). */
let onFailure = async () => {};

async function main() {
  start(SERVER, ["--data-dir", join(scratch, "data"), "--port", String(PORT), "--no-tool-updates"], "server");
  for (let i = 0; ; i++) {
    try {
      await fetch(`http://127.0.0.1:${PORT}/`);
      break;
    } catch {
      if (i > 100) throw new Error("the server didn't start");
      await sleep(200);
    }
  }
  // `--pair` talks to the server over data/admin.sock, which it opens just after the HTTP port.
  for (let i = 0; !existsSync(join(scratch, "data", "admin.sock")); i++) {
    if (i > 100) throw new Error("the server never opened its admin socket");
    await sleep(200);
  }
  const pairLink = (full) => {
    const out = execFileSync(SERVER, ["--data-dir", join(scratch, "data"), "--pair", ...(full ? ["--full"] : [])], {
      env,
      encoding: "utf8",
    });
    const m = out.match(/http:\/\/\S+#pair=([0-9a-f]+)/);
    if (!m) throw new Error(`no pairing link in: ${out}`);
    return m;
  };

  // A phone-level device: the sign-in needs full access, and says how to get it.
  const phoneCode = pairLink(false)[1];
  const phone = await (
    await fetch(`http://127.0.0.1:${PORT}/api/pair`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ code: phoneCode, deviceName: "smoke phone" }),
    })
  ).json();
  const asPhone = (command, args = {}) =>
    fetch(`http://127.0.0.1:${PORT}/api/invoke/${command}`, {
      method: "POST",
      headers: { Authorization: `Bearer ${phone.token}`, "Content-Type": "application/json" },
      body: JSON.stringify(args),
    });
  const refused = await asPhone("github_login");
  const refusedBody = await refused.json();
  if (refused.status !== 403 || !/--pair --full/.test(refusedBody.error)) throw new Error(`phone sign-in: ${refused.status} ${JSON.stringify(refusedBody)}`);
  step(`phone device: github_login refused (403, "${refusedBody.error}")`);
  const listed = await (await fetch(`http://127.0.0.1:${PORT}/api/invoke`, { headers: { Authorization: `Bearer ${phone.token}` } })).json();
  const mine = ["pr_status", "pr_base_branches", "create_pr", "pr_merge", "pr_mark_ready", "pr_fix_ci_prompt", "pr_review_prompt", "github_status", "github_login", "github_setup_git", "github_repo_info", "github_publish", "github_issues", "github_issue_start"];
  const missing = mine.filter((c) => !listed.commands[c]);
  if (missing.length) throw new Error(`not served: ${missing.join(", ")}`);
  step(`all ${mine.length} GitHub commands listed (github_login: ${listed.commands.github_login}, github_setup_git: ${listed.commands.github_setup_git})`);
  const outside = await asPhone("github_issues", { path: scratch });
  if (outside.status !== 403) throw new Error(`phone issues outside a project: ${outside.status}`);
  step("phone device: issues of a folder that isn't a project refused (403)");
  // The Review sheet keeps its GitHub and pull request actions off until the diff loads, and
  // the diff (get_diff) is chunk B's. Until the server serves it, the page gets a stand-in.
  const diffServed = !!listed.commands.get_diff;

  start(
    CHROME,
    [
      "--headless=new",
      `--remote-debugging-port=${CDP}`,
      `--user-data-dir=${join(scratch, "chrome")}`,
      "--password-store=basic",
      "--use-mock-keychain",
      "--no-first-run",
      "--no-default-browser-check",
      "about:blank",
    ],
    "chrome",
  );
  let list;
  for (let i = 0; ; i++) {
    try {
      list = await (await fetch(`http://127.0.0.1:${CDP}/json/list`)).json();
      if (list.some((t) => t.type === "page")) break;
    } catch {
      // not up yet
    }
    if (i > 100) throw new Error("Chrome didn't start");
    await sleep(200);
  }

  // ---- CDP helpers (as in scripts/web_ui_smoke.mjs) ----
  const ws = new WebSocket(list.find((t) => t.type === "page").webSocketDebuggerUrl);
  await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = j)));
  let id = 0;
  const pending = new Map();
  const problems = [];
  const expected = new Set();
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
    } else if (m.method === "Fetch.requestPaused") {
      // The command list the page reads at start (it calls only what's listed), plus get_diff;
      // and get_diff itself, answered with one commit ahead and nothing uncommitted.
      const { requestId, request } = m.params;
      const answer = async () => {
        let body = { files: [], patch: "", ahead: 1, uncommitted: 0, truncated: false, lfs: null };
        if (!request.url.endsWith("/get_diff")) {
          body = await (await fetch(request.url, { headers: request.headers })).json();
          body.commands.get_diff = "phone";
        }
        await send("Fetch.fulfillRequest", {
          requestId,
          responseCode: 200,
          responseHeaders: [{ name: "Content-Type", value: "application/json" }],
          body: Buffer.from(JSON.stringify(body)).toString("base64"),
        });
      };
      answer().catch((e) => problems.push(`stand-in diff: ${e.message}`));
    } else if (m.method === "Network.responseReceived" && m.params.response.url.includes("/api/invoke/") && m.params.response.status >= 400) {
      const name = m.params.response.url.split("/api/invoke/")[1];
      if (!expected.has(name)) problems.push(`${m.params.response.status} ${name}`);
    }
  };
  const js = async (expr) => {
    const r = await send("Runtime.evaluate", { expression: expr, awaitPromise: true, returnByValue: true });
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? r.exceptionDetails.text);
    return r.result.value;
  };
  async function waitFor(what, expr, ms = 20000) {
    const end = Date.now() + ms;
    for (;;) {
      const v = await js(expr).catch(() => null);
      if (v) return v;
      if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
      await sleep(200);
    }
  }
  const visible = (sel, text) =>
    `[...document.querySelectorAll(${JSON.stringify(sel)})].find(e => e.offsetParent !== null && ((e.getAttribute('aria-label') || '').startsWith(${JSON.stringify(text)}) || e.innerText.trim().startsWith(${JSON.stringify(text)})))`;
  const BUTTONS = "button,a,[role=button],[role=menuitem],[role=option]";
  async function mouseAt(expr) {
    const at = await js(
      `(() => { const e = ${expr}; if (!e) return null; e.scrollIntoView({ block: 'center' }); const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; })()`,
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
  // The review sheet's own menu (the agent header behind it has a "More actions" too).
  const SHEET_MORE = ["More actions", "the review sheet's More menu", "[role=dialog] button"];
  // Headless Chrome sometimes drops the first click after a sheet or dialog opens or closes: try twice.
  async function sheetMenu(item) {
    await click(...SHEET_MORE);
    if (!(await waitFor("the menu", `!!${visible(BUTTONS, item)}`, 3000).catch(() => false))) await click(...SHEET_MORE);
    // The menu zooms in: click once its item has stopped moving, and again if the click was lost.
    for (let i = 0; i < 3; i++) {
      await waitFor(`${item} to settle`, `new Promise(r => { const e = ${visible(BUTTONS, item)}; if (!e) return r(false); const a = e.getBoundingClientRect(); requestAnimationFrame(() => requestAnimationFrame(() => { const b = e.getBoundingClientRect(); r(a.x === b.x && a.y === b.y && a.width === b.width); })); })`, 5000);
      await click(item);
      if (await waitFor("the menu to close", `!document.querySelector('[role=menu]')`, 3000).catch(() => false)) return;
      if (!(await js(`!!${visible(BUTTONS, item)}`))) await click(...SHEET_MORE);
    }
    throw new Error(`the "${item}" menu item didn't take the click`);
  }
  const text = () => js("document.body.innerText");
  async function shot(path) {
    const r = await send("Page.captureScreenshot", { format: "png" });
    writeFileSync(path, Buffer.from(r.data, "base64"));
    step(`screenshot: ${path}`);
  }
  onFailure = async () => {
    await shot(join(ROOT, "target/web-ui-C-failed.png"));
    console.log((await text()).slice(0, 3000));
  };
  const invoke = (command, args = {}) =>
    js(
      `fetch('/api/invoke/${command}', { method: 'POST', headers: { Authorization: 'Bearer ' + localStorage.getItem('armada.token'), 'Content-Type': 'application/json' }, body: ${JSON.stringify(JSON.stringify(args))} }).then(r => r.json())`,
    );

  await send("Runtime.enable");
  await send("Page.enable");
  await send("Network.enable");
  if (!diffServed) {
    await send("Fetch.enable", {
      patterns: [
        { urlPattern: "*/api/invoke", requestStage: "Request" },
        { urlPattern: "*/api/invoke/get_diff", requestStage: "Request" },
      ],
    });
    step("get_diff isn't served yet (chunk B): the page gets a stand-in diff with one commit");
  }
  await send("Emulation.setFocusEmulationEnabled", { enabled: true });
  await send("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });

  // The welcome tour would cover the page.
  await send("Page.addScriptToEvaluateOnNewDocument", {
    source: "try { localStorage.setItem('kvistcode.tour.v1', '1') } catch {}",
  });
  const full = pairLink(true)[0];
  step("open the full pairing link");
  await send("Page.navigate", { url: full });
  // A fresh server starts with setup (onboarding): skip it.
  await waitFor("the desktop UI or setup", "location.pathname === '/desktop/' && /New agent|Skip setup/.test(document.body.innerText)");
  if (await js("document.body.innerText.includes('Skip setup')")) await click("Skip setup");
  await waitFor("the desktop UI", "location.pathname === '/desktop/' && document.body.innerText.includes('New agent')");
  if (await js("document.body.innerText.includes('Quick tour')")) {
    await click("Skip tour");
    await waitFor("the tour to close", "!document.body.innerText.includes('Quick tour')");
  }

  // An agent on its own worktree, with a commit to open a pull request for.
  const state = await invoke("get_state");
  const account = state.accounts.find((a) => a.provider === "grok");
  const agent = await invoke("create_agent", {
    req: { provider: "grok", accountId: account.id, projectPath: project, prompt: "", title: "Say hello", worktree: true, model: null, groupId: null },
  });
  if (!agent.id) throw new Error(`create_agent: ${JSON.stringify(agent)}`);
  step(`agent on branch ${agent.branch} in ${agent.cwd}`);
  writeFileSync(join(agent.cwd, "README.md"), "# hello\n\nHello, world.\n");
  git(agent.cwd, "commit", "-q", "-am", "Say hello to the world");

  // Open the agent, then Review.
  await click("Say hello,", "the agent in the sidebar");
  await waitFor("the agent view", `!!${visible(BUTTONS, "Review")}`);
  await click("Review");
  await waitFor("the review sheet", `!!${visible("[role=dialog] button", "More actions")}`);

  // GitHub dialog: sign in with the device code.
  await sheetMenu("GitHub…");
  await waitFor("the GitHub dialog", `!!${visible(BUTTONS, "Sign in to GitHub")}`);
  await click("Sign in to GitHub");
  await waitFor("the one-time code", "document.body.innerText.includes('AB12-CD34')");
  const href = await js(`${visible("a", "Open github.com")}?.href`);
  if (href !== "https://github.com/login/device") throw new Error(`device link: ${href}`);
  const target = await js(`${visible("a", "Open github.com")}?.target`);
  step(`device dialog: code AB12-CD34, link ${href} (target=${target})`);
  await shot(join(ROOT, "target/web-ui-C-login.png"));
  writeFileSync(join(ghState, "code-entered"), "");
  await waitFor("the sign-in to finish", "document.body.innerText.includes('Signed in as octocat')", 30000);
  step(`signed in: "${await js(`[...document.querySelectorAll('[role=dialog] p')].map(p => p.innerText).find(t => t.includes('Signed in as'))`)}"`);
  if (!readFileSync(join(home, ".gitconfig"), "utf8").includes("gh auth git-credential")) throw new Error("git wasn't connected");
  step("git connected (gh auth setup-git ran on the server)");
  await click("Done");
  await waitFor("the GitHub dialog to show the sign-in", "document.body.innerText.includes('Git is connected')");
  step("GitHub dialog: signed in as octocat, git is connected");
  await send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
  await send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
  await waitFor("the GitHub dialog to close", "!document.body.innerText.includes('Git is connected')");

  // Open a pull request. (Let the dialog's close animation finish; the first click can land on it.)
  await sleep(500);
  await sheetMenu("Open pull request…");
  await waitFor("the pull request form", `!!${visible("button", "Create pull request")}`);
  await waitFor("the sign-in toast to go", "!document.body.innerText.includes('Signed in to GitHub as')", 15000).catch(() => {});
  await sleep(500);
  const base = await js("[...document.querySelectorAll('[role=dialog] button, [role=dialog] select')].map(e => e.innerText || e.value).filter(t => /main/.test(t)).join(' | ')");
  step(`pull request form, base: ${base || "(not shown)"}`);
  await shot(join(ROOT, "target/web-ui-C-pr.png"));
  await click("Create pull request");
  await waitFor("the pull request link", "document.body.innerText.includes('pull/7') || document.body.innerText.includes('#7')", 30000);
  if (!readFileSync(join(ghState, "calls.log"), "utf8").includes("pr create")) throw new Error("gh pr create didn't run");
  const pushed = git(origin, "branch", "--list", agent.branch);
  if (!pushed) throw new Error("the branch wasn't pushed");
  step(`pull request created; ${agent.branch} pushed to origin`);

  // The PR chip (pr_status) and its prompts.
  const status = await invoke("pr_status", { agentId: agent.id, force: true });
  if (status.state !== "ok" || status.pr?.number !== 7) throw new Error(`pr_status: ${JSON.stringify(status)}`);
  step(`pr_status: #${status.pr.number} ${status.pr.state}, CI ${status.pr.summary.overall}`);
  // The chip in the agent header (the sidebar row has a smaller one).
  const CHIP = "[...document.querySelectorAll('button[aria-label^=\"Pull request #7\"]')].find(b => b.offsetParent && b.getBoundingClientRect().x > 300)";
  await click("Close review");
  await waitFor("the review sheet to close", `!${visible("button", "Close review")}`);
  await waitFor("the PR chip", `!!${CHIP}`, 30000);
  const chip = await js(`${CHIP}.getAttribute("aria-label")`);
  step(`PR chip: "${chip}"`);
  const fix = await invoke("pr_fix_ci_prompt", { agentId: agent.id });
  if (!fix.text?.includes("assertion failed")) throw new Error(`fix CI prompt: ${JSON.stringify(fix)}`);
  step("Fix CI prompt has the failing log");
  const review = await invoke("pr_review_prompt", { agentId: agent.id, includeOutside: false });
  if (!review.text?.includes("say hello to the world")) throw new Error(`review prompt: ${JSON.stringify(review)}`);
  step("review prompt has the review comment");
  if (!(await mouseAt(CHIP))) throw new Error("no PR chip to click");
  const popover = "[data-radix-popper-content-wrapper] button";
  if (!(await waitFor("the PR chip's popover", `!!${visible(popover, "Fix CI")}`, 2000).catch(() => false))) {
    step("(chip: second click)");
    await mouseAt(CHIP);
  }
  await waitFor("the PR chip's popover", `!!${visible(popover, "Fix CI")}`, 5000).catch(async () => {
    await shot(join(ROOT, "target/web-ui-C-chip.png"));
    console.log(await js("JSON.stringify({ body: document.body.getAttribute('style'), at: (() => { const r = " + CHIP + ".getBoundingClientRect(); const e = document.elementFromPoint(r.x + r.width / 2, r.y + r.height / 2); return e?.outerHTML.slice(0, 200); })() })"));
    throw new Error("the PR chip didn't open");
  });
  const chipMenu = await js(`[...document.querySelectorAll(${JSON.stringify(popover)})].filter(e => e.offsetParent).map(e => e.innerText.trim() || e.getAttribute('aria-label')).filter(Boolean).join(' | ')`);
  step(`PR chip opens: ${chipMenu}`);
  {
    await click("Fix CI", "Fix CI in the PR chip", popover);
    await waitFor("the Fix CI prompt", "[...document.querySelectorAll('textarea')].some(t => t.value.includes('assertion failed'))", 20000);
    step("Fix CI: the editable prompt opened with the failing log");
    await send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
    await send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
    await sleep(400);
  }
  // Merge from the chip: CI is failing, so the dialog asks to "Merge anyway".
  await mouseAt(CHIP);
  if (!(await waitFor("the PR chip's popover", `!!${visible(popover, "Merge…")}`, 2000).catch(() => false))) await mouseAt(CHIP);
  await click("Merge…", "Merge… in the PR chip", popover);
  await click("Merge anyway", "the merge dialog's Merge anyway", "[role=dialog] button");
  await waitFor("the merge to finish", "/Pull request #7 \\w+ into main/.test(document.body.innerText)", 30000);
  if (!existsSync(join(ghState, "merged"))) throw new Error("gh didn't merge");
  const merged = await js("document.body.innerText.match(/Pull request #7 \\w+ into main/)?.[0]");
  step(`merge from the chip: "${merged}"`);

  // Issues: the list, and starting an agent from one.
  await send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
  await send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
  await sleep(300);
  // The project row's buttons fade in on hover or focus: focus it (as Tab would), then click.
  const issuesButton = `document.querySelector('[aria-label="GitHub issues of hello"]')`;
  await js(`${issuesButton}.focus()`);
  await waitFor("the issues button to show", `getComputedStyle(${issuesButton}.parentElement).opacity === '1'`, 5000);
  await click("GitHub issues of", "the issues button in the sidebar");
  await waitFor("the issues list", "document.body.innerText.includes('Login crashes on an empty password')");
  await sleep(600);
  step(`issues: ${await js("[...document.querySelectorAll('[role=dialog] li, [role=dialog] [data-issue]')].length || document.body.innerText.match(/#\\d+/g)?.length")} shown`);
  await shot(join(ROOT, "target/web-ui-C.png"));
  await click("Start an agent on #42");
  await waitFor(
    "the new-agent form with the issue",
    "[...document.querySelectorAll('textarea')].some(t => t.value.includes('Work on GitHub issue #42'))",
  );
  step("starting an agent on #42 opens the new-agent form with the issue's prompt");
  await send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
  await send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
  await waitFor("the new-agent form to close", "![...document.querySelectorAll('textarea')].some(t => t.value.includes('Work on GitHub issue #42'))");

  // Publish: an agent in a git repository with no remote yet.
  writeFileSync(join(solo, "notes.txt"), "solo\n");
  git(solo, "init", "-q");
  git(solo, "add", ".");
  git(solo, "commit", "-q", "-m", "Notes");
  const soloAgent = await invoke("create_agent", {
    req: { provider: "grok", accountId: account.id, projectPath: solo, prompt: "", title: "Ship it", worktree: true, model: null, groupId: null },
  });
  if (!soloAgent.id) throw new Error(`create_agent: ${JSON.stringify(soloAgent)}`);
  await click("Ship it,", "the second agent in the sidebar");
  await waitFor("the agent view", "document.body.innerText.includes('Ship it')");
  await sleep(300);
  await click("Review");
  await waitFor("the review sheet", `!!${visible("[role=dialog] button", "More actions")}`);
  await sheetMenu("GitHub…");
  await waitFor("the publish form", `!!${visible("button", "Create repository")}`);
  await waitFor("the publish button to turn on", `!${visible("button", "Create repository")}.disabled`, 10000);
  await click("Create repository", "Create repository & push");
  await waitFor("the publish to finish", "document.body.innerText.includes('Published to GitHub')", 30000);
  if (!readFileSync(join(ghState, "calls.log"), "utf8").includes("repo create solo")) throw new Error("gh repo create didn't run");
  if (!git(join(ghState, "published.git"), "log", "--oneline", "-1")) throw new Error("nothing was pushed");
  step(`published: ${await js("document.body.innerText.match(/https:\\/\\/github\\.com\\/octocat\\/\\S+/)?.[0]")}, first commit pushed`);

  ws.close();
  const unique = [...new Set(problems)];
  console.log(unique.length ? `problems:\n  ${unique.join("\n  ")}` : "no page errors");
  if (unique.length) failed = true;
}

main()
  .catch(async (e) => {
    failed = true;
    console.error(`FAILED: ${e.message}`);
    await onFailure().catch(() => {});
  })
  .finally(() => {
    cleanup();
    setTimeout(() => process.exit(failed ? 1 : 0), 800);
  });
