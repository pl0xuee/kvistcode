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

/// Scripts only from this server (the build emits module files, no inline script). Styles
/// may be inline: React style props and the libraries' injected `<style>` need it, as in the
/// desktop app's own CSP. Frames only from this server: the Preview tab's `/preview/<cap>/`.
const CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
     img-src 'self' data: blob: https://cdn.agentclientprotocol.com; font-src 'self' data:; \
     connect-src 'self'; media-src 'self' data: blob:; object-src 'none'; frame-src 'self'; \
     manifest-src 'self'; base-uri 'self'; form-action 'none'; frame-ancestors 'none'";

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
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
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
    serve(&c, &path, &headers)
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
}
