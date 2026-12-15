//! The web app's folder picker for "New agent": lists the folders in a folder on this
//! computer and creates a missing one. Owner only (a share link is a read-only view of
//! one conversation). A paired device can already start an agent in any folder, so this
//! adds no power; it only lists folder names, never files.

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use axum::extract::{ConnectInfo, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::Json;
use kvistcode_core::providers::{expand_home, home_dir};
use kvistcode_core::Core;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{owner, ApiError, Ctx, Peer};
use crate::commands::projects::{data_paths, CREDENTIAL_PATHS};

/// Folders listed at most; a bigger folder says it was cut short.
const MAX_ENTRIES: usize = 500;

#[derive(Deserialize, Default)]
pub(super) struct ListQuery {
    #[serde(default)]
    path: Option<String>,
    /// "1" also lists folders whose name starts with a dot.
    #[serde(default)]
    hidden: Option<String>,
}

/// `GET /api/folders?path=<p>[&hidden=1]`: the folders in `p` (default: the home folder).
pub(super) async fn list(
    State(c): State<Ctx>,
    ConnectInfo(peer): Peer,
    headers: HeaderMap,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>, ApiError> {
    owner(&c.auth(&peer, &headers)?)?;
    let hidden = matches!(q.hidden.as_deref(), Some("1" | "true"));
    list_dirs(q.path, hidden).await.map(Json)
}

/// The folders in `path` (the home folder when it is missing or empty), hidden ones too
/// with `hidden`. Shared by `GET /api/folders` and the desktop web app's `list_dirs`.
pub(crate) async fn list_dirs(path: Option<String>, hidden: bool) -> Result<Value, ApiError> {
    let path = match path.as_deref().map(str::trim).filter(|p| !p.is_empty()) {
        Some(p) => absolute(p)?,
        None => home_dir().ok_or_else(|| {
            ApiError(
                StatusCode::BAD_REQUEST,
                "This computer has no home folder set.".into(),
            )
        })?,
    };
    blocking(move || listing(&path, hidden)).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CreateBody {
    path: String,
}

/// `POST /api/folders` `{ path }`: creates the folder (and any missing parents), then
/// answers like `list` does for it.
pub(super) async fn create(
    State(c): State<Ctx>,
    ConnectInfo(peer): Peer,
    headers: HeaderMap,
    Json(body): Json<CreateBody>,
) -> Result<Json<Value>, ApiError> {
    let (scope, token) = c.remote.authorize(c.epoch, peer.ip(), &headers)?;
    owner(&scope)?;
    let full = c.remote.device_level(&token) == Some(crate::DeviceLevel::Full);
    create_dir(&c.remote.core(), body.path, !full)
        .await
        .map(Json)
}

/// Creates the folder `path` (and any missing parents), then lists it. Shared by
/// `POST /api/folders` and the desktop web app's `create_dir`. When `restricted`, new
/// folders go inside the home folder only, none of them may be hidden (a name starting with
/// a dot), and none may go where keys or `core`'s data are kept, so a device can't plant
/// something like `~/.ssh/authorized_keys` as a folder.
pub(crate) async fn create_dir(
    core: &Core,
    path: String,
    restricted: bool,
) -> Result<Value, ApiError> {
    let path = absolute(path.trim())?;
    let data_dir = core.data_dir().to_path_buf();
    blocking(move || {
        if path.exists() && !path.is_dir() {
            return Err(not_a_folder());
        }
        if restricted {
            check_creatable(&path, &data_dir, false)?;
        }
        std::fs::create_dir_all(&path).map_err(|e| match e.kind() {
            ErrorKind::PermissionDenied => ApiError(
                StatusCode::FORBIDDEN,
                "Kvistcode isn't allowed to create a folder there.".into(),
            ),
            _ => ApiError(
                StatusCode::BAD_REQUEST,
                "Couldn't create this folder.".into(),
            ),
        })?;
        listing(&path, false)
    })
    .await
}

/// Where a device that may only make folders as `create_dir` does may put a new project
/// (`<parent>/<name>`, see `create_project`): `parent` with `~` expanded and `..` resolved (so
/// the folder made is the one checked), or why not. An existing empty folder that would
/// become the project follows the same rules, as git is set up in it.
pub(crate) async fn creatable_project_parent(
    core: &Core,
    parent: &str,
    name: &str,
) -> Result<String, ApiError> {
    let parent = absolute(parent.trim())?;
    let name = name.trim().to_string();
    let data_dir = core.data_dir().to_path_buf();
    blocking(move || {
        check_creatable(&parent.join(name), &data_dir, true)?;
        Ok(shown(&parent))
    })
    .await
}

/// Where missing folders may be created: the home folder (and, in tests, the temp folder).
fn creatable_roots() -> Vec<PathBuf> {
    #[allow(unused_mut)]
    let mut roots: Vec<PathBuf> = home_dir().into_iter().collect();
    #[cfg(test)]
    roots.push(std::env::temp_dir());
    roots
        .into_iter()
        .filter_map(|r| std::fs::canonicalize(r).ok())
        .collect()
}

/// Refuses to create `path` when a folder it would create is hidden, when the part of it
/// that exists (links followed) is outside [`creatable_roots`], or when it would go where
/// keys and logins or Kvistcode's data (`data_dir`, and the apps' default data folders) are
/// kept (an existing `~/.ssh` would otherwise take an `authorized_keys` folder). With
/// `filled`, `path` itself is checked even when it exists: a new project fills it.
fn check_creatable(path: &Path, data_dir: &Path, filled: bool) -> Result<(), ApiError> {
    check_creatable_in(path, &creatable_roots(), data_dir, filled)
}

/// [`check_creatable`] with the roots given (canonical paths).
fn check_creatable_in(
    path: &Path,
    roots: &[PathBuf],
    data_dir: &Path,
    filled: bool,
) -> Result<(), ApiError> {
    let mut existing = path;
    let mut new_parts = Vec::new();
    while std::fs::symlink_metadata(existing).is_err() {
        let (Some(name), Some(parent)) = (existing.file_name(), existing.parent()) else {
            break;
        };
        new_parts.push(name);
        existing = parent;
    }
    if new_parts.is_empty() && !filled {
        return Ok(());
    }
    if new_parts
        .iter()
        .any(|n| n.to_string_lossy().starts_with('.'))
    {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "A new folder's name can't start with a dot.".into(),
        ));
    }
    let inside = std::fs::canonicalize(existing)
        .ok()
        .filter(|real| roots.iter().any(|root| real.starts_with(root)));
    let Some(real) = inside else {
        let what = if new_parts.is_empty() {
            "New projects"
        } else {
            "New folders"
        };
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            format!("{what} can only be created inside the home folder."),
        ));
    };
    let target = new_parts.iter().rev().fold(real, |p, n| p.join(n));
    let mut kept = vec![data_dir.to_path_buf()];
    for root in roots {
        kept.extend(CREDENTIAL_PATHS.iter().map(|rel| root.join(rel)));
        kept.extend(data_paths(root));
    }
    // Each place as named and with links followed: `~/.ssh` may lead into a dotfiles folder,
    // where `target` (links followed too) is then.
    if kept
        .iter()
        .any(|k| within(&target, k) || within(&target, &resolved(k)))
    {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "New folders can't go where keys, logins or Kvistcode's data are kept.".into(),
        ));
    }
    Ok(())
}

