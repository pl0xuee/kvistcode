// The desktop web UI's Review view against a real kvistcode-server, in a real browser, over the
// Chrome DevTools Protocol (no dependencies: Node 22+'s WebSocket). Chunk B2: diffs, reverting
// a file and undoing it, the secrets question, commit, merge, pushing the base branch to a local
// bare remote, checkpoints and a turn's diff, discarding the worktree; and a phone-level device
// that can't write a made-up patch. Starts its own scratch server (the ACP mock as Grok) and
// headless Chrome (scripts/web_ui_smoke_lib.mjs), with a git project whose "origin" is a local
// bare repo, and stops both by pid at the end. Needs `npm run build:web` in apps/desktop, then
// `cargo build -p kvistcode-server`.
//
// node scripts/web_ui_smoke_B2.mjs [server port=48140] [cdp port=48141] [screenshot=target/web-ui-B2.png]
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, unlinkSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { patience, root, startStack } from "./web_ui_smoke_lib.mjs";

const [serverPort = "48140", cdpPort = "48141", shotPath = join(root, "target/web-ui-B2.png")] = process.argv.slice(2);
const stack = await startStack({ name: "B2", serverPort, cdpPort });
const { project } = stack;
const port = stack.cdpPort;
// The project: one commit on main, pushed to a bare "origin" next to it.
{
  const g = (...args) => execFileSync("git", ["-c", "init.defaultBranch=main", ...args], { env: stack.env, stdio: "ignore" });
  g("init", "-q", "--bare", join(project, "..", "remote.git"));
  g("init", "-q", project);
  g("-C", project, "config", "user.name", "Test");
  g("-C", project, "config", "user.email", "test@kvistcode.invalid");
  g("-C", project, "config", "commit.gpgsign", "false");
  writeFileSync(join(project, "a.txt"), "one\ntwo\nthree\n");
  g("-C", project, "add", ".");
  g("-C", project, "commit", "-q", "-m", "first");
  g("-C", project, "remote", "add", "origin", join(project, "..", "remote.git"));
  g("-C", project, "push", "-q", "-u", "origin", "main");
}
const fullLink = stack.pair(true);
const phoneLink = stack.pair(false);
const list = await (await fetch(`http://127.0.0.1:${port}/json/list`)).json();
const ws = new WebSocket(list.find((t) => t.type === "page").webSocketDebuggerUrl);
await new Promise((r, j) => ((ws.onopen = r), (ws.onerror = j)));
let id = 0;
const pending = new Map();
const problems = [];
const failed = new Map(); // requestId -> index in problems
let stepNow = "start"; // which step a problem came from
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
  } else if (m.method === "Network.responseReceived" && m.params.response.url.includes("/api/invoke/") && m.params.response.status >= 400) {
    const at = problems.push(`${m.params.response.status} ${m.params.response.url.split("/api/invoke/")[1]} (in: ${stepNow})`) - 1;
    failed.set(m.params.requestId, at);
  } else if (m.method === "Network.loadingFinished" && failed.has(m.params.requestId)) {
    // Say what the server answered.
    const at = failed.get(m.params.requestId);
    failed.delete(m.params.requestId);
    send("Network.getResponseBody", { requestId: m.params.requestId })
      .then((b) => (problems[at] += `: ${b.body.slice(0, 300)}`))
      .catch(() => {});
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
      // What the page showed instead, for whoever reads the log.
      const text = await js("document.body.innerText.replace(/\\s+/g, ' ').slice(0, 1500)").catch(() => "");
      const shot = await send("Page.captureScreenshot", { format: "png" }).catch(() => null);
      if (shot) writeFileSync(`${shotPath}.failed.png`, Buffer.from(shot.data, "base64"));
      console.log(`page: ${text}\nproblems: ${[...new Set(problems)].join("; ")}`);
      throw new Error(`timed out waiting for ${what}`);
    }
    await sleep(250);
  }
}
async function until(what, check, ms = 20000) {
  const end = Date.now() + ms * patience;
  for (;;) {
    if (check()) return;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(250);
  }
}
const step = (s) => {
  stepNow = s;
  console.log(`- ${s}`);
};
const failures = [];
const expect = (ok, what) => {
  console.log(`  ${ok ? "ok" : "FAIL"}: ${what}`);
  if (!ok) failures.push(what);
};
// A visible, enabled button (or menu item) whose text is `label` or whose aria-label starts
// with it; with `dialog`, only inside the open confirmation dialog.
const findButton = (label, dialog = false) =>
  `[...(${dialog ? "[...document.querySelectorAll('[role=alertdialog],[role=dialog]')].pop() ?? document" : "document"}).querySelectorAll('button,[role=menuitem]')].find(e => e.offsetParent && !e.disabled && ((e.getAttribute('aria-label') || '').startsWith(${JSON.stringify(label)}) || e.innerText.trim() === ${JSON.stringify(label)}))`;
