//! Preview pane reverse proxy.
//!
//! The Preview pane shows a local dev server in a cross-origin iframe, so the app can't see the page's
//! console, DOM or pixels. This module runs a small per-agent proxy in front of the chosen dev server.
//! It forwards HTTP (streaming, all methods, redirects rewritten) and WebSocket upgrades (HMR keeps
//! working), and injects one `<script>` into HTML responses: the preview agent
//! (`apps/desktop/src-tauri/assets/preview-agent.js`), which reports console errors, runs the element
//! picker and takes screenshots, talking to the app only through `postMessage`.
//!
//! Two ways to serve it:
//! - the desktop app ([`PreviewProxies`]): a listener on `127.0.0.1` per agent, its own origin;
//! - the headless server ([`Mounts`]): a path on the server's own origin, `/preview/<cap>/`, where
//!   `<cap>` is a random secret for that one preview (never the device token). Its responses carry
//!   `Content-Security-Policy: sandbox` without `allow-same-origin`, so the page runs in an opaque
//!   origin: it can't read the web app's storage (the device token) or call the server's API as the
//!   web app. A page in an opaque origin sends no `Referer`, so its root-relative addresses
//!   (`/src/main.tsx`, `/@vite/client`, `fetch("/api")`) are kept inside the preview by rewriting
//!   them: in HTML attributes and CSS `url(/...)` on the way through, through an import map for
//!   module imports, and by a small script ([`MOUNT_SHIM`]) for `fetch`, XHR, WebSockets and
//!   element addresses set from scripts.
//!
//! Security: the upstream is fixed at start and must be a loopback `http://` address (no open proxy,
//! no SSRF to other hosts); the desktop listener binds loopback only and refuses requests whose `Host`
//! isn't its own address (DNS rebinding); a preview stops with its pane.

use std::collections::HashMap;
use std::convert::Infallible;
use std::io;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::stream;
use http_body_util::{combinators::BoxBody, BodyExt, Empty, Full, Limited, StreamBody};
use hyper::body::{Frame, Incoming};
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use parking_lot::Mutex;
use serde::Serialize;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

pub type Body = BoxBody<Bytes, io::Error>;

/// The agent script, built by `npm run build:preview-agent`.
const AGENT_JS: &str =
    include_str!("../../../../../apps/desktop/src-tauri/assets/preview-agent.js");
const AGENT_PATH: &str = "/__kvistcode/preview-agent.js";
/// Stands for the session secret inside `AGENT_JS`; replaced when the script is served, so only a
/// page on the proxy's own origin can read it (a site that merely frames the proxy cannot).
const AGENT_KEY_PLACEHOLDER: &str = "__KVISTCODE_PREVIEW_KEY__";
/// Stands for a mounted preview's address (`/preview/<cap>`) inside `AGENT_JS`; left as is on the
/// desktop (it matches no path there).
/// There the page is in an opaque origin the app can only reach with `"*"`, so the app never sends the
/// secret: the agent knows the app by its origin (the server's own) and posts only to it.
const AGENT_MOUNT_PLACEHOLDER: &str = "__KVISTCODE_PREVIEW_MOUNT__";
const SCRIPT_TAG: &str = "<script src=\"/__kvistcode/preview-agent.js\"></script>";
/// Where previews on the headless server's origin live: `/preview/<cap>/...`.
pub const MOUNT_ROOT: &str = "/preview/";
/// What a preview on the server's origin may do: everything a dev server's page needs, in an opaque
/// origin (no `allow-same-origin`), so it can't touch the web app's storage or act as it.
const MOUNTED_CSP: &str =
    "sandbox allow-scripts allow-forms allow-popups allow-modals allow-downloads";
/// Runs first in a page on the server's origin (`__PREFIX__` is the preview's path): sends the
/// page's own root-relative and same-host addresses to the preview instead of the server's routes.
const MOUNT_SHIM: &str = r#"(()=>{const P=__PREFIX__,H=location.host,fix=(u)=>{if(typeof u!=="string"&&!(u instanceof URL))return u;try{const x=new URL(String(u),location.href);if(x.host!==H||!/^(https?|wss?):$/.test(x.protocol)||x.pathname===P||x.pathname.startsWith(P+"/"))return u;x.pathname=P+x.pathname;return x.href}catch{return u}};const f=window.fetch;window.fetch=function(i,o){return f.call(this,i instanceof Request?(fix(i.url)===i.url?i:new Request(fix(i.url),i)):fix(i),o)};const xo=XMLHttpRequest.prototype.open;XMLHttpRequest.prototype.open=function(m,u,...r){return xo.call(this,m,fix(u),...r)};for(const n of["WebSocket","EventSource"]){const C=window[n];if(C)window[n]=class extends C{constructor(u,...r){super(fix(u),...r)}}}if(navigator.sendBeacon){const b=navigator.sendBeacon.bind(navigator);navigator.sendBeacon=(u,d)=>b(fix(u),d)}for(const[E,a]of[[HTMLScriptElement,"src"],[HTMLImageElement,"src"],[HTMLLinkElement,"href"],[HTMLIFrameElement,"src"],[HTMLSourceElement,"src"],[HTMLMediaElement,"src"],[HTMLAnchorElement,"href"],[HTMLFormElement,"action"]]){const d=Object.getOwnPropertyDescriptor(E.prototype,a);if(d&&d.set)Object.defineProperty(E.prototype,a,{...d,set(v){d.set.call(this,fix(v))}})}const sa=Element.prototype.setAttribute;Element.prototype.setAttribute=function(n,v){const l=String(n).toLowerCase();return sa.call(this,n,(l==="src"||l==="href"||l==="action")&&typeof v==="string"&&v.startsWith("/")?fix(v):v)}})();"#;
/// A preview on the server nobody has loaded anything from for this long is forgotten. Its address
/// is the only key and the page itself can read it (and may report it to analytics), so it should
/// not outlive the pane by long. An open pane keeps it alive: the page's own requests, and the app
/// asking for it again while it is in view (`usePreviewPage`), which also brings back one that ran out.
const MOUNT_IDLE: Duration = Duration::from_secs(30 * 60);
/// Most previews kept on the server at once (the least recently used one goes first).
const MAX_MOUNTS: usize = 64;
/// How much HTML is looked at for an insertion point before giving up on `<head>`.
const SNIFF_LIMIT: usize = 64 * 1024;
/// Compressed HTML is decoded in memory, up to this size (before and after decoding).
const DECODE_LIMIT: usize = 32 * 1024 * 1024;

/// A validated preview target: a loopback dev server speaking plain HTTP.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// `localhost`, `127.0.0.1` or `[::1]`, as written (used for the Host header).
    pub host: String,
    pub port: u16,
    /// Path and query to open first.
    pub path: String,
}