/// `path` with the part of it that exists resolved (links followed), the rest as written.
fn resolved(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut at = path;
    loop {
        if let Ok(real) = std::fs::canonicalize(at) {
            return rest.iter().rev().fold(real, |p, n| p.join(n));
        }
        let (Some(name), Some(parent)) = (at.file_name(), at.parent()) else {
            return path.to_path_buf();
        };
        rest.push(name);
        at = parent;
    }
}

/// Whether `path` is `base` or inside it, telling names apart as this system's folders do.
fn within(path: &Path, base: &Path) -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        within_folded(path, base, cfg!(windows))
    } else {
        path.starts_with(base)
    }
}

/// [`within`] for folders that ignore case (macOS, Windows). Windows also drops the dots
/// and spaces at the end of a name and takes `name:stream` (`x::$INDEX_ALLOCATION` makes a
/// folder `x`) as `name`.
fn within_folded(path: &Path, base: &Path, windows: bool) -> bool {
    let fold = |c: Component| {
        let name = c.as_os_str().to_string_lossy();
        let mut name: &str = &name;
        if windows && matches!(c, Component::Normal(_)) {
            name = name.split(':').next().unwrap_or(name);
            name = name.trim_end_matches(['.', ' ']);
        }
        // Upper then lower case, so `ſ` and the Kelvin sign match `s` and `k` as they do there.
        name.to_uppercase().to_lowercase()
    };
    let mut path = path.components().map(fold);
    base.components().map(fold).all(|b| path.next() == Some(b))
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f).await.map_err(|_| {
        ApiError(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Couldn't read the folder.".into(),
        )
    })?
}