const clickLabel = (label, dialog = false) =>
  js(`(() => { const b = ${findButton(label, dialog)}; if (!b) return false; b.click(); return true; })()`);
async function clickWhenThere(label, ms = 20000) {
  await waitFor(`the "${label}" button`, `!!${findButton(label)}`, ms);
  await clickLabel(label);
}
// Waits for the dialog titled `title` (the newest one), then clicks `label` in it.
async function confirmWith(title, label) {
  await waitFor(
    `the "${title}" dialog`,
    `([...document.querySelectorAll('[role=alertdialog],[role=dialog]')].pop()?.innerText ?? '').includes(${JSON.stringify(title)}) && !!${findButton(label, true)}`,
  );
  await clickLabel(label, true);
}
const git = (dir, ...args) => execFileSync("git", ["-C", dir, ...args], { encoding: "utf8", env: stack.env }).trim();
const page = (expr) => js(expr);
const invoke = (command, args) =>
  page(`fetch('/api/invoke/${command}', { method: 'POST', headers: { Authorization: 'Bearer ' + localStorage.getItem('armada.token'), 'Content-Type': 'application/json' }, body: ${JSON.stringify(JSON.stringify(args))} }).then(async r => ({ status: r.status, body: await r.json().catch(() => null) }))`);

await send("Runtime.enable");
await send("Page.enable");
await send("Network.enable");
await send("Emulation.setFocusEmulationEnabled", { enabled: true });
await send("Emulation.setDeviceMetricsOverride", { width: 1600, height: 1000, deviceScaleFactor: 1, mobile: false });

// The first-run tour opens a moment after load (later on a slow machine): mark it seen first so it
// never covers the flow.
await send("Page.addScriptToEvaluateOnNewDocument", { source: "try { localStorage.setItem('kvistcode.tour.v1', '1') } catch {}" });

step("pair with full access");
await send("Page.navigate", { url: fullLink });
// A fresh server starts with setup (onboarding): skip it.
await waitFor("the desktop UI or setup", "location.pathname === '/desktop/' && /New agent|Skip setup/.test(document.body.innerText)");
if (await js("document.body.innerText.includes('Skip setup')")) await clickLabel("Skip setup");
await waitFor("the desktop UI","location.pathname === '/desktop/' && document.body.innerText.includes('New agent')");
if (await js("document.body.innerText.includes('Quick tour')")) {
  await clickLabel("Skip tour");
  await waitFor("the tour to close", "!document.body.innerText.includes('Quick tour')");
}

step("start an agent in its own worktree (no prompt: it waits)");
const state = await invoke("get_state", {});
const account = state.body.accounts.find((a) => a.provider === "grok");
const created = await invoke("create_agent", {
  req: { provider: "grok", accountId: account.id, projectPath: project, prompt: "", title: "Browser check", worktree: true },
});
if (created.status !== 200) throw new Error(`create_agent: ${JSON.stringify(created.body)}`);
const agent = created.body;
const cwd = agent.cwd;
step(`agent ${agent.id} in ${cwd} on ${agent.branch}`);
writeFileSync(join(cwd, "a.txt"), "one\nTWO, changed in the browser test\nthree\n");
writeFileSync(join(cwd, "hello.ts"), 'export const hello = (name: string) => `Hello, ${name}!`;\n');