impl Target {
    fn authority(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
    fn origin(&self) -> String {
        format!("http://{}", self.authority())
    }
    fn connect_host(&self) -> &str {
        self.host.trim_start_matches('[').trim_end_matches(']')
    }
}

/// The loopback ports Kvistcode's own server listens on (with Tailscale, or LAN access off, it
/// listens on 127.0.0.1). They are never offered or proxied as a preview: the page would be
/// Kvistcode itself, which refuses to be framed.
static OWN_PORTS: LazyLock<Mutex<HashMap<u16, usize>>> = LazyLock::new(Default::default);

/// Notes that Kvistcode's server started (`true`) or stopped listening on loopback `port`.
pub fn own_port(port: u16, listening: bool) {
    let mut ports = OWN_PORTS.lock();
    let n = ports.entry(port).or_default();
    if listening {
        *n += 1;
        if *n == 1 {
            super::sibling_ports::announce(port, true);
        }
    } else {
        *n = n.saturating_sub(1);
        if *n == 0 {
            ports.remove(&port);
            super::sibling_ports::announce(port, false);
        }
    }
}

/// Whether `port` is one Kvistcode's own server listens on, or another Kvistcode of this
/// user on this computer does (the desktop app next to a headless server).
pub fn is_own_port(port: u16) -> bool {
    OWN_PORTS.lock().contains_key(&port) || super::sibling_ports::taken_by_sibling(port)
}

/// Accepts only `http://localhost|127.0.0.1|[::1][:port][/path]`. Anything else (other hosts, https,
/// userinfo, other schemes) is refused before any socket is opened.
pub fn parse_target(raw: &str) -> Result<Target, String> {
    let raw = raw.trim();
    let rest = raw
        .strip_prefix("http://")
        .ok_or("Only http:// addresses on localhost can be previewed with page tools")?;
    let (authority, path) = match rest.find(['/', '?', '#']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    if authority.contains('@') {
        return Err("Credentials in the address aren't supported".into());
    }
    let (host, port) = if let Some(after) = authority.strip_prefix('[') {
        let (h, tail) = after.split_once(']').ok_or("Invalid address")?;
        let port = if tail.is_empty() {
            None
        } else {
            Some(tail.strip_prefix(':').ok_or("Invalid address")?)
        };
        (format!("[{h}]"), port)
    } else {
        match authority.split_once(':') {
            Some((h, p)) => (h.to_string(), Some(p)),
            None => (authority.to_string(), None),
        }
    };
    if !matches!(
        host.to_ascii_lowercase().as_str(),
        "localhost" | "127.0.0.1" | "[::1]"
    ) {
        return Err("Only localhost, 127.0.0.1 and [::1] can be previewed".into());
    }
    let port: u16 = match port {
        Some(p) => p.parse().map_err(|_| "Invalid port")?,
        None => 80,
    };
    if port == 0 {
        return Err("Invalid port".into());
    }
    if is_own_port(port) {
        return Err(format!(
            "Port {port} is Kvistcode itself, not a dev server. Start the project's dev server and pick its address."
        ));
    }
    let path = path.split('#').next().unwrap_or("");
    let path = if path.is_empty() {
        "/".to_string()
    } else if path.starts_with('?') {
        format!("/{path}")
    } else {
        path.to_string()
    };
    Ok(Target {
        host: host.to_ascii_lowercase(),
        port,
        path,
    })
}

#[derive(Debug, Clone, Serialize)]
pub struct ProxyInfo {
    /// Where the iframe should load (the target's path on the proxy origin).
    pub url: String,
    /// Per-session secret. The page never sees it before the app sends it over postMessage (on the
    /// desktop; on the server the app never sends it, see `AGENT_MOUNT_PLACEHOLDER`).
    pub token: String,
}

struct Running {
    target: Target,
    port: u16,
    token: String,
    shutdown: watch::Sender<bool>,
}

impl Running {
    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{}", self.port, path)
    }
}

/// One proxy per agent.
#[derive(Default)]
pub struct PreviewProxies(Mutex<HashMap<String, Running>>);

fn stable_port(agent_id: &str, target_port: u16) -> u16 {
    // FNV-1a: the same agent + dev server gets the same proxy port again, so the page keeps its
    // origin (localStorage, cookies) across pane reopenings.
    let mut h: u32 = 0x811c_9dc5;
    for b in agent_id.bytes().chain(target_port.to_be_bytes()) {
        h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
    }
    49152 + (h % 16000) as u16
}

impl PreviewProxies {
    pub async fn start(&self, agent_id: &str, raw_target: &str) -> Result<ProxyInfo, String> {
        let target = parse_target(raw_target)?;
        let old = {
            let mut map = self.0.lock();
            if let Some(r) = map.get(agent_id) {
                if r.target.host == target.host
                    && r.target.port == target.port
                    && !*r.shutdown.borrow()
                {
                    return Ok(ProxyInfo {
                        url: r.url(&target.path),
                        token: r.token.clone(),
                    });
                }
            }
            map.remove(agent_id)
        };
        if let Some(r) = old {
            let _ = r.shutdown.send(true);
        }
        let first = stable_port(agent_id, target.port);
        let mut listener = None;
        for p in [first, first.wrapping_add(1).max(49152), 0] {
            if let Ok(l) = TcpListener::bind(("127.0.0.1", p)).await {
                listener = Some(l);
                break;
            }
        }
        let listener = listener.ok_or("Couldn't open a local port for the preview proxy")?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let token = uuid::Uuid::new_v4().simple().to_string();
        let (tx, rx) = watch::channel(false);
        let ctx = Arc::new(Ctx {
            target: target.clone(),
            at: At::Port(port),
            token: token.clone(),
            stop: rx.clone(),
        });
        tokio::spawn(serve(listener, ctx, rx));
        let info = ProxyInfo {
            url: format!("http://127.0.0.1:{port}{}", target.path),
            token: token.clone(),
        };
        self.0.lock().insert(
            agent_id.to_string(),
            Running {
                target,
                port,
                token,
                shutdown: tx,
            },
        );
        Ok(info)
    }

    /// Stops the agent's proxy. With `token`, only if it is still that session (a pane that is
    /// re-opening must not have its new proxy stopped by the old pane's cleanup).
    pub fn stop(&self, agent_id: &str, token: Option<&str>) {
        let mut map = self.0.lock();
        if token.is_some_and(|t| map.get(agent_id).is_some_and(|r| r.token != t)) {
            return;
        }
        if let Some(r) = map.remove(agent_id) {
            let _ = r.shutdown.send(true);
        }
    }
}

/// A preview served on the headless server's origin (see [`Mounts`]).
struct Mounted {
    /// The secret in its address, `/preview/<cap>/`.
    cap: String,
    ctx: Arc<Ctx>,
    shutdown: watch::Sender<bool>,
    last_used: Mutex<Instant>,
    /// The paired devices (their token hashes) that were given its address: it ends when any
    /// of them is unpaired.
    started_by: Mutex<Vec<String>>,
}

impl Mounted {
    fn info(&self) -> ProxyInfo {
        let prefix = format!("{MOUNT_ROOT}{}", self.cap);
        ProxyInfo {
            url: format!("{prefix}{}", self.ctx.target.path),
            token: self.ctx.token.clone(),
        }
    }

    fn idle(&self) -> bool {
        self.last_used.lock().elapsed() > MOUNT_IDLE || *self.shutdown.borrow()
    }
}

/// Previews on the headless server's own origin, one per agent: `/preview/<cap>/` is the dev
/// server's `/`. The address is the only key (a browser can't send a header from an iframe), so it
/// is a fresh random secret per preview, forgotten when the pane closes or after a long idle time.
#[derive(Default)]
pub struct Mounts(Mutex<HashMap<String, Arc<Mounted>>>);

/// A random secret for a preview's address (244 random bits).
fn new_cap() -> String {
    format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    )
}

/// Compares two secrets without stopping at the first difference.
fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

impl Mounts {
    /// Starts (or, for the same dev server, reuses) the agent's preview. Its `url` is a path on
    /// the server's origin. `device` is the asking device's token hash (see [`Self::stop_started_by`]).
    pub fn start(
        &self,
        agent_id: &str,
        raw_target: &str,
        device: &str,
    ) -> Result<ProxyInfo, String> {
        let target = parse_target(raw_target)?;
        let mut map = self.0.lock();
        map.retain(|_, m| {
            let keep = !m.idle();
            if !keep {
                let _ = m.shutdown.send(true);
            }
            keep
        });
        if let Some(m) = map.get(agent_id) {
            if m.ctx.target.host == target.host && m.ctx.target.port == target.port {
                *m.last_used.lock() = Instant::now();
                let mut started_by = m.started_by.lock();
                if !started_by.iter().any(|d| d == device) {
                    started_by.push(device.to_string());
                }
                return Ok(ProxyInfo {
                    url: format!("{MOUNT_ROOT}{}{}", m.cap, target.path),
                    token: m.ctx.token.clone(),
                });
            }
        }
        if let Some(old) = map.remove(agent_id) {
            let _ = old.shutdown.send(true);
        }
        while map.len() >= MAX_MOUNTS {
            let oldest = map
                .iter()
                .min_by_key(|(_, m)| *m.last_used.lock())
                .map(|(k, _)| k.clone());
            match oldest.and_then(|k| map.remove(&k)) {
                Some(m) => {
                    let _ = m.shutdown.send(true);
                }
                None => break,
            }
        }
        let cap = new_cap();
        let (tx, rx) = watch::channel(false);
        let mounted = Arc::new(Mounted {
            ctx: Arc::new(Ctx {
                target,
                at: At::Path(format!("{MOUNT_ROOT}{cap}")),
                token: uuid::Uuid::new_v4().simple().to_string(),
                stop: rx,
            }),
            cap,
            shutdown: tx,
            last_used: Mutex::new(Instant::now()),
            started_by: Mutex::new(vec![device.to_string()]),
        });
        let info = mounted.info();
        map.insert(agent_id.to_string(), mounted);
        Ok(info)
    }

    /// Stops the agent's preview. With `token`, only if it is still that session.
    pub fn stop(&self, agent_id: &str, token: Option<&str>) {
        let mut map = self.0.lock();
        if token.is_some_and(|t| map.get(agent_id).is_some_and(|m| m.ctx.token != t)) {
            return;
        }
        if let Some(m) = map.remove(agent_id) {
            let _ = m.shutdown.send(true);
        }
    }

    /// Stops every preview (the server is going away).
    pub fn stop_all(&self) {
        for (_, m) in self.0.lock().drain() {
            let _ = m.shutdown.send(true);
        }
    }

    /// Stops every preview a device that `gone` picks (by token hash) was given (that device
    /// was unpaired, or the server stopped). Their open websockets end with them.
    pub fn stop_started_by(&self, gone: impl Fn(&str) -> bool) {
        self.0.lock().retain(|_, m| {
            let keep = !m.started_by.lock().iter().any(|d| gone(d));
            if !keep {
                let _ = m.shutdown.send(true);
            }
            keep
        });
    }

    /// The live preview whose address holds `cap`.
    fn find(&self, cap: &str) -> Option<Arc<Ctx>> {
        let map = self.0.lock();
        let m = map.values().find(|m| same_secret(&m.cap, cap))?;
        if m.idle() {
            return None;
        }
        *m.last_used.lock() = Instant::now();
        Some(m.ctx.clone())
    }

    /// Answers a request to the server that belongs to a preview, and hands any other back:
    /// - `/preview/<cap>/<path>`: `<path>` from that preview's dev server;
    /// - anything else goes back to the server's routes. A preview's page never reaches them as
    ///   itself: it has no token, and its root-relative addresses are rewritten into the preview.
    // Every request to the server passes through here: handing it back as is beats a box each.
    #[allow(clippy::result_large_err)]
    pub async fn handle(
        &self,
        mut req: Request<Incoming>,
    ) -> Result<Response<Body>, Request<Incoming>> {
        let path = req.uri().path().to_string();
        let query = req
            .uri()
            .query()
            .map(|q| format!("?{q}"))
            .unwrap_or_default();
        if let Some(rest) = path.strip_prefix(MOUNT_ROOT) {
            let (cap, tail) = match rest.split_once('/') {
                Some((cap, tail)) => (cap, Some(tail)),
                None => (rest, None),
            };
            let page = from_page(req.headers());
            let Some(ctx) = self.find(cap) else {
                return Ok(mounted_headers(
                    text(
                        StatusCode::NOT_FOUND,
                        "This preview has ended. Open it again from the Preview tab.",
                    ),
                    page,
                ));
            };
            let Some(tail) = tail else {
                return Ok(redirect(&format!("{MOUNT_ROOT}{cap}/{query}"), page));
            };
            let Ok(uri) = format!("/{tail}{query}").parse::<hyper::Uri>() else {
                return Ok(mounted_headers(
                    text(StatusCode::BAD_REQUEST, "Invalid address"),
                    page,
                ));
            };
            *req.uri_mut() = uri;
            return Ok(serve_mounted(&ctx, req).await);
        }
        Err(req)
    }
}