/// `~` expanded, `.` and `..` resolved; relative paths are refused.
fn absolute(p: &str) -> Result<PathBuf, ApiError> {
    let path = expand_home(p);
    if p.is_empty() || !path.is_absolute() {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Enter the full path of a folder.".into(),
        ));
    }
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    Ok(out)
}

fn not_a_folder() -> ApiError {
    ApiError(
        StatusCode::BAD_REQUEST,
        "That is a file, not a folder.".into(),
    )
}

/// An I/O error as the person sees it: what went wrong, not the system's wording.
fn unreadable(e: std::io::Error) -> ApiError {
    match e.kind() {
        ErrorKind::PermissionDenied => ApiError(
            StatusCode::FORBIDDEN,
            "Kvistcode isn't allowed to open this folder.".into(),
        ),
        _ => ApiError(StatusCode::BAD_REQUEST, "Couldn't read this folder.".into()),
    }
}

pub(crate) fn shown(p: &Path) -> String {
    let s = p.to_string_lossy().into_owned();
    // Windows: `canonicalize` gives the `\\?\` form, which nobody types.
    if cfg!(windows) {
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{rest}");
        }
        if let Some(rest) = s.strip_prefix(r"\\?\") {
            return rest.to_string();
        }
    }
    s
}

/// What the picker shows for `path`: its folders, or `exists: false` so it can offer to
/// create it.
fn listing(path: &Path, hidden: bool) -> Result<Value, ApiError> {
    let home = home_dir().map(|h| shown(&h));
    let real = match std::fs::canonicalize(path) {
        Ok(real) => real,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Ok(json!({
                "path": shown(path),
                "parent": path.parent().map(shown),
                "home": home,
                "exists": false,
                "entries": [],
                "truncated": false,
            }))
        }
        Err(e) => return Err(unreadable(e)),
    };
    if !real.is_dir() {
        return Err(not_a_folder());
    }
    let read = std::fs::read_dir(&real).map_err(unreadable)?;
    let mut names: Vec<String> = read
        .flatten()
        .filter(|e| {
            // A link to a folder counts as a folder; files never show.
            e.file_type().is_ok_and(|t| {
                t.is_dir()
                    || (t.is_symlink() && std::fs::metadata(e.path()).is_ok_and(|m| m.is_dir()))
            })
        })
        // Names that aren't text can't be typed or sent back, so they're left out.
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| hidden || !n.starts_with('.'))
        .collect();
    names.sort_by(|a, b| a.to_lowercase().cmp(&b.to_lowercase()).then(a.cmp(b)));
    let truncated = names.len() > MAX_ENTRIES;
    names.truncate(MAX_ENTRIES);
    let entries: Vec<Value> = names
        .into_iter()
        .map(|name| {
            let p = real.join(&name);
            let git = p.join(".git").exists();
            json!({ "name": name, "path": shown(&p), "isGitRepo": git })
        })
        .collect();
    Ok(json!({
        "path": shown(&real),
        "parent": real.parent().map(shown),
        "home": home,
        "exists": true,
        "entries": entries,
        "truncated": truncated,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Arc;
    use std::time::Duration;

    use kvistcode_core::{now_ms, Core, EventSink, KvistcodeEvent, RemoteSettings};

    use crate::{hash_token, new_token, Remote, Share};

    struct Quiet;
    impl EventSink for Quiet {
        fn emit(&self, _: KvistcodeEvent) {}
    }

    struct Rig {
        core: Core,
        remote: Arc<Remote>,
        base: String,
        owner: String,
        dir: PathBuf,
    }

    async fn rig() -> Rig {
        let dir = std::env::temp_dir().join(format!("kvistcode-folders-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("data")).unwrap();
        let core = Core::open(dir.join("data"), Arc::new(Quiet)).unwrap();
        let remote = Remote::new(
            core.clone(),
            "0.0.0".into(),
            dir.join("data"),
            tokio::runtime::Handle::current(),
        );
        let mut port = 0;
        for _ in 0..5 {
            port = std::net::TcpListener::bind("127.0.0.1:0")
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            remote
                .apply(&RemoteSettings {
                    enabled: true,
                    lan: false,
                    port,
                    ..Default::default()
                })
                .await;
            if remote.status().running {
                break;
            }
        }
        assert!(remote.status().running, "{:?}", remote.status().error);
        let owner = remote.add_device("Pixel").unwrap();
        Rig {
            core,
            remote,
            base: format!("http://127.0.0.1:{port}"),
            owner,
            dir,
        }
    }

    impl Rig {
        async fn call(
            &self,
            method: &'static str,
            path: &str,
            token: Option<&str>,
            body: Option<Value>,
        ) -> (u16, Value) {
            let url = format!("{}{path}", self.base);
            let auth = token.map(|t| format!("Bearer {t}"));
            tokio::task::spawn_blocking(move || {
                let agent = ureq::Agent::new_with_config(
                    ureq::Agent::config_builder()
                        .http_status_as_error(false)
                        .timeout_global(Some(Duration::from_secs(20)))
                        .build(),
                );
                let mut res = if method == "GET" {
                    let mut req = agent.get(&url);
                    if let Some(a) = &auth {
                        req = req.header("Authorization", a);
                    }
                    req.call().unwrap()
                } else {
                    let mut req = agent.post(&url);
                    if let Some(a) = &auth {
                        req = req.header("Authorization", a);
                    }
                    let body = serde_json::to_vec(&body.unwrap_or(json!({}))).unwrap();
                    req.header("Content-Type", "application/json")
                        .send(&body[..])
                        .unwrap()
                };
                let text = res.body_mut().read_to_string().unwrap_or_default();
                (
                    res.status().as_u16(),
                    serde_json::from_str(&text).unwrap_or(Value::Null),
                )
            })
            .await
            .unwrap()
        }

        /// A read-only link (to an agent that needn't exist: the scope is all that counts).
        fn viewer(&self) -> String {
            let token = new_token();
            self.remote.tokens.lock().shares.push(Share {
                token: String::new(),
                token_hash: hash_token(&token),
                agent_id: "a1".into(),
                created_at: now_ms(),
                expires_at: now_ms() + 3_600_000,
            });
            token
        }

        async fn finish(self) {
            self.core.shutdown().await;
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn q(p: &Path) -> String {
        url_escape(&p.to_string_lossy())
    }

    fn url_escape(s: &str) -> String {
        s.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect()
    }

    fn names(v: &Value) -> Vec<&str> {
        v["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect()
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn folders_are_listed_without_files_or_hidden_ones() {
        let rig = rig().await;
        let tree = rig.dir.join("tree");
        for d in ["beta", "Alpha", "repo/.git", ".hidden"] {
            std::fs::create_dir_all(tree.join(d)).unwrap();
        }
        std::fs::write(tree.join("notes.txt"), "x").unwrap();
        let owner = rig.owner.clone();

        let (code, v) = rig
            .call(
                "GET",
                &format!("/api/folders?path={}", q(&tree)),
                Some(&owner),
                None,
            )
            .await;
        assert_eq!(code, 200, "{v}");
        let real = std::fs::canonicalize(&tree).unwrap();
        assert_eq!(v["path"], shown(&real));
        assert_eq!(v["parent"], shown(real.parent().unwrap()));
        assert_eq!(v["exists"], true);
        assert_eq!(v["truncated"], false);
        assert_eq!(
            names(&v),
            ["Alpha", "beta", "repo"],
            "sorted, no file, no dot folder"
        );
        let entries = v["entries"].as_array().unwrap();
        assert_eq!(entries[2]["isGitRepo"], true);
        assert_eq!(entries[0]["isGitRepo"], false);
        assert_eq!(entries[0]["path"], shown(&real.join("Alpha")));

        let (_, v) = rig
            .call(
                "GET",
                &format!("/api/folders?path={}&hidden=1", q(&tree)),
                Some(&owner),
                None,
            )
            .await;
        assert_eq!(names(&v), [".hidden", "Alpha", "beta", "repo"]);

        // `..` is resolved; a missing folder says so, with its parent.
        let (code, v) = rig
            .call(
                "GET",
                &format!("/api/folders?path={}", q(&tree.join("beta/../nope"))),
                Some(&owner),
                None,
            )
            .await;
        assert_eq!(code, 200, "{v}");
        assert_eq!(v["exists"], false);
        assert_eq!(v["path"], shown(&tree.join("nope")));
        assert_eq!(v["parent"], shown(&tree));

        // A file isn't a folder; a relative path is refused.
        let (code, _) = rig
            .call(
                "GET",
                &format!("/api/folders?path={}", q(&tree.join("notes.txt"))),
                Some(&owner),
                None,
            )
            .await;
        assert_eq!(code, 400);
        let (code, _) = rig
            .call("GET", "/api/folders?path=code%2Fx", Some(&owner), None)
            .await;
        assert_eq!(code, 400);
        rig.finish().await;
    }

    /// (Without reading the real home folder: only the path is worked out.)
    #[test]
    fn home_is_expanded_and_dots_resolved() {
        if let Some(home) = home_dir() {
            assert_eq!(
                absolute("~").unwrap(),
                absolute(&home.to_string_lossy()).unwrap()
            );
            assert_eq!(
                absolute("~/code/./a/../b").unwrap(),
                absolute(&home.join("code").join("b").to_string_lossy()).unwrap()
            );
        }
        assert!(absolute("code/x").is_err());
        assert!(absolute("").is_err());
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_link_to_a_folder_is_a_folder() {
        let rig = rig().await;
        let tree = rig.dir.join("tree");
        std::fs::create_dir_all(tree.join("real")).unwrap();
        std::fs::write(tree.join("file"), "x").unwrap();
        std::os::unix::fs::symlink(tree.join("real"), tree.join("linked")).unwrap();
        std::os::unix::fs::symlink(tree.join("file"), tree.join("file-link")).unwrap();
        std::os::unix::fs::symlink(tree.join("gone"), tree.join("dangling")).unwrap();
        let owner = rig.owner.clone();
        let (code, v) = rig
            .call(
                "GET",
                &format!("/api/folders?path={}", q(&tree)),
                Some(&owner),
                None,
            )
            .await;
        assert_eq!(code, 200, "{v}");
        assert_eq!(names(&v), ["linked", "real"]);
        rig.finish().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_missing_folder_can_be_created() {
        let rig = rig().await;
        let owner = rig.owner.clone();
        let new = rig.dir.join("code").join("new-project");
        let (code, v) = rig
            .call(
                "POST",
                "/api/folders",
                Some(&owner),
                Some(json!({ "path": new.to_string_lossy() })),
            )
            .await;
        assert_eq!(code, 200, "{v}");
        assert!(new.is_dir());
        assert_eq!(v["exists"], true);
        assert_eq!(v["path"], shown(&std::fs::canonicalize(&new).unwrap()));
        assert_eq!(names(&v), Vec::<&str>::new());

        // Again: already there, same answer.
        let (code, _) = rig
            .call(
                "POST",
                "/api/folders",
                Some(&owner),
                Some(json!({ "path": new.to_string_lossy() })),
            )
            .await;
        assert_eq!(code, 200);

        // Relative paths and files are refused.
        let (code, v) = rig
            .call(
                "POST",
                "/api/folders",
                Some(&owner),
                Some(json!({ "path": "relative/dir" })),
            )
            .await;
        assert_eq!(code, 400, "{v}");
        assert!(!rig.dir.join("relative").exists());
        std::fs::write(rig.dir.join("file"), "x").unwrap();
        let (code, _) = rig
            .call(
                "POST",
                "/api/folders",
                Some(&owner),
                Some(json!({ "path": rig.dir.join("file").to_string_lossy() })),
            )
            .await;
        assert_eq!(code, 400);
        rig.finish().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn share_links_and_strangers_get_no_folders() {
        let rig = rig().await;
        let viewer = rig.viewer();
        let path = format!("/api/folders?path={}", q(&rig.dir));
        assert_eq!(rig.call("GET", &path, None, None).await.0, 401);
        assert_eq!(rig.call("GET", &path, Some(&viewer), None).await.0, 403);
        let new = rig.dir.join("by-viewer");
        let body = json!({ "path": new.to_string_lossy() });
        assert_eq!(
            rig.call("POST", "/api/folders", None, Some(body.clone()))
                .await
                .0,
            401
        );
        assert_eq!(
            rig.call("POST", "/api/folders", Some(&viewer), Some(body))
                .await
                .0,
            403
        );
        assert!(!new.exists());
        rig.finish().await;
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_folder_is_a_plain_error() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("kvistcode-folders-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("locked")).unwrap();
        std::fs::set_permissions(dir.join("locked"), std::fs::Permissions::from_mode(0o000))
            .unwrap();
        let result = listing(&dir.join("locked"), false);
        std::fs::set_permissions(dir.join("locked"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        // Root can read anything; then there is nothing to check.
        if let Err(ApiError(code, msg)) = result {
            assert_eq!(code, StatusCode::FORBIDDEN);
            assert!(!msg.contains(dir.to_string_lossy().as_ref()), "{msg}");
        }
    }

    #[test]
    fn many_folders_are_cut_short() {
        let dir = std::env::temp_dir().join(format!("kvistcode-folders-{}", uuid::Uuid::new_v4()));
        for i in 0..MAX_ENTRIES + 3 {
            std::fs::create_dir_all(dir.join(format!("d{i:04}"))).unwrap();
        }
        let v = listing(&dir, false).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(v["entries"].as_array().unwrap().len(), MAX_ENTRIES);
        assert_eq!(v["truncated"], true);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn hidden_or_outside_folders_are_not_created() {
        let rig = rig().await;
        let owner = rig.owner.clone();
        let create = |p: PathBuf| json!({ "path": p.to_string_lossy() });
        // A hidden folder anywhere along the new part is refused.
        for p in [
            rig.dir.join(".ssh").join("authorized_keys"),
            rig.dir.join("code").join(".hidden"),
        ] {
            let (code, v) = rig
                .call(
                    "POST",
                    "/api/folders",
                    Some(&owner),
                    Some(create(p.clone())),
                )
                .await;
            assert_eq!(code, 400, "{v}");
            assert!(!p.exists());
        }
        assert!(!rig.dir.join(".ssh").exists() && !rig.dir.join("code").exists());
        // An existing hidden folder may hold a new, visible one.
        std::fs::create_dir_all(rig.dir.join(".config")).unwrap();
        let (code, v) = rig
            .call(
                "POST",
                "/api/folders",
                Some(&owner),
                Some(create(rig.dir.join(".config").join("app"))),
            )
            .await;
        assert_eq!(code, 200, "{v}");
        // Outside the home (and temp) folder: refused before anything is tried. (On Windows
        // `/x` isn't a full path; there it goes on the temp folder's drive.)
        let drive = std::env::temp_dir()
            .ancestors()
            .last()
            .unwrap()
            .to_path_buf();
        let outside = drive.join(format!("kvistcode-nope-{}", uuid::Uuid::new_v4().simple()));
        let (code, v) = rig
            .call(
                "POST",
                "/api/folders",
                Some(&owner),
                Some(create(outside.clone())),
            )
            .await;
        assert_eq!(code, 403, "{v}");
        assert!(v.to_string().contains("home folder"), "{v}");
        assert!(!outside.exists());
        // So is a link inside that leads outside.
        #[cfg(unix)]
        {
            let elsewhere = rig.dir.join("elsewhere");
            std::os::unix::fs::symlink("/", &elsewhere).unwrap();
            let (code, v) = rig
                .call(
                    "POST",
                    "/api/folders",
                    Some(&owner),
                    Some(create(
                        elsewhere.join(format!("kv-{}", uuid::Uuid::new_v4().simple())),
                    )),
                )
                .await;
            assert_eq!(code, 403, "{v}");
        }
        rig.finish().await;
    }

    #[test]
    fn no_folders_go_where_keys_or_kvistcode_data_are_kept() {
        // `home` stands for the home folder (the real one is never touched).
        let dir = std::env::temp_dir().join(format!("kvistcode-folders-{}", uuid::Uuid::new_v4()));
        let home = dir.join("home");
        for d in [".ssh", ".config/gh", ".local/share/kvistcode-server"] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        let roots = [std::fs::canonicalize(&home).unwrap()];
        let data = dir.join("data");
        let check =
            |rel: &str| check_creatable_in(&home.join(rel), &roots, &data, false).map_err(|e| e.0);
        // `authorized_keys` as a folder would lock SSH out; existing key folders take none.
        let refused = [
            ".ssh/authorized_keys",
            ".ssh/authorized_keys/x",
            ".config/gh/hosts",
            ".config/git/credentials",
            ".local/share/kvistcode-server/remote.json",
        ]
        .map(check);
        // Other folders, next to them or in another hidden folder, still may be made.
        let allowed = ["code/app", ".config/app", ".config/git/hooks"].map(check);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            refused.iter().all(|r| *r == Err(StatusCode::FORBIDDEN)),
            "{refused:?}"
        );
        assert!(allowed.iter().all(Result::is_ok), "{allowed:?}");
    }

    /// A dotfiles setup: `~/.ssh` and `~/.config` are links into `~/dotfiles`, and the server
    /// keeps its data in `~/kv-data` (`--data-dir`), also reached through a link.
    #[cfg(unix)]
    #[test]
    fn links_to_key_or_data_folders_are_followed() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("kvistcode-folders-{}", uuid::Uuid::new_v4()));
        let home = dir.join("home");
        for d in ["dotfiles/ssh", "dotfiles/config/git", "kv-data/worktrees"] {
            std::fs::create_dir_all(home.join(d)).unwrap();
        }
        symlink(home.join("dotfiles/ssh"), home.join(".ssh")).unwrap();
        symlink("dotfiles/config", home.join(".config")).unwrap();
        symlink(home.join("kv-data"), home.join("data-link")).unwrap();
        let roots = [std::fs::canonicalize(&home).unwrap()];
        let check = |(data, rel): (&str, &str)| {
            check_creatable_in(&home.join(rel), &roots, &home.join(data), false).map_err(|e| e.0)
        };
        let refused = [
            ("kv-data", ".ssh/authorized_keys"),
            ("kv-data", "dotfiles/ssh/authorized_keys"),
            ("kv-data", ".config/gh"),
            ("kv-data", ".config/git/credentials"),
            ("kv-data", "dotfiles/config/gh/hosts"),
            ("kv-data", "kv-data/x"),
            ("kv-data", "data-link/worktrees/x"),
            ("data-link", "kv-data/x"),
        ]
        .map(check);
        let allowed = [
            ("kv-data", ".config/app"),
            ("kv-data", "dotfiles/notes"),
            ("data-link", "code/app"),
        ]
        .map(check);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            refused.iter().all(|r| *r == Err(StatusCode::FORBIDDEN)),
            "{refused:?}"
        );
        assert!(allowed.iter().all(Result::is_ok), "{allowed:?}");
    }

    /// (Checked on every system: only the names are compared.)
    #[test]
    fn names_are_told_apart_as_macos_and_windows_do() {
        let key = Path::new("/h/.config/git/credentials");
        let mac = |p: &str| within_folded(Path::new(p), key, false);
        let win = |p: &str| within_folded(Path::new(p), key, true);
        assert!(mac("/h/.config/git/credentials") && mac("/H/.Config/GIT/CREDENTIALS/x"));
        assert!(!mac("/h/.config/git/credentials.") && !mac("/h/.config/git"));
        assert!(!mac("/h/.config/git/credential"));
        assert!(win("/h/.config/git/CREDENTIALS. .") && win("/h/.config/git/credentials. /x"));
        assert!(win("/h/.config/git/credentials::$INDEX_ALLOCATION"));
        assert!(win("/h/.config/git::$INDEX_ALLOCATION/credentials"));
        assert!(!win("/h/.config/git/credentialsx") && !win("/h/.config/git/x.credentials"));
        // Letters that those systems take as `s` and `k`: the long s and the Kelvin sign.
        assert!(mac("/h/.config/git/credential\u{17f}"));
        let keyrings = Path::new("/h/.local/share/keyrings");
        assert!(within_folded(
            Path::new("/h/.local/share/\u{212a}eyrings"),
            keyrings,
            false
        ));
    }

    #[test]
    fn a_new_project_fills_an_existing_folder_only_where_it_could_make_one() {
        let dir = std::env::temp_dir().join(format!("kvistcode-folders-{}", uuid::Uuid::new_v4()));
        let home = dir.join("home");
        let outside = dir.join("outside").join("empty");
        let data = home.join("kv-data");
        for d in [
            home.join(".ssh"),
            home.join("code/empty"),
            data.clone(),
            outside.clone(),
        ] {
            std::fs::create_dir_all(d).unwrap();
        }
        let roots = [std::fs::canonicalize(&home).unwrap()];
        let check =
            |p: PathBuf, filled| check_creatable_in(&p, &roots, &data, filled).map_err(|e| e.0);
        // A folder that is already there: `create_dir` changes nothing, so it may.
        let as_folder = [outside.clone(), home.join(".ssh"), data.clone()].map(|p| check(p, false));
        // A project sets up git in it, so the same rules as for a new folder apply.
        let as_project = [outside.clone(), home.join(".ssh"), data.clone()].map(|p| check(p, true));
        let fine = [home.join("code/empty"), home.join("code/new")].map(|p| check(p, true));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(as_folder.iter().all(Result::is_ok), "{as_folder:?}");
        assert!(
            as_project.iter().all(|r| *r == Err(StatusCode::FORBIDDEN)),
            "{as_project:?}"
        );
        assert!(fine.iter().all(Result::is_ok), "{fine:?}");
    }
}