step("open the agent and its Review view");
await waitFor("the agent in the list", `[...document.querySelectorAll('aside *')].some(e => e.children.length === 0 && e.textContent.trim() === 'Browser check')`);
await js(`[...document.querySelectorAll('aside *')].find(e => e.children.length === 0 && e.textContent.trim() === 'Browser check').click()`);
await waitFor("the agent header's All changes button", `!!${findButton("All changes")}`);
await clickLabel("All changes");
await waitFor("the diff", "!!document.querySelector('[aria-label=Diff]') && document.querySelector('[aria-label=Diff]').innerText.includes('hello.ts') && document.querySelector('[aria-label=Diff]').innerText.includes('changed in the browser test')");
expect(await js("document.querySelector('[aria-label=\"Changed files\"]').innerText.includes('a.txt')"), "both files listed");
await sleep(800);
const shot = await send("Page.captureScreenshot", { format: "png" });
writeFileSync(shotPath, Buffer.from(shot.data, "base64"));
step(`screenshot: ${shotPath}`);

step("revert hello.ts, then undo it from the toast");
await clickWhenThere("Revert all changes to hello.ts");
await confirmWith("Revert this file?", "Revert file");
await until("hello.ts to go", () => !existsSync(join(cwd, "hello.ts")));
expect(true, "the file was reverted on the server");
await clickWhenThere("Undo");
await until("hello.ts to come back", () => existsSync(join(cwd, "hello.ts")));
expect(readFileSync(join(cwd, "hello.ts"), "utf8").includes("Hello,"), "the undo put it back");

step("commit: the secrets question, then leave .env out");
writeFileSync(join(cwd, ".env"), "TOKEN=not-a-real-one\n");
await clickLabel("Refresh diff");
await waitFor("the .env file in the list", "document.querySelector('[aria-label=\"Changed files\"]').innerText.includes('.env')");
await js("document.querySelector('[aria-label=\"Commit message\"]').focus()");
await send("Input.insertText", { text: "Change a and add hello" });
await clickWhenThere("Commit");
await confirmWith("These files look like secrets", "Exclude them");
await until("the commit", () => git(cwd, "log", "-1", "--format=%s") === "Change a and add hello");
expect(!git(cwd, "show", "--name-only", "--format=", "HEAD").includes(".env"), ".env stayed out of the commit");

step("merge (with its confirmation), then push main to the bare remote");
unlinkSync(join(cwd, ".env"));
await clickLabel("Refresh diff");
await clickWhenThere("Merge");
await confirmWith("Merge into main?", "Merge");
await until("the merge", () => git(project, "log", "--format=%s", "main").includes("Change a and add hello"));
expect(true, "main has the agent's commit");
await clickWhenThere("Push to origin");
await until("the push", () => git(join(project, "..", "remote.git"), "rev-parse", "main") === git(project, "rev-parse", "main"));
expect(true, "the bare remote's main matches");
await clickWhenThere("Close review");

