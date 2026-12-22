// The scratch setup the web UI smoke scripts share (the ones that don't start their own): a
// kvistcode-server on scratch data and a headless Chrome with a temp profile, both stopped by pid
// and the scratch folder removed when the script exits, however it exits.
//
//   const stack = await startStack({ name: "B2", serverPort: 48140, cdpPort: 48141 });
//   stack.pair(true)   // a `--pair --full` link; stack.pair(false) a phone-level one
//
// Nothing real is touched: a temp HOME and data dir, memory secrets, no session bus, no tool
// installs, mock agents from crates/kvistcode-core/tests. Needs a built server (with the desktop
// web UI: `npm run build:web` in apps/desktop, then `cargo build -p kvistcode-server`) and
// google-chrome-stable, chromium or $CHROME.
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, openSync, rmSync } from "node:fs";
import { homedir } from "node:os";
import { join, resolve } from "node:path";

export const root = resolve(import.meta.dirname, "..");
export const mockAcp = join(root, "crates/kvistcode-core/tests/mock_acp.py");
/**
 * How many times longer than their own timeout the scripts' waits may take: a shared CI runner is
 * several times slower than a laptop. SMOKE_PATIENCE sets it; the default is 2 on CI, 1 elsewhere.
 */
export const patience = Number(process.env.SMOKE_PATIENCE) > 0 ? Number(process.env.SMOKE_PATIENCE) : process.env.CI ? 2 : 1;

/** $CHROME, else the first of google-chrome-stable, google-chrome, chromium, chromium-browser on PATH. */
export function findChrome() {
  if (process.env.CHROME) return process.env.CHROME;
  for (const c of ["google-chrome-stable", "google-chrome", "chromium", "chromium-browser"]) {
    try {
      execFileSync("which", [c], { stdio: "ignore" });
      return c;
    } catch {
      // not this one
    }
  }
  throw new Error("no Chrome or Chromium on PATH (set CHROME)");
}

/**
 * True (after printing "skipped: needs full Chrome (<what>)") when the browser is Playwright's
 * chrome-headless-shell, which can't do <what> (it denies notification permission and runs a
 * sandboxed frame without a target of its own), so those checks are skipped, not failed. On CI
 * (google-chrome) it is always false: there the checks run for real. web_ui_smoke_all.sh shows
 * the skip in its table.
 */
export function needsFullChrome(what) {
  let chrome = "";
  try {
    chrome = findChrome();
  } catch {
    return false;
  }
  if (process.env.CI || !/headless[-_]shell/i.test(chrome.split("/").pop())) return false;
  console.log(`  skipped: needs full Chrome (${what})`);
  return true;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
// A blocking sleep, for the exit handler (it can't await).
const sleepSync = (ms) => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms);
/**
 * Removes a scratch folder without ever failing the run: Chrome's helper processes can still be
 * writing into its profile for a moment after the browser itself exits (ENOTEMPTY on a slow
 * machine). Retries for a few seconds, then leaves it with a note.
 */
export function removeDir(dir) {
  for (let i = 0; ; i++) {
    try {
      rmSync(dir, { recursive: true, force: true, maxRetries: 3, retryDelay: 100 });
      return;
    } catch (e) {
      if (i >= 15) {
        console.log(`couldn't remove ${dir}: ${e.code ?? e}`);
        return;
      }
      sleepSync(300);
    }
  }
}
const alive = (pid) => {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
};

async function until(what, fn, ms = 30000) {
  const end = Date.now() + ms * patience;
  for (;;) {
    const v = await Promise.resolve()
      .then(fn)
      .catch(() => null);
    if (v) return v;
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await sleep(200);
  }
}

/**
 * Starts the server and Chrome. Options: `name` (for the scratch folder), `serverPort`,
 * `cdpPort`, `env` (extra server environment), `serverArgs`, `chromeArgs`, `bin` (the server).
 */