/// A redirect that keeps the method and body (307), readable by the page's scripts.
fn redirect(to: &str, page: bool) -> Response<Body> {
    let mut r = Response::new(Empty::<Bytes>::new().map_err(|n| match n {}).boxed());
    *r.status_mut() = StatusCode::TEMPORARY_REDIRECT;
    if let Ok(v) = HeaderValue::from_str(to) {
        r.headers_mut().insert(header::LOCATION, v);
    }
    r.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    mounted_headers(r, page)
}

/// One request for a preview on the server's origin (its path relative to the preview).
async fn serve_mounted(ctx: &Ctx, req: Request<Incoming>) -> Response<Body> {
    let page = from_page(req.headers());
    // The page's origin is opaque, so its own scripts' requests are cross-origin: answer the
    // preflights here (the dev server would compare them with its own origin).
    if req.method() == Method::OPTIONS
        && req
            .headers()
            .contains_key(header::ACCESS_CONTROL_REQUEST_METHOD)
    {
        let mut r = Response::new(Empty::<Bytes>::new().map_err(|n| match n {}).boxed());
        *r.status_mut() = StatusCode::NO_CONTENT;
        let h = r.headers_mut();
        for (ask, allow) in [
            (
                header::ACCESS_CONTROL_REQUEST_METHOD,
                header::ACCESS_CONTROL_ALLOW_METHODS,
            ),
            (
                header::ACCESS_CONTROL_REQUEST_HEADERS,
                header::ACCESS_CONTROL_ALLOW_HEADERS,
            ),
        ] {
            if let Some(v) = req.headers().get(ask) {
                h.insert(allow, v.clone());
            }
        }
        h.insert(
            header::ACCESS_CONTROL_MAX_AGE,
            HeaderValue::from_static("600"),
        );
        return mounted_headers(r, page);
    }
    let r = serve_page(ctx, req).await;
    // Only a websocket the proxy really tunnels skips the headers (a 101 has no page to protect).
    if r.extensions().get::<Tunnel>().is_some() {
        return r;
    }
    mounted_headers(r, page)
}

/// Whether a request came from a preview's own page: it runs in an opaque origin, whose `Origin`
/// is "null". Other sites' scripts send their own origin.
fn from_page(h: &HeaderMap) -> bool {
    h.get(header::ORIGIN)
        .is_some_and(|o| o.as_bytes() == b"null")
}

/// Marks the response to a websocket upgrade the proxy tunnels (see [`forward`]).
#[derive(Clone, Copy)]
struct Tunnel;

/// What every response of a preview on the server's origin carries: the sandbox that gives the
/// page an opaque origin, no `Referer` (its address holds the preview's secret) to other sites,
/// and read access for the page's own scripts (`page`, see [`from_page`]) but no other site's: the
/// dev server's own CORS answer (often `*`) is dropped, as it was written for its own origin.
fn mounted_headers(mut r: Response<Body>, page: bool) -> Response<Body> {
    let h = r.headers_mut();
    h.remove(header::ACCESS_CONTROL_ALLOW_CREDENTIALS);
    if page {
        h.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            HeaderValue::from_static("*"),
        );
    } else {
        h.remove(header::ACCESS_CONTROL_ALLOW_ORIGIN);
    }
    // A cached answer to one kind of request must not be reused for the other.
    h.append(header::VARY, HeaderValue::from_static("Origin"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.append(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(MOUNTED_CSP),
    );
    r
}

/// Where a proxy serves the page.
#[derive(Clone)]
enum At {
    /// The desktop app's own listener, `http://127.0.0.1:<port>`.
    Port(u16),
    /// A path on the headless server's origin, `/preview/<cap>` (no trailing slash).
    Path(String),
}

struct Ctx {
    target: Target,
    at: At,
    /// The pane's session secret (see `agent_script`).
    token: String,
    /// Turns true when the proxy is stopped; every task it spawned must end then.
    stop: watch::Receiver<bool>,
}

impl Ctx {
    /// The tag injected into the page's HTML, loading the agent from this proxy. On the server's
    /// origin, first an import map and [`MOUNT_SHIM`] that keep the page's root-relative addresses
    /// inside the preview.
    fn script_tag(&self) -> String {
        match &self.at {
            At::Port(_) => SCRIPT_TAG.to_string(),
            At::Path(prefix) => {
                let map = serde_json::json!({ "imports": { "/": format!("{prefix}/"), format!("{prefix}/"): format!("{prefix}/") } });
                let shim = MOUNT_SHIM.replace(
                    "__PREFIX__",
                    &serde_json::to_string(prefix).unwrap_or_default(),
                );
                format!(
                    "<script type=\"importmap\">{map}</script><script>{shim}</script><script src=\"{prefix}{AGENT_PATH}\"></script>"
                )
            }
        }
    }
}

/// Resolves once `stop` is true (or its sender is gone).
async fn stopped(mut stop: watch::Receiver<bool>) {
    let _ = stop.wait_for(|s| *s).await;
}

/// The preview agent for one proxy session, bound to the secret the app holds: the agent ignores
/// any parent frame that doesn't present it (on the server, `mount`: any parent not on its origin).
fn agent_script(token: &str, mount: Option<&str>) -> String {
    let js = AGENT_JS.replace(AGENT_KEY_PLACEHOLDER, token);
    match mount {
        Some(prefix) => js.replace(AGENT_MOUNT_PLACEHOLDER, prefix),
        None => js,
    }
}

async fn serve(listener: TcpListener, ctx: Arc<Ctx>, mut stop: watch::Receiver<bool>) {
    loop {
        let stream = tokio::select! {
            r = listener.accept() => match r {
                Ok((s, _)) => s,
                Err(_) => { tokio::time::sleep(Duration::from_millis(50)).await; continue; }
            },
            _ = stop.changed() => return,
        };
        let ctx = ctx.clone();
        let mut stop = stop.clone();
        tokio::spawn(async move {
            let svc = service_fn(move |req| handle(ctx.clone(), req));
            let conn = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(stream), svc)
                .with_upgrades();
            tokio::pin!(conn);
            tokio::select! {
                _ = &mut conn => {}
                _ = stop.changed() => {}
            }
        });
    }
}

fn text(status: StatusCode, msg: &str) -> Response<Body> {
    let mut r = Response::new(
        Full::new(Bytes::from(msg.to_string()))
            .map_err(|never| match never {})
            .boxed(),
    );
    *r.status_mut() = status;
    r.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/plain; charset=utf-8"),
    );
    r
}

async fn handle(ctx: Arc<Ctx>, req: Request<Incoming>) -> Result<Response<Body>, Infallible> {
    Ok(route(ctx, req).await)
}

async fn route(ctx: Arc<Ctx>, req: Request<Incoming>) -> Response<Body> {
    // DNS-rebinding guard: only requests addressed to this proxy itself.
    if let At::Port(port) = ctx.at {
        let own = format!("127.0.0.1:{port}");
        let host_ok = req
            .headers()
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
            .is_some_and(|h| h.eq_ignore_ascii_case(&own));
        if !host_ok {
            return text(
                StatusCode::FORBIDDEN,
                "Kvistcode preview proxy: unexpected Host",
            );
        }
    }
    serve_page(&ctx, req).await
}

/// Answers one request for the page (its path relative to the proxy's root).
async fn serve_page(ctx: &Ctx, req: Request<Incoming>) -> Response<Body> {
    if req.uri().path() == AGENT_PATH {
        let mount = match &ctx.at {
            At::Port(_) => None,
            At::Path(prefix) => Some(prefix.as_str()),
        };
        let mut r = Response::new(
            Full::new(Bytes::from(agent_script(&ctx.token, mount)))
                .map_err(|n| match n {})
                .boxed(),
        );
        r.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/javascript; charset=utf-8"),
        );
        r.headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        return r;
    }
    match forward(ctx, req).await {
        Ok(r) => r,
        Err(msg) => text(StatusCode::BAD_GATEWAY, &msg),
    }
}

const HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

/// Response headers that act on the whole origin (or host), not just the page. A mounted preview is on
/// the server's own origin, so they would reach the web app: wipe its storage (and with it the device
/// token), pin the host to HTTPS, send its requests' addresses to a report collector, widen a service
/// worker's scope... A mounted preview drops them.
const ORIGIN_WIDE: &[&str] = &[
    "clear-site-data",
    "strict-transport-security",
    "alt-svc",
    "nel",
    "report-to",
    "reporting-endpoints",
    "service-worker-allowed",
    "origin-agent-cluster",
    "set-login",
    "expect-ct",
    "public-key-pins",
    "public-key-pins-report-only",
];