step("a turn's diff and restoring its checkpoint (a turn that ends by itself)");
// Back on the agent (its header), the review gone, and the composer empty and ready: on a slow
// runner the sheet is still closing a moment after the click.
await waitFor(
  "the agent view after the review",
  `!document.querySelector('[aria-label="Commit message"]') && [...document.querySelectorAll('h1')].some(h => h.innerText.trim() === 'Browser check') && !!document.querySelector('main textarea:not([disabled])')`,
);
await js("document.querySelector('main textarea:not([disabled])').focus()");
await send("Input.insertText", { text: "SUBAGENT" });
await waitFor("the prompt in the composer", "document.activeElement?.tagName === 'TEXTAREA' && document.activeElement.value === 'SUBAGENT'");
await send("Input.dispatchKeyEvent", { type: "keyDown", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, text: "\r" });
await send("Input.dispatchKeyEvent", { type: "keyUp", key: "Enter", code: "Enter", windowsVirtualKeyCode: 13 });
await waitFor("the turn to end", `!!${findButton("This turn")}`, 30000).catch(async (e) => {
  // Whose side is it on: the server's checkpoints and the turn's prompt, as the page sees them.
  const cps = await invoke("list_checkpoints", { agentId: agent.id });
  const items = await invoke("list_items", { agentId: agent.id, beforeSeq: null, limit: null });
  const list = Array.isArray(items.body) ? items.body : (items.body?.items ?? []);
  console.log(`checkpoints: ${JSON.stringify(cps.body?.checkpoints?.map((c) => [c.kind, c.itemId]))} available ${cps.body?.available}`);
  console.log(`items: ${JSON.stringify(list.map((i) => [i.kind, i.id]))}`);
  throw e;
});
writeFileSync(join(cwd, "a.txt"), "after the turn\n");
await clickLabel("This turn");
await waitFor("the turn's diff", "([...document.querySelectorAll('[role=dialog]')].pop()?.innerText ?? '').includes('after the turn')");
expect(true, "the turn diff dialog shows the change since the turn");
await send("Input.dispatchKeyEvent", { type: "keyDown", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
await send("Input.dispatchKeyEvent", { type: "keyUp", key: "Escape", code: "Escape", windowsVirtualKeyCode: 27 });
await waitFor("the dialog to close", "!document.querySelector('[role=dialog]')");
// The message's actions show on hover; click it directly.
await js("document.querySelector('[aria-label=\"Restore files to before this message\"]').click()");
await waitFor("the restore preview", "([...document.querySelectorAll('[role=dialog]')].pop()?.innerText ?? '').includes('1 file will change')");
await confirmWith("Restore files to here?", "Restore files");
await until("a.txt to be restored", () => readFileSync(join(cwd, "a.txt"), "utf8").startsWith("one\n"));
expect(true, "the checkpoint was restored");
await clickWhenThere("Undo");
await until("the restore to be undone", () => readFileSync(join(cwd, "a.txt"), "utf8") === "after the turn\n");
expect(true, "the restore was undone");

step("a phone-level browser can't write a made-up patch");
const origin = new URL(phoneLink).origin;
const code = decodeURIComponent(new URL(phoneLink).hash.replace(/^#pair=/, ""));
const paired = await (await fetch(`${origin}/api/pair`, { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ code, deviceName: "Phone test" }) })).json();
const phone = (command, args) =>
  fetch(`${origin}/api/invoke/${command}`, { method: "POST", headers: { Authorization: `Bearer ${paired.token}`, "Content-Type": "application/json" }, body: JSON.stringify(args) }).then(async (r) => ({ status: r.status, body: await r.json().catch(() => null) }));
const forged = "diff --git a/evil.sh b/evil.sh\ndeleted file mode 100644\n--- a/evil.sh\n+++ /dev/null\n@@ -1 +0,0 @@\n-echo pwned\n";
const refused = await phone("revert_patch", { agentId: agent.id, patch: forged });
expect(refused.status === 400 && !existsSync(join(cwd, "evil.sh")), `refused: ${refused.body?.error}`);
const read = await phone("get_diff", { agentId: agent.id });
expect(read.status === 200 && Array.isArray(read.body.files), "but reads the diff");

step("discard the worktree (with its confirmation)");
await clickLabel("All changes");
await waitFor("the review", "!!document.querySelector('[aria-label=\"Commit message\"]')");
// Radix menus ignore synthetic clicks, and toasts can cover the button: open it from the keyboard.
for (let i = 0; i < 5 && !(await js("!!document.querySelector('[role=menu]')")); i++) {
  await sleep(600);
  await js(`${findButton("More actions", true)}.focus()`);
  for (const type of ["keyDown", "keyUp"]) {
    await send("Input.dispatchKeyEvent", { type, key: "ArrowDown", code: "ArrowDown", windowsVirtualKeyCode: 40 });
  }
  await sleep(300);
}
const menu = await js("document.querySelector('[role=menu]')?.innerText ?? '(no menu)'");
if (!menu.includes("Delete agent and worktree…")) console.log(`menu: ${menu}`);
await clickWhenThere("Delete agent and worktree…");
await confirmWith("Delete this agent and its worktree?", "Delete agent and worktree");
await until("the worktree to go", () => !existsSync(cwd));
expect(true, "the worktree is gone");

const unique = [...new Set(problems)];
console.log(unique.length ? `problems:\n  ${unique.join("\n  ")}` : "no page errors");
console.log(failures.length ? `FAILED: ${failures.join("; ")}` : "all checks passed");
ws.close();
process.exit(failures.length || unique.length ? 1 : 0);