export async function startStack(opts) {
  const { name, serverPort, cdpPort } = opts;
  const bin = resolve(opts.bin ?? process.env.KVISTCODE_SERVER_BIN ?? join(root, "target/debug/kvistcode-server"));
  const base = process.env.TMPDIR ?? join(homedir(), ".cache");
  mkdirSync(base, { recursive: true });
  const scratch = mkdtempSync(join(base, `kvt-smoke-${name}-`));
  const data = join(scratch, "data");
  const home = join(scratch, "home");
  const project = join(scratch, "project");
  const tmp = join(scratch, "tmp");
  for (const d of [data, home, project, tmp]) mkdirSync(d, { recursive: true });
  const env = {
    ...process.env,
    HOME: home,
    XDG_CONFIG_HOME: join(home, ".config"),
    XDG_DATA_HOME: join(home, ".local/share"),
    XDG_CACHE_HOME: join(home, ".cache"),
    TMPDIR: tmp,
    GIT_CONFIG_NOSYSTEM: "1",
    KVISTCODE_SECRETS: "memory",
    DBUS_SESSION_BUS_ADDRESS: "unix:path=/nonexistent/bus",
    KVISTCODE_NO_TOOL_UPDATES: "1",
    KVISTCODE_GROK_COMMAND: `python3 ${mockAcp}`,
    ...(opts.env ?? {}),
  };
  // Chrome's own temp folder sits at a short path: its lock socket (TMPDIR/.org.chromium.*/
  // SingletonSocket) must fit the 107-byte Unix socket limit, which a long runner TMPDIR plus the
  // scratch name overflows ("timed out waiting for Chrome").
  mkdirSync(join(homedir(), ".cache"), { recursive: true });
  const chromeTmp = mkdtempSync(join(homedir(), ".cache", "kvc-"));
  const serverCmd = [bin, "--data-dir", data, "--port", String(serverPort), "--no-tool-updates", ...(opts.serverArgs ?? [])];
  const serverLog = join(scratch, "server.log");
  const pids = new Set();
  let serverPid = 0;

  // Own process groups, so the mock agents a server started go with it.
  const killGroup = (pid, sig) => {
    try {
      process.kill(-pid, sig);
    } catch {
      try {
        process.kill(pid, sig);
      } catch {
        // already gone
      }
    }
  };
  let stopped = false;
  function stopSync() {
    if (stopped) return;
    stopped = true;
    for (const pid of pids) killGroup(pid, "SIGTERM");
    const end = Date.now() + 8000;
    while ([...pids].some(alive) && Date.now() < end) sleepSync(100);
    for (const pid of pids) if (alive(pid)) killGroup(pid, "SIGKILL");
    sleepSync(200);
    if (process.env.KVT_SMOKE_KEEP) console.log(`scratch kept: ${scratch}`);
    else removeDir(scratch);
    removeDir(chromeTmp);
  }
  process.on("exit", (code) => {
    if (code) serverLogTail({ serverLog });
    stopSync();
  });
  for (const sig of ["SIGINT", "SIGTERM", "SIGHUP"]) process.on(sig, () => process.exit(130));

  // Up: the HTTP port answers and data/admin.sock (what `--pair` talks to, opened just after) is there.
  const serverUp = async () => {
    await until("the server", async () => (await fetch(`http://127.0.0.1:${serverPort}/`)).status < 500);
    await until("the server's admin socket", () => existsSync(join(data, "admin.sock")));
  };
  function startServer() {
    const log = openSync(serverLog, "a");
    const child = spawn(serverCmd[0], serverCmd.slice(1), { env, cwd: scratch, detached: true, stdio: ["ignore", log, log] });
    child.unref();
    serverPid = child.pid;
    pids.add(child.pid);
    return child.pid;
  }
  /** SIGTERM to the server, SIGKILL after 15 s; resolves once it's gone. */
  async function stopServer() {
    const pid = serverPid;
    killGroup(pid, "SIGTERM");
    const end = Date.now() + 15000;
    while (alive(pid) && Date.now() < end) await sleep(100);
    if (alive(pid)) killGroup(pid, "SIGKILL");
    while (alive(pid)) await sleep(50);
    pids.delete(pid);
  }

  startServer();
  await serverUp();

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
      "--disable-background-networking",
      "--disable-component-update",
      "--disable-sync",
      ...(opts.chromeArgs ?? []),
      "about:blank",
    ],
    { env: { ...env, TMPDIR: chromeTmp }, detached: true, stdio: "ignore" },
  );
  chrome.unref();
  pids.add(chrome.pid);
  await until("Chrome", async () => {
    const list = await (await fetch(`http://127.0.0.1:${cdpPort}/json/list`)).json();
    return list.some((t) => t.type === "page");
  });

  /** A pairing link from `kvistcode-server --pair [--full]`, on 127.0.0.1. */
  function pair(full) {
    const out = execFileSync(bin, ["--data-dir", data, "--pair", ...(full ? ["--full"] : [])], { env, encoding: "utf8" });
    const code = out.match(/#pair=(\S+)/)?.[1];
    if (!code) throw new Error(`no pairing link in: ${out}`);
    return `http://127.0.0.1:${serverPort}/#pair=${code}`;
  }

  return {
    root,
    bin,
    scratch,
    data,
    home,
    project,
    env,
    origin: `http://127.0.0.1:${serverPort}`,
    cdpPort,
    serverLog,
    serverCmd,
    pair,
    startServer,
    stopServer,
    serverUp,
    get serverPid() {
      return serverPid;
    },
    stop: stopSync,
  };
}

/** Prints the end of the server's log (call on failure). */
/**
 * Does `act` (a click, usually) until `done()` holds, up to `tries` times, waiting `ms` (times
 * patience) after each: on a slow machine a click can land where a moving row was a moment ago,
 * or before the view is ready to take it. False when it never held: follow with the script's own
 * wait for the same thing, so a failure still shows what was on screen.
 */
export async function retry(act, done, { tries = 3, ms = 5000, what = "it" } = {}) {
  for (let i = 1; i <= tries; i++) {
    await act();
    const end = Date.now() + ms * patience;
    for (;;) {
      if (await Promise.resolve().then(done).catch(() => false)) return true;
      if (Date.now() > end) break;
      await sleep(200);
    }
    if (i < tries) console.log(`  (${what}: not yet after try ${i}, trying again)`);
  }
  return false;
}

export function serverLogTail(stack, lines = 30) {
  try {
    const text = execFileSync("tail", ["-n", String(lines), stack.serverLog], { encoding: "utf8" });
    console.log(`--- server log (last ${lines} lines)\n${text}`);
  } catch {
    // no log
  }
}