/// Keeps a mounted preview's response headers to the preview: drops [`ORIGIN_WIDE`] ones and moves
/// its cookies under the preview's address (see [`mount_cookie`]).
fn scope_to_mount(h: &mut HeaderMap, prefix: &str) {
    for name in ORIGIN_WIDE {
        h.remove(*name);
    }
    let cookies: Vec<HeaderValue> = h
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .filter_map(|v| HeaderValue::from_str(&mount_cookie(v, prefix)).ok())
        .collect();
    h.remove(header::SET_COOKIE);
    for c in cookies {
        h.append(header::SET_COOKIE, c);
    }
}

/// A dev server's cookie, kept to its own preview: an explicit `Path` moves under the preview's
/// address and `Domain` goes (host only), so it never reaches the server's own routes or another
/// preview. Without a `Path` the browser's default is already inside the preview.
fn mount_cookie(cookie: &str, prefix: &str) -> String {
    let mut attrs = cookie.split(';');
    let mut out = attrs.next().unwrap_or("").trim().to_string();
    for a in attrs.map(str::trim).filter(|a| !a.is_empty()) {
        let (name, value) = a.split_once('=').unwrap_or((a, ""));
        match name.trim().to_ascii_lowercase().as_str() {
            "domain" => {}
            "path" => {
                let value = value.trim();
                out.push_str("; Path=");
                out.push_str(prefix);
                if value.starts_with('/') && value != "/" {
                    out.push_str(value);
                }
            }
            _ => {
                out.push_str("; ");
                out.push_str(a);
            }
        }
    }
    out
}

fn is_upgrade(h: &HeaderMap) -> bool {
    let conn = h
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| {
            v.split(',')
                .any(|t| t.trim().eq_ignore_ascii_case("upgrade"))
        });
    conn && h.contains_key(header::UPGRADE)
}

/// An `Origin` or `Referer` the page sent, as the dev server would have seen it without the proxy.
fn rewrite_request_url(value: &str, ctx: &Ctx) -> String {
    match &ctx.at {
        At::Port(port) => {
            let own = format!("http://127.0.0.1:{port}");
            match value.strip_prefix(&own) {
                Some(rest) => format!("{}{rest}", ctx.target.origin()),
                None => value.to_string(),
            }
        }
        // The page runs in an opaque origin: its `Origin` is "null".
        At::Path(_) if value == "null" => ctx.target.origin(),
        At::Path(prefix) => match url_path(value).and_then(|p| strip_mount(p, prefix)) {
            Some(rest) => format!("{}{rest}", ctx.target.origin()),
            None => value.to_string(),
        },
    }
}

/// The path (and query) of an absolute `http(s)://` URL.
fn url_path(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))?;
    rest.find('/').map(|i| &rest[i..])
}

/// `path` relative to the mount `prefix` (`/preview/<cap>`), when it is inside it.
fn strip_mount<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    let rest = path.strip_prefix(prefix)?;
    (rest.is_empty() || rest.starts_with(['/', '?'])).then_some(rest)
}

/// Points a redirect to the dev server (absolute, or root-relative) back at a preview on the server's
/// origin (`prefix` is `/preview/<cap>`); other targets stay as they are.
pub fn rewrite_location_mounted(loc: &str, target: &Target, prefix: &str) -> String {
    if loc.starts_with('/') && !loc.starts_with("//") {
        return format!("{prefix}{loc}");
    }
    let Some(rest) = loc.strip_prefix("http://") else {
        return loc.to_string();
    };
    let (authority, tail) = match rest.find(['/', '?', '#']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    match parse_target(&format!("http://{authority}")) {
        Ok(t) if t.port == target.port => {
            let sep = if tail.starts_with('/') { "" } else { "/" };
            format!("{prefix}{sep}{tail}")
        }
        _ => loc.to_string(),
    }
}

/// Points an absolute redirect to the dev server back at the proxy; other targets stay as they are.
pub fn rewrite_location(loc: &str, target: &Target, proxy_port: u16) -> String {
    let Some(rest) = loc.strip_prefix("http://") else {
        return loc.to_string();
    };
    let (authority, tail) = match rest.find(['/', '?', '#']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    match parse_target(&format!("http://{authority}")) {
        Ok(t) if t.port == target.port => {
            let sep = if tail.is_empty() || tail.starts_with('/') {
                ""
            } else {
                "/"
            };
            format!("http://127.0.0.1:{proxy_port}{sep}{tail}")
        }
        _ => loc.to_string(),
    }
}

async fn forward(ctx: &Ctx, mut req: Request<Incoming>) -> Result<Response<Body>, String> {
    let upgrade = is_upgrade(req.headers());
    let client_up = upgrade.then(|| hyper::upgrade::on(&mut req));
    let is_head = req.method() == Method::HEAD;
    let (parts, body) = req.into_parts();

    let mut up = Request::builder()
        .method(parts.method.clone())
        .uri(parts.uri.path_and_query().map_or("/", |p| p.as_str()))
        .version(hyper::Version::HTTP_11);
    {
        let h = up.headers_mut().unwrap();
        for (k, v) in &parts.headers {
            let n = k.as_str();
            if n == "host"
                || n == "accept-encoding"
                || (HOP.contains(&n) && !(upgrade && (n == "connection" || n == "upgrade")))
            {
                continue;
            }
            if n == "origin" || n == "referer" {
                if let Ok(s) = v.to_str() {
                    if let Ok(nv) = HeaderValue::from_str(&rewrite_request_url(s, ctx)) {
                        h.append(k.clone(), nv);
                    }
                }
                continue;
            }
            h.append(k.clone(), v.clone());
        }
        h.insert(
            header::HOST,
            HeaderValue::from_str(&ctx.target.authority()).map_err(|e| e.to_string())?,
        );
        // Identity from upstream keeps HTML streamable and cheap to rewrite.
        h.insert(
            header::ACCEPT_ENCODING,
            HeaderValue::from_static("identity"),
        );
    }
    let up = up.body(body).map_err(|e| e.to_string())?;

    let stream = tokio::time::timeout(
        Duration::from_secs(5),
        TcpStream::connect((ctx.target.connect_host(), ctx.target.port)),
    )
    .await
    .map_err(|_| format!("Timed out connecting to {}", ctx.target.authority()))?
    .map_err(|e| format!("Nothing is listening on {} ({e})", ctx.target.authority()))?;
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|e| e.to_string())?;
    let stop = ctx.stop.clone();
    tokio::spawn(async move {
        tokio::select! {
            _ = conn.with_upgrades() => {}
            () = stopped(stop) => {}
        }
    });
    let mut res = sender
        .send_request(up)
        .await
        .map_err(|e| format!("Dev server error: {e}"))?;

    if upgrade && res.status() == StatusCode::SWITCHING_PROTOCOLS {
        let up_up = hyper::upgrade::on(&mut res);
        let mut out = Response::new(Empty::<Bytes>::new().map_err(|n| match n {}).boxed());
        *out.status_mut() = StatusCode::SWITCHING_PROTOCOLS;
        *out.headers_mut() = res.headers().clone();
        out.extensions_mut().insert(Tunnel);
        if let At::Path(prefix) = &ctx.at {
            scope_to_mount(out.headers_mut(), prefix);
        }
        if let Some(cu) = client_up {
            // Ends with the proxy (or when either side closes), so no tunnel outlives it.
            let stop = ctx.stop.clone();
            tokio::spawn(async move {
                let tunnel = async {
                    if let (Ok(c), Ok(u)) = (cu.await, up_up.await) {
                        let (mut c, mut u) = (TokioIo::new(c), TokioIo::new(u));
                        let _ = tokio::io::copy_bidirectional(&mut c, &mut u).await;
                    }
                };
                tokio::select! {
                    () = tunnel => {}
                    () = stopped(stop) => {}
                }
            });
        }
        return Ok(out);
    }
    // A switch nobody asked for (hyper's client accepts one) has nothing to tunnel.
    if res.status() == StatusCode::SWITCHING_PROTOCOLS {
        return Err("The dev server switched protocols without being asked".into());
    }

    let (mut rp, rbody) = res.into_parts();
    let mut drop_names: Vec<HeaderName> = Vec::new();
    for k in rp.headers.keys() {
        if HOP.contains(&k.as_str()) {
            drop_names.push(k.clone());
        }
    }
    for k in drop_names {
        rp.headers.remove(k);
    }
    if let At::Path(prefix) = &ctx.at {
        scope_to_mount(&mut rp.headers, prefix);
    }
    if let Some(loc) = rp
        .headers
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
    {
        let to = match &ctx.at {
            At::Port(port) => rewrite_location(&loc, &ctx.target, *port),
            At::Path(prefix) => rewrite_location_mounted(&loc, &ctx.target, prefix),
        };
        if let Ok(v) = HeaderValue::from_str(&to) {
            rp.headers.insert(header::LOCATION, v);
        }
    }

    let is_html = rp
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            let v = v.trim().to_ascii_lowercase();
            v.starts_with("text/html") || v.starts_with("application/xhtml+xml")
        });
    let bodyless = is_head
        || rp.status == StatusCode::NO_CONTENT
        || rp.status == StatusCode::NOT_MODIFIED
        || rp.status.is_informational();
    if let At::Path(prefix) = &ctx.at {
        let is_css = rp
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim().to_ascii_lowercase().starts_with("text/css"));
        if (is_html || is_css) && !bodyless {
            return rebased(ctx, prefix, rp, rbody, is_html).await;
        }
    }
    if !is_html || bodyless {
        return Ok(Response::from_parts(
            rp,
            rbody.map_err(io::Error::other).boxed(),
        ));
    }

    let encoding = rp
        .headers
        .get(header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    match encoding.as_str() {
        "" | "identity" => {
            rp.headers.remove(header::CONTENT_LENGTH);
            rp.headers.remove(header::CONTENT_ENCODING);
            Ok(Response::from_parts(
                rp,
                inject_stream(rbody, ctx.script_tag()),
            ))
        }
        "gzip" | "x-gzip" | "deflate" | "br" => {
            let raw = Limited::new(rbody, DECODE_LIMIT)
                .collect()
                .await
                .map_err(|e| format!("Dev server error: {e}"))?
                .to_bytes();
            let (bytes, decoded) = match decode(&encoding, &raw) {
                Some(d) => (Bytes::from(inject_buffer(&d, &ctx.script_tag())), true),
                None => (raw, false),
            };
            if decoded {
                rp.headers.remove(header::CONTENT_ENCODING);
            }
            rp.headers
                .insert(header::CONTENT_LENGTH, HeaderValue::from(bytes.len()));
            Ok(Response::from_parts(
                rp,
                Full::new(bytes).map_err(|n| match n {}).boxed(),
            ))
        }
        _ => Ok(Response::from_parts(
            rp,
            rbody.map_err(io::Error::other).boxed(),
        )),
    }
}

