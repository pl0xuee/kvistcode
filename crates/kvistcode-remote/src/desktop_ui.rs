//! The desktop app's own UI in the browser, for wide screens: served by the headless server
//! at `/desktop/` (built by `npm run build:web` in apps/desktop, embedded by build.rs with
//! the `desktop-ui` feature). It talks to `/api/invoke` and `/api/events?ui=desktop` with the
//! same device token the phone app uses. Phones keep the phone app at `/`, whose page sends
//! wide screens here (see `PICK_UI`).

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};

use crate::Ctx;

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/desktop_ui.rs"));
}

/// Scripts only from this server's `/desktop/` (the build emits module files there, no inline
/// script; see [`csp`]). Styles may be inline: React style props and the libraries' injected
/// `<style>` need it, as in the desktop app's own CSP. Frames only from this server: the Preview
/// tab's `/preview/<cap>/`.
const CSP: &str = "default-src 'self'; script-src __SCRIPTS__; style-src 'self' 'unsafe-inline'; \
     img-src 'self' data: blob: https://cdn.agentclientprotocol.com; font-src 'self' data:; \
     connect-src 'self'; media-src 'self' data: blob:; object-src 'none'; frame-src 'self'; \
     manifest-src 'self'; base-uri 'self'; form-action 'none'; frame-ancestors 'none'";

/// The page's CSP for a request to `host`. `'self'` would also match `/preview/<cap>/*.js`, a dev
/// server's files on this origin, so scripts are limited to `<host>/desktop/` (a CSP source needs
/// a host to carry a path; without a scheme it keeps the page's). The API only answers the hosts
/// it knows, so a `Host` that isn't a plain name or IPv4 address (CSP has no IPv6 sources) falls
/// back to `'self'`.
fn csp(host: Option<&str>) -> String {
    let plain = |h: &str| {
        !h.is_empty()
            && h.len() <= 255
            && h.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-' || b == b':')
            && h.split(':').count() <= 2
    };
    let scripts = match host.filter(|h| plain(h)) {
        Some(h) => format!("{}/desktop/", h.to_ascii_lowercase()),
        None => "'self'".to_string(),
    };
    CSP.replace("__SCRIPTS__", &scripts)
}

/// Runs first in the phone app's page on the headless server: a wide screen goes to the
/// desktop UI, unless the person picked the phone view (`?ui=phone`, remembered in
/// `kvistcode.webUi`). Share links (`#token=`) stay: the phone app is what shows them.
pub(crate) const PICK_UI: &str = r#"<script>(function(){try{var k="kvistcode.webUi",q=new URLSearchParams(location.search).get("ui");if(q==="phone"||q==="desktop")localStorage.setItem(k,q);var p=localStorage.getItem(k);if(/[#&?\/]token=/.test(location.hash))return;if(p==="desktop"||(p!=="phone"&&window.innerWidth>=1024))location.replace("/desktop/"+location.hash)}catch(e){}})()</script>"#;

/// Whether this build carries the desktop UI.
pub(crate) fn available() -> bool {
    !embedded::FILES.is_empty()
}

fn find(path: &str) -> Option<&'static [u8]> {
    embedded::FILES
        .binary_search_by(|(p, _)| (*p).cmp(path))
        .ok()
        .map(|i| embedded::FILES[i].1)
}

fn content_type(path: &str) -> &'static str {
    match path.rsplit_once('.').map(|(_, ext)| ext) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("wasm") => "application/wasm",
        Some("txt") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn etag(bytes: &[u8]) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut h);
    format!("\"{:016x}\"", h.finish())
}

fn serve(c: &Ctx, path: &str, headers: &HeaderMap) -> Response {
    // The desktop app's own phone server only ever serves the phone app.
    let headless = c.remote.headless.load(std::sync::atomic::Ordering::SeqCst);
    let Some(bytes) = find(path).filter(|_| headless) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    // Hashed file names change with their content: cached for good. Anything else is
    // revalidated (a cheap 304), so a new server version shows up right away.
    let immutable = path.starts_with("assets/");
    let tag = etag(bytes);
    let mut res = if !immutable
        && headers
            .get(header::IF_NONE_MATCH)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.split(',').any(|t| t.trim() == tag))
    {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        ([(header::CONTENT_TYPE, content_type(path))], bytes).into_response()
    };
    let h = res.headers_mut();
    h.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(if immutable {
            "public, max-age=31536000, immutable"
        } else {
            "no-cache"
        }),
    );
    if !immutable {
        if let Ok(v) = HeaderValue::from_str(&tag) {
            h.insert(header::ETAG, v);
        }
    }
    let host = headers.get(header::HOST).and_then(|v| v.to_str().ok());
    if let Ok(v) = HeaderValue::from_str(&csp(host)) {
        h.insert(header::CONTENT_SECURITY_POLICY, v);
    }
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    res
}

/// `/desktop/` and `/desktop/index.html`.
pub(crate) async fn index(State(c): State<Ctx>, headers: HeaderMap) -> Response {
    serve(&c, "index.html", &headers)
}

