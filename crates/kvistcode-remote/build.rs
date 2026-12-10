use std::path::PathBuf;

/// Shown if the mobile companion (apps/remote) hasn't been built yet. Only allowed in
/// debug builds, or in release builds that explicitly opt in with
/// `KVISTCODE_ALLOW_MISSING_REMOTE=1`.
const PLACEHOLDER: &str = r#"<!doctype html><html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1"><title>Kvistcode</title>
<style>body{margin:0;min-height:100vh;display:grid;place-items:center;background:#0B0D10;color:#E6EAEF;
font:16px/1.5 system-ui,sans-serif;padding:24px;text-align:center}code{color:#4FC3F7}</style></head>
<body><div><h1>Kvistcode</h1><p>The mobile companion wasn't included in this build.<br>
Run <code>npm run build</code> in <code>apps/remote</code> and rebuild Kvistcode.</p></div></body></html>"#;

fn main() {
    embed_desktop_ui();
    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("remote.html");
    let built = manifest_dir.join("../../apps/remote/dist/index.html");
    println!("cargo:rerun-if-changed={}", built.display());
    println!("cargo:rerun-if-env-changed=KVISTCODE_ALLOW_MISSING_REMOTE");

    match std::fs::read(&built) {
        Ok(html) => std::fs::write(&out, html).expect("writing remote.html"),
        Err(e) => {
            // PROFILE is "release" for release and every profile inheriting from it.
            let release = std::env::var("PROFILE").as_deref() == Ok("release");
            let allow_missing =
                std::env::var("KVISTCODE_ALLOW_MISSING_REMOTE").as_deref() == Ok("1");
            if release && !allow_missing {
                panic!(
                    "the mobile companion is missing ({}: {e}). Build it with \
                     `npm ci && npm run build` in apps/remote, or set \
                     KVISTCODE_ALLOW_MISSING_REMOTE=1 to ship a placeholder page instead.",
                    built.display()
                );
            }
            println!(
                "cargo:warning=apps/remote/dist/index.html not found; embedding a placeholder \
                 mobile companion page"
            );
            std::fs::write(&out, PLACEHOLDER).expect("writing remote.html");
        }
    }
}

/// The desktop app's UI built for the browser (`npm run build:web` in apps/desktop →
/// apps/desktop/dist-web), embedded file by file for the headless server (feature
/// `desktop-ui`, which only `kvistcode-server` turns on, so the desktop app's binary doesn't
/// carry a second copy of its UI). Writes `desktop_ui.rs`: `FILES`, (path, bytes) pairs.
/// Missing build: the list stays empty (the server then serves only the phone app); release
/// builds refuse that unless `KVISTCODE_ALLOW_MISSING_DESKTOP_UI=1`.
fn embed_desktop_ui() {
    let manifest_dir =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("desktop_ui.rs");
    let dist = manifest_dir.join("../../apps/desktop/dist-web");
    println!("cargo:rerun-if-changed={}", dist.display());
    println!("cargo:rerun-if-env-changed=KVISTCODE_ALLOW_MISSING_DESKTOP_UI");

    let mut files = Vec::new();
    if std::env::var_os("CARGO_FEATURE_DESKTOP_UI").is_some() {
        if dist.join("index.html").is_file() {
            collect(&dist, &dist, &mut files);
            files.sort();
        } else {
            let release = std::env::var("PROFILE").as_deref() == Ok("release");
            let allow_missing =
                std::env::var("KVISTCODE_ALLOW_MISSING_DESKTOP_UI").as_deref() == Ok("1");
            if release && !allow_missing {
                panic!(
                    "the desktop web app is missing ({}). Build it with `npm ci && npm run \
                     build:web` in apps/desktop, or set KVISTCODE_ALLOW_MISSING_DESKTOP_UI=1 \
                     to serve only the phone app.",
                    dist.join("index.html").display()
                );
            }
            println!(
                "cargo:warning=apps/desktop/dist-web not found; the server won't serve the \
                 desktop web app"
            );
        }
    }
    let mut code = String::from("pub static FILES: &[(&str, &[u8])] = &[\n");
    for (rel, abs) in &files {
        code.push_str(&format!("    ({rel:?}, include_bytes!({abs:?})),\n"));
    }
    code.push_str("];\n");
    std::fs::write(&out, code).expect("writing desktop_ui.rs");
}

/// Every file under `dir`, as (path relative to `root` with `/` separators, absolute path).
fn collect(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<(String, String)>) {
    let entries = std::fs::read_dir(dir).expect("reading apps/desktop/dist-web");
    for entry in entries {
        let path = entry.expect("reading apps/desktop/dist-web").path();
        if path.is_dir() {
            collect(root, &path, out);
        } else {
            let rel = path.strip_prefix(root).expect("inside dist-web");
            let rel: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            let abs = path.canonicalize().unwrap_or_else(|_| path.clone());
            out.push((rel.join("/"), abs.to_string_lossy().into_owned()));
        }
    }
}
