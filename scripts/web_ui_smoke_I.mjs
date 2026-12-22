// Real-browser check of `kvistcode-server --lan --https` (chunk I): the desktop UI and the phone app load
// over HTTPS with the server's own certificate, the page is a secure context (microphone, clipboard, QR
// scanning), the event stream works, the certificate Chrome got is the one whose fingerprint the server
// printed and the apps show, and a typed http:// address lands on https://.
//
// Self-contained: starts a scratch server (LAN mode on loopback through the KVISTCODE_TEST_LAN_ADDRESS
// test hook, memory secrets, --no-tool-updates, a temp data dir) and a headless Chrome with a temp profile
// (--password-store=basic --use-mock-keychain) that trusts exactly this certificate's key
// (--ignore-certificate-errors-spki-list), then removes both. Needs a built server with the web apps:
//
//   (cd apps/remote && npm run build) && (cd apps/desktop && npm run build:web) && cargo build -p kvistcode-server
//   node scripts/web_ui_smoke_I.mjs [server port] [cdp port] [screenshot.png]
import { spawn, execFileSync } from "node:child_process";
import { createHash, X509Certificate } from "node:crypto";
import { mkdtempSync, readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { findChrome, patience, removeDir } from "./web_ui_smoke_lib.mjs";

const root = resolve(import.meta.dirname, "..");
const [serverPort = "48281", cdpPort = "48282", shotPath = join(root, "target/web-ui-I.png")] = process.argv.slice(2);
const bin = join(root, "target/debug/kvistcode-server");
const chrome = findChrome();
const scratch = mkdtempSync(join(process.env.TMPDIR ?? tmpdir(), "kvt-web-I-"));
const data = join(scratch, "data");
const home = join(scratch, "home");
mkdirSync(home, { recursive: true });
const base = `https://127.0.0.1:${serverPort}`;
const env = {
  ...process.env,
  HOME: home,
  XDG_CONFIG_HOME: join(home, ".config"),
  XDG_DATA_HOME: join(home, ".local/share"),
  XDG_CACHE_HOME: join(home, ".cache"),
  KVISTCODE_SECRETS: "memory",
  DBUS_SESSION_BUS_ADDRESS: "unix:path=/nonexistent/bus",
  KVISTCODE_TEST_LAN_ADDRESS: "127.0.0.1",
};
delete env.DISPLAY;
delete env.WAYLAND_DISPLAY;
delete env.BROWSER;

const step = (s) => console.log(`- ${s}`);
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const children = [];
let failed = false;
function cleanup() {
  for (const c of children) if (c.exitCode === null) c.kill("SIGTERM");
}
process.on("exit", () => {
  cleanup();
  removeDir(scratch);
});
function check(ok, what) {
  console.log(`  ${ok ? "ok  " : "FAIL"} ${what}`);
  if (!ok) failed = true;
}

// ---- the server ------------------------------------------------------------------------------------
const server = spawn(bin, ["--data-dir", data, "--port", serverPort, "--no-tool-updates", "--lan", "--https"], {
  env,
  stdio: ["ignore", "pipe", "ignore"],
});
children.push(server);
let banner = "";
await new Promise((resolveStart, reject) => {
  const timer = setTimeout(() => reject(new Error("the server never finished starting")), 60000);
  server.stdout.on("data", (d) => {
    banner += d;
    if (banner.includes("Press Ctrl+C")) {
      clearTimeout(timer);
      resolveStart();
    }
  });
  server.on("exit", (code) => reject(new Error(`the server exited (${code})`)));
});
const printed = (text) => text.split("\n").map((l) => l.trim()).find((l) => /^([0-9A-F]{2}:){31}[0-9A-F]{2}$/.test(l));
const fingerprint = printed(banner);
step(`server started: ${banner.split("\n").find((l) => l.startsWith("Address:"))}`);
check(!!fingerprint, `the banner prints the certificate fingerprint (${fingerprint})`);
const pairOut = execFileSync(bin, ["--data-dir", data, "--pair", "--full"], { env }).toString();
const link = pairOut.split("\n").map((l) => l.trim()).find((l) => l.includes("#pair="));
check(link?.startsWith(`${base}/#pair=`), "--pair gives an https:// pairing link");
check(printed(pairOut) === fingerprint, "--pair prints the same fingerprint");

// Chrome trusts exactly this key (the way a person who checked the fingerprint clicks through once).
const pem = readFileSync(join(data, "tls/cert.pem"), "utf8");
const spki = createHash("sha256")
  .update(new X509Certificate(pem).publicKey.export({ type: "spki", format: "der" }))
  .digest("base64");

// ---- the browser -----------------------------------------------------------------------------------
const browser = spawn(
  chrome,
  [
    "--headless=new",
    `--remote-debugging-port=${cdpPort}`,
    `--user-data-dir=${join(scratch, "chrome")}`,
    "--password-store=basic",
    "--use-mock-keychain",
    "--no-first-run",
    "--no-default-browser-check",
    `--ignore-certificate-errors-spki-list=${spki}`,
    "about:blank",
  ],
  { env, stdio: ["ignore", "ignore", "pipe"] },
);
children.push(browser);
let chromeLog = "";
browser.stderr.on("data", (d) => (chromeLog = (chromeLog + d).slice(-2000)));
let list;
for (let i = 0; i < 300 && !list; i++) {
  list = await fetch(`http://127.0.0.1:${cdpPort}/json/list`).then((r) => r.json()).catch(() => null);
  if (!list?.some((t) => t.type === "page")) list = null;
  if (!list) await sleep(100);
}
if (!list) throw new Error(`Chrome's debugging port never came up:\n${chromeLog}`);
const ws = new WebSocket(list.find((t) => t.type === "page").webSocketDebuggerUrl);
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
  } else if (m.method === "Runtime.exceptionThrown") {
    problems.push(`exception: ${m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text}`);
  } else if (m.method === "Runtime.consoleAPICalled" && m.params.type === "error") {
    problems.push(`console.error: ${m.params.args.map((a) => a.value ?? a.description).join(" ")}`);
  } else if (m.method === "Network.responseReceived" && m.params.response.url.includes("/api/") && m.params.response.status >= 400) {
    problems.push(`${m.params.response.status} ${m.params.response.url.replace(base, "")}`);
  } else if (m.method === "Network.loadingFailed" && !m.params.canceled) {
    problems.push(`load failed: ${m.params.errorText}`);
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
const clickText = (text) =>
  js(`(() => { const b = [...document.querySelectorAll('button,a,[role=menuitem],[role=tab]')]
      .find(e => e.offsetParent && ((e.getAttribute('aria-label') || '') === ${JSON.stringify(text)} || e.innerText.trim() === ${JSON.stringify(text)}));
      if (!b) return false; b.click(); return true; })()`);

await send("Runtime.enable");
await send("Page.enable");
await send("Network.enable");
await send("Emulation.setFocusEmulationEnabled", { enabled: true });
await send("Emulation.setDeviceMetricsOverride", { width: 1440, height: 900, deviceScaleFactor: 1, mobile: false });

// The desktop UI, paired through the https link.
step("open the pairing link (wide screen: the desktop UI)");
await send("Page.navigate", { url: link });
// A fresh server starts with setup (onboarding): skip it.
await waitFor("the desktop UI or setup", "location.pathname === '/desktop/' && /New agent|Skip setup/.test(document.body.innerText)", 30000);
if (await js("document.body.innerText.includes('Skip setup')")) await js("[...document.querySelectorAll('button')].find(b => b.offsetParent && b.innerText.trim().startsWith('Skip setup')).click()");
await waitFor("the desktop UI", "location.pathname === '/desktop/' && document.body.innerText.includes('New agent')", 30000);
check((await js("location.protocol")) === "https:", `served over HTTPS (${await js("location.origin")})`);
check(await js("window.isSecureContext"), "window.isSecureContext is true");
check(await js("!!navigator.mediaDevices?.getUserMedia"), "the microphone API is there (secure-context only)");
check(await js("!!navigator.clipboard?.writeText"), "the clipboard API is there (secure-context only)");
check(await js("!!localStorage.getItem('armada.token')"), "paired");
// What Chrome actually got: the same certificate the server printed the fingerprint of.
const { tableNames } = await send("Network.getCertificate", { origin: base });
const seen = createHash("sha256").update(Buffer.from(tableNames[0], "base64")).digest("hex").toUpperCase().match(/../g).join(":");
check(seen === fingerprint, "the certificate Chrome received has the printed fingerprint");
// The event stream over TLS: a settings change made through the API comes back as an event.
const streamed = await js(`(async () => {
  const token = localStorage.getItem('armada.token');
  const res = await fetch('/api/events?ui=desktop', { headers: { Authorization: 'Bearer ' + token } });
  const reader = res.body.getReader();
  const got = (async () => { const { value } = await reader.read(); return new TextDecoder().decode(value); })();
  await new Promise(r => setTimeout(r, 300));
  await fetch('/api/response-style', { method: 'POST', headers: { Authorization: 'Bearer ' + token, 'Content-Type': 'application/json' }, body: JSON.stringify({ style: 'concise' }) });
  const text = await Promise.race([got, new Promise(r => setTimeout(() => r(''), 8000))]);
  reader.cancel();
  return res.status + ' ' + res.headers.get('content-type') + ' ' + text.slice(0, 60);
})()`);
check(/^200 text\/event-stream data: /.test(streamed), `the event stream delivers over TLS (${streamed.replace(/\n/g, " ")})`);

// Settings → About shows the fingerprint.
// The first-run tour would cover the screenshot: mark it seen and reload.
await js("localStorage.setItem('kvistcode.tour.v1', '1')");
await send("Page.reload");
await sleep(500);
await waitFor("the desktop UI again", "document.body.innerText.includes('New agent')", 30000);
await send("Input.dispatchKeyEvent", { type: "keyDown", key: ",", code: "Comma", modifiers: 2, windowsVirtualKeyCode: 188 });
await send("Input.dispatchKeyEvent", { type: "keyUp", key: ",", code: "Comma", modifiers: 2, windowsVirtualKeyCode: 188 });
await waitFor("settings", "[...document.querySelectorAll('button,a')].some(e => e.offsetParent && e.innerText.trim() === 'About')", 10000);
await clickText("About");
await waitFor("the certificate note", `document.body.innerText.includes(${JSON.stringify(fingerprint)})`, 10000);
check(true, "Settings → About shows the certificate fingerprint");
await sleep(500);
const shot = await send("Page.captureScreenshot", { format: "png" });
mkdirSync(join(shotPath, ".."), { recursive: true });
writeFileSync(shotPath, Buffer.from(shot.data, "base64"));
step(`screenshot: ${shotPath}`);

// The phone app over HTTPS, same pairing (same origin).
step("open the phone view");
await send("Emulation.setDeviceMetricsOverride", { width: 400, height: 860, deviceScaleFactor: 2, mobile: true });
await send("Page.navigate", { url: `${base}/?ui=phone` });
await waitFor("the phone app", "!!document.querySelector('[aria-label=\"Settings\"], [aria-label=\"This device\"]') || document.body.innerText.includes('agents')", 30000);
check(await js("window.isSecureContext && location.protocol === 'https:'"), "the phone app is a secure context over HTTPS");
const opened = await js(`(() => { const b = [...document.querySelectorAll('button')].find(e => /settings|this device/i.test(e.getAttribute('aria-label') || '')); if (!b) return false; b.click(); return true; })()`);
if (opened) {
  await waitFor("the settings sheet", `document.body.innerText.includes(${JSON.stringify(fingerprint)})`, 10000).catch(() => null);
  check(await js(`document.body.innerText.includes(${JSON.stringify(fingerprint)})`), "the phone app's settings sheet shows the fingerprint");
  writeFileSync(shotPath.replace(/\.png$/, "-phone.png"), Buffer.from((await send("Page.captureScreenshot", { format: "png" })).data, "base64"));
} else {
  check(false, "found the phone app's settings button");
}

// A typed http:// address lands on https://.
await send("Page.navigate", { url: `http://127.0.0.1:${serverPort}/desktop/` });
await waitFor("the redirect", "location.protocol === 'https:'", 15000);
check((await js("location.href")).startsWith(`${base}/desktop/`), "http:// is redirected to https://");

const ignored = (p) => p.includes("/api/server-update") || p.includes("ERR_ABORTED");
const real = [...new Set(problems)].filter((p) => !ignored(p));
console.log(real.length ? `page problems:\n  ${real.join("\n  ")}` : "no page errors");
ws.close();
cleanup();
process.exit(failed ? 1 : 0);