/// `/desktop/{*path}`: the build's other files.
pub(crate) async fn file(
    State(c): State<Ctx>,
    Path(path): Path<String>,
    headers: HeaderMap,
) -> Response {
    if path == ARTIFACT_PAGE {
        if !c.remote.headless.load(std::sync::atomic::Ordering::SeqCst) {
            return StatusCode::NOT_FOUND.into_response();
        }
        return artifact_page();
    }
    serve(&c, &path, &headers)
}

/// The frame for HTML/SVG previews of code blocks (`artifactSrc` in apps/desktop/src/lib/artifact.ts),
/// the browser's stand-in for the desktop app's `kvartifact:` scheme. A `data:` or `srcdoc` frame
/// would inherit the page's CSP, which forbids inline scripts, so a preview could never run
/// anything; this page carries the previews' own CSP instead (no network at all, inline script
/// and style). The document travels in the URL fragment, which never reaches the server; the
/// script below writes it in. The frame stays `sandbox="allow-scripts"` (opaque origin: no
/// token, no storage of this site).
const ARTIFACT_PAGE: &str = "artifact.html";

/// `ARTIFACT_CSP` in artifact.ts (and the desktop app's `artifact_protocol.rs`), framed by this
/// server's pages only. `sandbox` gives the page an opaque origin even when a link opens it
/// on its own (outside the frame's sandbox): otherwise a crafted fragment would run as this
/// site and could read the paired token from its storage.
const ARTIFACT_CSP: &str = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; \
     img-src data: blob:; font-src data:; media-src data: blob:; base-uri 'none'; form-action 'none'; \
     sandbox allow-scripts; frame-ancestors 'self'";

/// Decodes the fragment (base64url of UTF-8) and replaces this document with it, after the parse
/// so `document.open` starts a fresh one (the CSP above stays with it).
const ARTIFACT_HTML: &str = r#"<!doctype html><meta charset="utf-8"><script>setTimeout(function(){try{var h=location.hash.slice(1).replace(/-/g,"+").replace(/_/g,"/");if(!h)return;var b=atob(h+"===".slice((h.length+3)%4)),u=new Uint8Array(b.length);for(var i=0;i<b.length;i++)u[i]=b.charCodeAt(i);var d=new TextDecoder().decode(u);document.open();document.write(d);document.close()}catch(e){}},0)</script>"#;

fn artifact_page() -> Response {
    let mut res = (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        ARTIFACT_HTML,
    )
        .into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(ARTIFACT_CSP),
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    res
}

/// `/desktop` → `/desktop/` (relative asset URLs need the slash).
pub(crate) async fn redirect() -> Redirect {
    Redirect::permanent("/desktop/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_types() {
        assert_eq!(content_type("index.html"), "text/html; charset=utf-8");
        assert_eq!(
            content_type("assets/index-abc.js"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(content_type("assets/x.woff2"), "font/woff2");
        assert_eq!(content_type("weird"), "application/octet-stream");
    }

    #[test]
    fn embedded_files_are_sorted_for_lookup() {
        assert!(embedded::FILES.windows(2).all(|w| w[0].0 < w[1].0));
        if available() {
            assert!(find("index.html").is_some());
        }
        assert!(find("../Cargo.toml").is_none());
    }

    #[test]
    fn scripts_come_only_from_the_desktop_ui_not_from_previews() {
        let script_src = |host: Option<&str>| {
            let c = csp(host);
            let s = c
                .split("; ")
                .find(|d| d.starts_with("script-src "))
                .unwrap();
            s.to_string()
        };
        assert_eq!(
            script_src(Some("myserver.tail1234.ts.net")),
            "script-src myserver.tail1234.ts.net/desktop/"
        );
        assert_eq!(
            script_src(Some("127.0.0.1:47821")),
            "script-src 127.0.0.1:47821/desktop/"
        );
        assert_eq!(
            script_src(Some("LocalHost:47821")),
            "script-src localhost:47821/desktop/"
        );
        // Nothing a CSP could misread: IPv6, wildcards, extra sources, quotes.
        for odd in [
            "[::1]:47821",
            "*",
            "a b",
            "a;b",
            "'self'",
            "a/b",
            "",
            "a:1:2",
        ] {
            assert_eq!(script_src(Some(odd)), "script-src 'self'", "{odd}");
        }
        assert_eq!(script_src(None), "script-src 'self'");
        assert!(!csp(Some("h")).contains("__SCRIPTS__"));
    }

    #[test]
    fn the_artifact_frame_carries_its_own_csp() {
        let res = artifact_page();
        assert_eq!(res.status(), StatusCode::OK);
        let h = res.headers();
        let csp = h[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        // Inline scripts run, nothing reaches the network, only this server may frame it.
        assert!(csp.starts_with("default-src 'none'; script-src 'unsafe-inline';"));
        assert!(!csp.contains("connect-src"));
        assert!(csp.ends_with("frame-ancestors 'self'"));
        // Opened on its own (a link), it still runs without this site's origin and storage.
        assert!(csp.contains("; sandbox allow-scripts;"));
        assert!(!csp.contains("allow-same-origin"));
        assert!(h.get(header::X_FRAME_OPTIONS).is_none());
        // The document comes from the fragment, never from the request.
        assert!(ARTIFACT_HTML.contains("location.hash"));
    }
}