/// A mounted preview's HTML or CSS, whole, with its root-relative addresses moved into the preview
/// (and the script tags injected into HTML). A body in an unknown encoding passes untouched.
async fn rebased(
    ctx: &Ctx,
    prefix: &str,
    mut rp: hyper::http::response::Parts,
    rbody: Incoming,
    html: bool,
) -> Result<Response<Body>, String> {
    let encoding = rp
        .headers
        .get(header::CONTENT_ENCODING)
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let raw = Limited::new(rbody, DECODE_LIMIT)
        .collect()
        .await
        .map_err(|e| format!("Dev server error: {e}"))?
        .to_bytes();
    let plain = match encoding.as_str() {
        "" | "identity" => Some(raw.to_vec()),
        e => decode(e, &raw),
    };
    let bytes = match plain {
        Some(p) => {
            rp.headers.remove(header::CONTENT_ENCODING);
            let p = rebase(&p, prefix, html);
            Bytes::from(if html {
                inject_buffer(&p, &ctx.script_tag())
            } else {
                p
            })
        }
        None => raw,
    };
    rp.headers
        .insert(header::CONTENT_LENGTH, HeaderValue::from(bytes.len()));
    Ok(Response::from_parts(
        rp,
        Full::new(bytes).map_err(|n| match n {}).boxed(),
    ))
}

/// Puts `prefix` in front of root-relative addresses (`/x`, not `//host/x`, not already inside the
/// preview): CSS `url(...)`, and in HTML also `src`, `href`, `action`, `formaction` and `poster`.
fn rebase(text: &[u8], prefix: &str, html: bool) -> Vec<u8> {
    const ATTRS: &[&[u8]] = &[b"src=", b"href=", b"action=", b"formaction=", b"poster="];
    let lower: Vec<u8> = text.iter().map(u8::to_ascii_lowercase).collect();
    let inside = format!("{prefix}/");
    let mut out = Vec::with_capacity(text.len() + 256);
    let mut i = 0;
    while i < text.len() {
        // Where an address starts, if one starts here.
        let mut at = None;
        if lower[i..].starts_with(b"url(") {
            let mut j = i + 4;
            while j < text.len() && text[j].is_ascii_whitespace() {
                j += 1;
            }
            if matches!(text.get(j), Some(b'"' | b'\'')) {
                j += 1;
            }
            at = Some((j, i + 4));
        } else if html && i > 0 && text[i - 1].is_ascii_whitespace() {
            if let Some(a) = ATTRS.iter().find(|a| lower[i..].starts_with(a)) {
                let mut j = i + a.len();
                if matches!(text.get(j), Some(b'"' | b'\'')) {
                    j += 1;
                }
                at = Some((j, i + a.len()));
            }
        }
        if let Some((j, skip_to)) = at {
            let rest = &text[j..];
            if rest.starts_with(b"/")
                && !rest.starts_with(b"//")
                && !rest.starts_with(inside.as_bytes())
            {
                out.extend_from_slice(&text[i..j]);
                out.extend_from_slice(prefix.as_bytes());
                i = j;
                continue;
            }
            out.extend_from_slice(&text[i..skip_to]);
            i = skip_to;
            continue;
        }
        out.push(text[i]);
        i += 1;
    }
    out
}

fn decode(encoding: &str, raw: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut out = Vec::new();
    let limit = DECODE_LIMIT as u64 + 1;
    let n = match encoding {
        "gzip" | "x-gzip" => flate2::read::GzDecoder::new(raw)
            .take(limit)
            .read_to_end(&mut out),
        "deflate" => {
            // "deflate" is zlib-wrapped in practice, but some servers send raw deflate.
            let z = flate2::read::ZlibDecoder::new(raw)
                .take(limit)
                .read_to_end(&mut out);
            if z.is_err() {
                out.clear();
                flate2::read::DeflateDecoder::new(raw)
                    .take(limit)
                    .read_to_end(&mut out)
            } else {
                z
            }
        }
        "br" => brotli_decompressor::Decompressor::new(raw, 4096)
            .take(limit)
            .read_to_end(&mut out),
        _ => return None,
    };
    (n.is_ok() && out.len() <= DECODE_LIMIT).then_some(out)
}

/// Byte offset where the script tag goes: right after `<head …>`, else before `<body`, else (when
/// `eof`) after `<html …>` or at the very start of a document without a doctype. `None` = need more.
pub fn insertion_point(buf: &[u8], eof: bool) -> Option<usize> {
    let lower: Vec<u8> = buf
        .iter()
        .take(SNIFF_LIMIT)
        .map(u8::to_ascii_lowercase)
        .collect();
    let tag_end = |name: &[u8]| -> Option<Option<usize>> {
        // Some(Some(end)) = found and closed, Some(None) = found but not closed yet, None = absent.
        let mut from = 0;
        while let Some(i) = find(&lower[from..], name).map(|i| i + from) {
            let after = lower.get(i + name.len()).copied();
            if matches!(after, Some(b'>' | b' ' | b'\t' | b'\n' | b'\r' | b'/')) {
                return Some(
                    lower[i..]
                        .iter()
                        .position(|&c| c == b'>')
                        .map(|e| i + e + 1),
                );
            }
            if after.is_none() {
                return Some(None);
            }
            from = i + 1;
        }
        None
    };
    match tag_end(b"<head") {
        Some(Some(end)) => return Some(end),
        Some(None) if !eof && buf.len() < SNIFF_LIMIT => return None,
        _ => {}
    }
    if let Some(i) = find(&lower, b"<body") {
        return Some(i);
    }
    if !eof && buf.len() < SNIFF_LIMIT {
        return None;
    }
    if let Some(Some(end)) = tag_end(b"<html") {
        return Some(end);
    }
    let trimmed = lower
        .iter()
        .position(|c| !c.is_ascii_whitespace())
        .unwrap_or(lower.len());
    if lower[trimmed..].starts_with(b"<!doctype") || lower[trimmed..].starts_with(b"<?xml") {
        return Some(SKIP); // no safe place: leave the document alone
    }
    Some(0)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// `insertion_point` result meaning "don't inject".
const SKIP: usize = usize::MAX;

fn splice(buf: &[u8], at: usize, tag: &str) -> Vec<u8> {
    if at == SKIP || at > buf.len() {
        return buf.to_vec();
    }
    let mut out = Vec::with_capacity(buf.len() + tag.len());
    out.extend_from_slice(&buf[..at]);
    out.extend_from_slice(tag.as_bytes());
    out.extend_from_slice(&buf[at..]);
    out
}

pub fn inject_buffer(html: &[u8], tag: &str) -> Vec<u8> {
    splice(html, insertion_point(html, true).unwrap_or(SKIP), tag)
}

struct Inj {
    body: Incoming,
    tag: String,
    pending: Vec<u8>,
    injected: bool,
    failed: bool,
}

/// Streams the body through, inserting the script tag once at the first good spot; later chunks pass
/// untouched, so streaming SSR keeps streaming.
fn inject_stream(body: Incoming, tag: String) -> Body {
    let st = Inj {
        body,
        tag,
        pending: Vec::new(),
        injected: false,
        failed: false,
    };
    let s = stream::unfold(st, |mut s| async move {
        if s.failed {
            return None;
        }
        loop {
            let frame = s.body.frame().await;
            if s.injected {
                return match frame {
                    None => None,
                    Some(Ok(f)) => Some((Ok(f), s)),
                    Some(Err(e)) => {
                        s.failed = true;
                        Some((Err(io::Error::other(e)), s))
                    }
                };
            }
            match frame {
                Some(Ok(f)) => {
                    if let Ok(d) = f.into_data() {
                        s.pending.extend_from_slice(&d);
                    }
                    let eof = false;
                    if let Some(at) = insertion_point(&s.pending, eof) {
                        s.injected = true;
                        let out = splice(&s.pending, at, &s.tag);
                        s.pending = Vec::new();
                        return Some((Ok(Frame::data(Bytes::from(out))), s));
                    }
                }
                Some(Err(e)) => {
                    s.failed = true;
                    return Some((Err(io::Error::other(e)), s));
                }
                None => {
                    s.injected = true;
                    let at = insertion_point(&s.pending, true).unwrap_or(SKIP);
                    let out = splice(&s.pending, at, &s.tag);
                    s.pending = Vec::new();
                    if out.is_empty() {
                        return None;
                    }
                    return Some((Ok(Frame::data(Bytes::from(out))), s));
                }
            }
        }
    });
    StreamBody::new(s).boxed()
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use std::io::Write;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const PAGE: &str = "<!doctype html><html><head><title>t</title></head><body>hi</body></html>";

    #[test]
    fn target_validation() {
        let t = parse_target("http://localhost:3000/a?b=1#x").unwrap();
        assert_eq!(
            (t.host.as_str(), t.port, t.path.as_str()),
            ("localhost", 3000, "/a?b=1")
        );
        assert_eq!(parse_target("http://127.0.0.1").unwrap().port, 80);
        assert_eq!(
            parse_target("http://[::1]:5173/").unwrap().connect_host(),
            "::1"
        );
        for bad in [
            "x",
            "",
            "https://localhost:3000",
            "http://example.com:3000",
            "http://localhost.evil.com:3000",
            "http://127.0.0.1.nip.io:3000",
            "http://user@localhost:3000",
            "http://localhost:0",
            "http://localhost:99999",
            "http://192.168.1.5:3000",
            "http://0.0.0.0:3000",
            "file:///etc/passwd",
            "http://localhost@evil.com:3000",
        ] {
            assert!(parse_target(bad).is_err(), "{bad} must be refused");
        }
    }

    #[test]
    fn redirects_point_back_at_the_proxy() {
        let t = parse_target("http://localhost:3000").unwrap();
        assert_eq!(
            rewrite_location("http://localhost:3000/login?x=1", &t, 50000),
            "http://127.0.0.1:50000/login?x=1"
        );
        assert_eq!(
            rewrite_location("http://127.0.0.1:3000", &t, 50000),
            "http://127.0.0.1:50000"
        );
        assert_eq!(rewrite_location("/relative", &t, 50000), "/relative");
        assert_eq!(
            rewrite_location("http://example.com/x", &t, 50000),
            "http://example.com/x"
        );
        assert_eq!(
            rewrite_location("http://localhost:4000/x", &t, 50000),
            "http://localhost:4000/x"
        );
    }

    #[test]
    fn mounted_addresses_stay_inside_the_preview() {
        let t = parse_target("http://localhost:3000").unwrap();
        let p = "/preview/abc";
        let moved = |loc: &str| rewrite_location_mounted(loc, &t, p);
        assert_eq!(
            moved("http://localhost:3000/login?x=1"),
            "/preview/abc/login?x=1"
        );
        assert_eq!(moved("http://127.0.0.1:3000"), "/preview/abc/");
        assert_eq!(moved("/relative"), "/preview/abc/relative");
        assert_eq!(moved("//cdn.example/x"), "//cdn.example/x");
        assert_eq!(moved("http://example.com/x"), "http://example.com/x");
        assert_eq!(moved("http://localhost:4000/x"), "http://localhost:4000/x");

        let (_tx, rx) = watch::channel(false);
        let ctx = Ctx {
            target: t,
            at: At::Path(p.into()),
            token: "k".into(),
            stop: rx,
        };
        assert_eq!(rewrite_request_url("null", &ctx), "http://localhost:3000");
        assert_eq!(
            rewrite_request_url("http://server:8080/preview/abc/page?q", &ctx),
            "http://localhost:3000/page?q"
        );
        assert_eq!(
            rewrite_request_url("http://server:8080/preview/abcd/page", &ctx),
            "http://server:8080/preview/abcd/page"
        );
        let tag = ctx.script_tag();
        assert!(
            tag.starts_with(
                r#"<script type="importmap">{"imports":{"/":"/preview/abc/","/preview/abc/":"/preview/abc/"}}</script><script>(()=>{const P="/preview/abc","#
            ),
            "{tag}"
        );
        assert!(
            tag.ends_with("<script src=\"/preview/abc/__kvistcode/preview-agent.js\"></script>"),
            "{tag}"
        );
        let html = br#"<link href="/a.css"><script type=module src='/src/main.tsx'></script><a href="/preview/abc/x">x</a><img src="//cdn/x.png"><img src="rel.png"><form action=/go><div style="background:url(/bg.png)">"#;
        assert_eq!(
            String::from_utf8(rebase(html, p, true)).unwrap(),
            r#"<link href="/preview/abc/a.css"><script type=module src='/preview/abc/src/main.tsx'></script><a href="/preview/abc/x">x</a><img src="//cdn/x.png"><img src="rel.png"><form action=/preview/abc/go><div style="background:url(/preview/abc/bg.png)">"#
        );
        let css = br#"a{b:url( "/f.woff2")}c{d:url(x.png)}e{src:url('/g.svg')}/* href="/x" */"#;
        assert_eq!(
            String::from_utf8(rebase(css, p, false)).unwrap(),
            r#"a{b:url( "/preview/abc/f.woff2")}c{d:url(x.png)}e{src:url('/preview/abc/g.svg')}/* href="/x" */"#
        );
        assert!(
            same_secret("abc", "abc") && !same_secret("abc", "abd") && !same_secret("ab", "abc")
        );
    }

    #[test]
    fn injection_points() {
        let tag = SCRIPT_TAG;
        let inj = |s: &str| String::from_utf8(inject_buffer(s.as_bytes(), tag)).unwrap();
        assert_eq!(
            inj("<!doctype html><HEAD class=a><title>x"),
            format!("<!doctype html><HEAD class=a>{tag}<title>x")
        );
        assert_eq!(inj("<html><body>x"), format!("<html>{tag}<body>x"));
        assert_eq!(
            inj("<!doctype html><header>x</header>"),
            "<!doctype html><header>x</header>"
        );
        assert_eq!(
            inj("<div>fragment</div>"),
            format!("{tag}<div>fragment</div>")
        );
        // `<head` split across chunks needs more data.
        assert_eq!(insertion_point(b"<!doctype html><he", false), None);
        assert_eq!(insertion_point(b"<!doctype html><head", false), None);
        assert_eq!(insertion_point(b"<!doctype html><head>", false), Some(21));
    }

    struct Up {
        port: u16,
    }

    fn gz(b: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(b).unwrap();
        e.finish().unwrap()
    }

    async fn upstream() -> Up {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (s, _) = l.accept().await.unwrap();
                tokio::spawn(async move {
                    let svc = service_fn(move |req: Request<Incoming>| async move {
                        let host = req
                            .headers()
                            .get("host")
                            .and_then(|h| h.to_str().ok())
                            .unwrap_or("")
                            .to_string();
                        let enc = req
                            .headers()
                            .get("accept-encoding")
                            .and_then(|h| h.to_str().ok())
                            .unwrap_or("")
                            .to_string();
                        let origin = req
                            .headers()
                            .get("origin")
                            .and_then(|h| h.to_str().ok())
                            .unwrap_or("")
                            .to_string();
                        let path = req.uri().path().to_string();
                        let body = req.into_body().collect().await.unwrap().to_bytes();
                        let mut r = Response::builder();
                        let out: Vec<u8> = match path.as_str() {
                            "/" => {
                                r = r
                                    .header("content-type", "text/html; charset=utf-8")
                                    .header("content-length", PAGE.len());
                                PAGE.as_bytes().to_vec()
                            }
                            "/gz" => {
                                r = r
                                    .header("content-type", "text/html")
                                    .header("content-encoding", "gzip");
                                gz(PAGE.as_bytes())
                            }
                            "/data.json" => {
                                r = r.header("content-type", "application/json");
                                b"{\"a\":1}".to_vec()
                            }
                            "/redir" => {
                                r = r.status(302).header(
                                    "location",
                                    format!(
                                        "http://localhost:{}/landed",
                                        host.rsplit(':').next().unwrap()
                                    ),
                                );
                                vec![]
                            }
                            _ => format!(
                                "host={host};enc={enc};origin={origin};body={}",
                                String::from_utf8_lossy(&body)
                            )
                            .into_bytes(),
                        };
                        Ok::<_, Infallible>(r.body(Full::new(Bytes::from(out))).unwrap())
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(s), svc)
                        .await;
                });
            }
        });
        Up { port }
    }

    /// Minimal HTTP/1.0 client: (status line, lowercase headers, body).
    async fn get(
        port: u16,
        host: &str,
        method: &str,
        path: &str,
        extra: &str,
        body: &str,
    ) -> (String, String, Vec<u8>) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let req = format!(
            "{method} {path} HTTP/1.0\r\nHost: {host}\r\n{extra}Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        s.write_all(req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        s.read_to_end(&mut buf).await.unwrap();
        let at = find(&buf, b"\r\n\r\n").expect("response head");
        let head = String::from_utf8_lossy(&buf[..at]).to_string();
        let (status, headers) = head.split_once("\r\n").unwrap_or((&head, ""));
        (
            status.to_string(),
            headers.to_ascii_lowercase(),
            buf[at + 4..].to_vec(),
        )
    }

    fn proxy_port(info: &ProxyInfo) -> u16 {
        info.url
            .split(':')
            .nth(2)
            .unwrap()
            .split('/')
            .next()
            .unwrap()
            .parse()
            .unwrap()
    }

    #[tokio::test]
    async fn injects_into_html_and_passes_everything_else_through() {
        let up = upstream().await;
        let proxies = PreviewProxies::default();
        let info = proxies
            .start("agent-inject", &format!("http://localhost:{}/", up.port))
            .await
            .unwrap();
        let p = proxy_port(&info);
        let own = format!("127.0.0.1:{p}");

        let (st, h, body) = get(p, &own, "GET", "/", "Accept-Encoding: gzip, br\r\n", "").await;
        assert!(st.contains("200"), "{st}");
        let body = String::from_utf8(body).unwrap();
        assert!(
            body.contains(&format!("<head>{SCRIPT_TAG}<title>")),
            "{body}"
        );
        assert!(
            !h.contains(&format!("content-length: {}", PAGE.len())),
            "length must be recomputed: {h}"
        );

        // gzip upstream (ignoring the identity request) is decoded, injected and served plain.
        let (_, h, body) = get(p, &own, "GET", "/gz", "", "").await;
        assert!(!h.contains("content-encoding"), "{h}");
        assert!(String::from_utf8(body).unwrap().contains(SCRIPT_TAG));

        // Non-HTML is untouched.
        let (_, h, body) = get(p, &own, "GET", "/data.json", "", "").await;
        assert_eq!(body, b"{\"a\":1}");
        assert!(h.contains("application/json"));

        // Request rewriting: Host is the dev server's, upstream is asked for identity, Origin follows,
        // bodies are forwarded.
        let (_, _, body) = get(
            p,
            &own,
            "POST",
            "/echo",
            &format!("Accept-Encoding: br\r\nOrigin: http://{own}\r\n"),
            "payload",
        )
        .await;
        let body = String::from_utf8(body).unwrap();
        assert_eq!(
            body,
            format!(
                "host=localhost:{};enc=identity;origin=http://localhost:{};body=payload",
                up.port, up.port
            )
        );

        // Redirects to the dev server come back through the proxy.
        let (st, h, _) = get(p, &own, "GET", "/redir", "", "").await;
        assert!(st.contains("302"));
        assert!(
            h.contains(&format!("location: http://127.0.0.1:{p}/landed")),
            "{h}"
        );

        // The agent script is served by the proxy itself.
        let (_, h, body) = get(p, &own, "GET", AGENT_PATH, "", "").await;
        assert!(h.contains("no-store") && body.len() > 1000);
        // ...bound to this session's secret: a page that only frames the proxy doesn't know it.
        let script = String::from_utf8(body).unwrap();
        assert!(
            script.contains(&info.token),
            "the agent must carry the session secret"
        );
        assert!(!script.contains(AGENT_KEY_PLACEHOLDER));

        // DNS rebinding: any other Host is refused.
        let (st, _, _) = get(p, "evil.example", "GET", "/", "", "").await;
        assert!(st.contains("403"), "{st}");

        proxies.stop("agent-inject", None);
    }

    #[tokio::test]
    async fn websocket_upgrades_pass_through() {
        // Upstream: a WebSocket echo server.
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                tokio::spawn(async move {
                    let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
                    while let Some(Ok(m)) = ws.next().await {
                        if m.is_text() {
                            ws.send(m).await.unwrap();
                        }
                    }
                });
            }
        });
        let proxies = PreviewProxies::default();
        let info = proxies
            .start("agent-ws", &format!("http://localhost:{up}/"))
            .await
            .unwrap();
        let p = proxy_port(&info);
        let (mut ws, resp) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{p}/hmr"))
            .await
            .unwrap();
        assert_eq!(resp.status(), 101);
        ws.send("ping".into()).await.unwrap();
        let echoed = ws.next().await.unwrap().unwrap();
        assert_eq!(echoed.into_text().unwrap().as_str(), "ping");
        proxies.stop("agent-ws", None);
    }

    #[tokio::test]
    async fn websocket_tunnels_end_when_the_proxy_stops() {
        // Upstream accepts a WebSocket and reports when its side of the socket closes.
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up = l.local_addr().unwrap().port();
        let (closed_tx, mut closed_rx) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                let closed_tx = closed_tx.clone();
                tokio::spawn(async move {
                    let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
                    while let Some(Ok(_)) = ws.next().await {}
                    let _ = closed_tx.send(());
                });
            }
        });
        let proxies = PreviewProxies::default();
        let info = proxies
            .start("agent-ws-stop", &format!("http://localhost:{up}/"))
            .await
            .unwrap();
        let p = proxy_port(&info);
        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{p}/hmr"))
            .await
            .unwrap();
        ws.send("hello".into()).await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(300), closed_rx.recv())
                .await
                .is_err(),
            "the tunnel stays open while the proxy runs"
        );
        proxies.stop("agent-ws-stop", None);
        // The upstream side must see the socket close even though the client never did.
        tokio::time::timeout(Duration::from_secs(5), closed_rx.recv())
            .await
            .expect("stopping the proxy ends its websocket tunnels")
            .unwrap();
        drop(ws);
    }

    #[tokio::test]
    async fn refuses_non_loopback_targets_and_stops_cleanly() {
        let proxies = PreviewProxies::default();
        for bad in [
            "http://example.com",
            "http://10.0.0.5:3000",
            "https://localhost:3000",
            "x",
        ] {
            assert!(proxies.start("a", bad).await.is_err());
        }
        assert!(
            proxies.0.lock().is_empty(),
            "a refused target must not leave a listener"
        );

        let up = upstream().await;
        let a = proxies
            .start("a", &format!("http://127.0.0.1:{}", up.port))
            .await
            .unwrap();
        // Same target: same proxy. A stale token can't stop the new session.
        let again = proxies
            .start("a", &format!("http://127.0.0.1:{}", up.port))
            .await
            .unwrap();
        assert_eq!(
            (a.url.clone(), a.token.clone()),
            (again.url.clone(), again.token.clone())
        );
        proxies.stop("a", Some("stale"));
        assert!(TcpStream::connect(("127.0.0.1", proxy_port(&a)))
            .await
            .is_ok());
        proxies.stop("a", Some(&a.token));
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            TcpStream::connect(("127.0.0.1", proxy_port(&a)))
                .await
                .is_err(),
            "stopped proxy must close its port"
        );
    }

    /// Manual: `KVISTCODE_PROXY_TARGET=http://localhost:5173 cargo test -p kvistcode-remote proxy_for_manual_checks -- --ignored --nocapture`
    /// The committed bundle must be rebuilt (`npm run build:preview-agent`) when the agent's commands change.
    #[test]
    fn bundled_agent_handles_page_commands() {
        for cmd in ["screenshot", "inspect", "ping", "history"] {
            assert!(
                AGENT_JS.contains(&format!("case`{cmd}`")),
                "preview-agent.js lacks the `{cmd}` command: rebuild it"
            );
        }
    }

    /// The bundle checks the parent's secret against a placeholder the proxy fills in per session.
    #[test]
    fn bundled_agent_has_the_key_placeholder() {
        assert!(
            AGENT_JS.contains(AGENT_KEY_PLACEHOLDER),
            "preview-agent.js lacks the key placeholder: rebuild it"
        );
        let a = agent_script("aaaa", None);
        let b = agent_script("bbbb", None);
        assert!(a.contains("aaaa") && !a.contains(AGENT_KEY_PLACEHOLDER));
        assert_ne!(a, b);
    }

    /// The address bar follows the page: the bundle must report location and history changes.
    #[test]
    fn bundled_agent_reports_navigation() {
        for needle in [
            "type:`nav`",
            "`pushState`",
            "`replaceState`",
            "`popstate`",
            "`hashchange`",
        ] {
            assert!(
                AGENT_JS.contains(needle),
                "preview-agent.js lacks {needle}: rebuild it"
            );
        }
    }

    /// On the server the agent knows the app by origin, so it is told the preview's address.
    #[test]
    fn mounted_agent_knows_its_address() {
        assert!(
            AGENT_JS.contains(AGENT_MOUNT_PLACEHOLDER),
            "preview-agent.js lacks the mount placeholder: rebuild it"
        );
        // The desktop's copy keeps the placeholder, which matches no page's path.
        assert_eq!(
            agent_script("k", None),
            AGENT_JS.replace(AGENT_KEY_PLACEHOLDER, "k")
        );
        let mounted = agent_script("k", Some("/preview/abc"));
        assert!(!mounted.contains(AGENT_MOUNT_PLACEHOLDER));
        assert!(mounted.contains("/preview/abc/"));
    }

    /// The headless server's routes, reduced to its previews: a port answering with `mounts`.
    async fn mount_server(mounts: Arc<Mounts>) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                let mounts = mounts.clone();
                tokio::spawn(async move {
                    let svc = service_fn(move |req| {
                        let mounts = mounts.clone();
                        async move {
                            Ok::<_, Infallible>(match mounts.handle(req).await {
                                Ok(r) => r,
                                Err(_) => text(StatusCode::NOT_FOUND, "a server route"),
                            })
                        }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(s), svc)
                        .with_upgrades()
                        .await;
                });
            }
        });
        port
    }

    /// What a dev server may answer with that acts on a whole origin, plus some that don't.
    const NOISY: &[(&str, &str)] = &[
        ("clear-site-data", "\"cache\", \"cookies\", \"storage\""),
        (
            "strict-transport-security",
            "max-age=31536000; includeSubDomains",
        ),
        ("alt-svc", "h3=\":443\""),
        ("nel", "{\"report_to\":\"x\",\"max_age\":1}"),
        ("report-to", "{\"group\":\"x\"}"),
        ("service-worker-allowed", "/"),
        ("set-cookie", "sid=1; Path=/; Domain=localhost; HttpOnly"),
        ("set-cookie", "pref=dark; path=/admin; SameSite=Lax"),
        ("set-cookie", "plain=1"),
        ("link", "</style.css>; rel=preload; as=style"),
        ("x-dev", "kept"),
    ];

    /// Header lines of a lowercased response head, as (name, value).
    fn lines(h: &str) -> Vec<(String, String)> {
        h.split("\r\n")
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect()
    }

    #[tokio::test]
    async fn mounted_previews_keep_origin_wide_headers_off_the_server() {
        // A dev server whose page answers with all of NOISY.
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                tokio::spawn(async move {
                    let svc = service_fn(|_req: Request<Incoming>| async {
                        let mut r = Response::builder().header("content-type", "text/html");
                        for (k, v) in NOISY {
                            r = r.header(*k, *v);
                        }
                        Ok::<_, Infallible>(r.body(Full::new(Bytes::from(PAGE))).unwrap())
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(s), svc)
                        .await;
                });
            }
        });
        // And one whose websocket handshake does.
        let wl = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_up = wl.local_addr().unwrap().port();
        tokio::spawn(async move {
            use tokio_tungstenite::tungstenite::handshake::server::{
                ErrorResponse, Request as WsReq, Response as WsRes,
            };
            while let Ok((s, _)) = wl.accept().await {
                tokio::spawn(async move {
                    let add = |_: &WsReq, mut res: WsRes| -> Result<WsRes, ErrorResponse> {
                        for (k, v) in NOISY {
                            res.headers_mut().append(*k, v.parse().unwrap());
                        }
                        Ok(res)
                    };
                    let mut ws = tokio_tungstenite::accept_hdr_async(s, add).await.unwrap();
                    while let Some(Ok(m)) = ws.next().await {
                        if m.is_text() {
                            ws.send(m).await.unwrap();
                        }
                    }
                });
            }
        });

        let mounts = Arc::new(Mounts::default());
        let server = mount_server(mounts.clone()).await;
        let info = mounts
            .start("agent-noisy", &format!("http://localhost:{up}/"), "device")
            .unwrap();
        let prefix = info.url.trim_end_matches('/').to_string();
        let (st, h, body) = get(server, "127.0.0.1", "GET", &info.url, "", "").await;
        assert!(st.contains("200"), "{st}");
        assert!(String::from_utf8_lossy(&body).contains("hi"));
        let check = |h: &str| {
            let got = lines(h);
            for name in ORIGIN_WIDE {
                assert!(
                    got.iter().all(|(k, _)| k != name),
                    "{name} reached the server's origin: {h}"
                );
            }
            let cookies: Vec<&str> = got
                .iter()
                .filter(|(k, _)| k == "set-cookie")
                .map(|(_, v)| v.as_str())
                .collect();
            assert_eq!(
                cookies,
                [
                    format!("sid=1; path={prefix}; httponly"),
                    format!("pref=dark; path={prefix}/admin; samesite=lax"),
                    "plain=1".to_string(),
                ],
                "{h}"
            );
            assert!(got.contains(&("x-dev".into(), "kept".into())), "{h}");
        };
        check(&h);
        assert!(lines(&h).iter().any(|(k, _)| k == "link"), "{h}");

        // The same over a websocket handshake (the 101 bypasses the usual response path).
        let ws_info = mounts
            .start(
                "agent-noisy-ws",
                &format!("http://localhost:{ws_up}/"),
                "device",
            )
            .unwrap();
        let ws_prefix = ws_info.url.trim_end_matches('/').to_string();
        let (mut ws, resp) =
            tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{server}{ws_prefix}/hmr"))
                .await
                .unwrap();
        assert_eq!(resp.status(), 101);
        let head: String = resp
            .headers()
            .iter()
            .map(|(k, v)| format!("{k}: {}\r\n", v.to_str().unwrap()))
            .collect::<String>()
            .to_ascii_lowercase()
            .replace(&ws_prefix, &prefix);
        check(&head);
        ws.send("ping".into()).await.unwrap();
        assert_eq!(
            ws.next()
                .await
                .unwrap()
                .unwrap()
                .into_text()
                .unwrap()
                .as_str(),
            "ping"
        );

        // The desktop proxy has its own origin: it passes them through as before.
        let proxies = PreviewProxies::default();
        let d = proxies
            .start("agent-noisy", &format!("http://localhost:{up}/"))
            .await
            .unwrap();
        let p = proxy_port(&d);
        let (_, h, _) = get(p, &format!("127.0.0.1:{p}"), "GET", "/", "", "").await;
        let got = lines(&h);
        for (k, v) in NOISY {
            let want = (k.to_string(), v.to_ascii_lowercase());
            assert!(got.contains(&want), "{k} must pass on the desktop: {h}");
        }
        proxies.stop("agent-noisy", None);
        mounts.stop_all();
    }

    /// A dev server written by hand: tells what `Origin` it saw, allows every origin (as Vite does),
    /// and answers `/switch` with a 101 nobody asked for.
    async fn raw_upstream() -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    while find(&buf, b"\r\n\r\n").is_none() {
                        match s.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let head = String::from_utf8_lossy(&buf).to_string();
                    let origin = head
                        .lines()
                        .find_map(|l| {
                            l.split_once(':')
                                .filter(|(k, _)| k.eq_ignore_ascii_case("origin"))
                                .map(|(_, v)| v.trim().to_string())
                        })
                        .unwrap_or_else(|| "none".into());
                    let res = if head.starts_with("GET /switch ") {
                        "HTTP/1.1 101 Switching Protocols\r\n\r\n<p>raw</p>".to_string()
                    } else {
                        let body = format!("origin={origin}");
                        format!(
                            "HTTP/1.1 200 OK\r\naccess-control-allow-origin: *\r\naccess-control-allow-credentials: true\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                            body.len()
                        )
                    };
                    let _ = s.write_all(res.as_bytes()).await;
                    let _ = s.shutdown().await;
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn mounted_previews_let_only_their_own_page_read_them() {
        let up = raw_upstream().await;
        let mounts = Arc::new(Mounts::default());
        let server = mount_server(mounts.clone()).await;
        let info = mounts
            .start("agent-cors", &format!("http://localhost:{up}/"), "device")
            .unwrap();
        let url = format!("{}data", info.url);
        let acao = |h: &str| {
            lines(h)
                .into_iter()
                .find(|(k, _)| k == "access-control-allow-origin")
                .map(|(_, v)| v)
        };

        // The page itself (an opaque origin): readable, and the dev server sees its own origin.
        let (st, h, body) = get(server, "127.0.0.1", "GET", &url, "Origin: null\r\n", "").await;
        assert!(st.contains("200"), "{st}");
        assert_eq!(acao(&h).as_deref(), Some("*"), "{h}");
        assert!(!h.contains("access-control-allow-credentials"), "{h}");
        assert!(lines(&h).contains(&("vary".into(), "origin".into())), "{h}");
        assert_eq!(body, format!("origin=http://localhost:{up}").as_bytes());

        // Another site that learned the address: no read access, and its origin reaches the dev
        // server as it is (so the dev server's own checks still see it).
        let (st, h, body) = get(
            server,
            "127.0.0.1",
            "GET",
            &url,
            "Origin: https://evil.example\r\n",
            "",
        )
        .await;
        assert!(st.contains("200"), "{st}");
        assert_eq!(acao(&h), None, "{h}");
        assert_eq!(body, b"origin=https://evil.example");
        let own = format!("http://127.0.0.1:{server}");
        let (_, _, body) = get(
            server,
            "127.0.0.1",
            "GET",
            &url,
            &format!("Origin: {own}\r\n"),
            "",
        )
        .await;
        assert_eq!(body, format!("origin={own}").as_bytes());

        // No `Origin` (a navigation): nothing to allow, still sandboxed.
        let (_, h, _) = get(server, "127.0.0.1", "GET", &url, "", "").await;
        assert_eq!(acao(&h), None, "{h}");
        assert!(h.contains(MOUNTED_CSP), "{h}");

        // Preflights: answered for the page only.
        let ask = "Access-Control-Request-Method: PUT\r\n";
        let (st, h, _) = get(
            server,
            "127.0.0.1",
            "OPTIONS",
            &url,
            &format!("Origin: null\r\n{ask}"),
            "",
        )
        .await;
        assert!(st.contains("204"), "{st}");
        assert_eq!(acao(&h).as_deref(), Some("*"), "{h}");
        let (_, h, _) = get(
            server,
            "127.0.0.1",
            "OPTIONS",
            &url,
            &format!("Origin: https://evil.example\r\n{ask}"),
            "",
        )
        .await;
        assert_eq!(acao(&h), None, "{h}");

        // A 101 to a plain request is no tunnel: it never goes out without the sandbox.
        let (st, h, body) = get(
            server,
            "127.0.0.1",
            "GET",
            &format!("{}switch", info.url),
            "",
            "",
        )
        .await;
        assert!(st.contains("502"), "{st}");
        assert!(h.contains(MOUNTED_CSP), "{h}");
        assert!(!String::from_utf8_lossy(&body).contains("raw"));
        mounts.stop_all();
    }

    /// runs a proxy in front of a real dev server and prints its URL (used to check Vite HMR).
    #[tokio::test]
    #[ignore]
    async fn proxy_for_manual_checks() {
        let target = std::env::var("KVISTCODE_PROXY_TARGET").expect("set KVISTCODE_PROXY_TARGET");
        let proxies = PreviewProxies::default();
        let info = proxies.start("manual", &target).await.unwrap();
        println!("PROXY {}", info.url);
        tokio::time::sleep(Duration::from_secs(90)).await;
        drop(proxies);
    }
}
