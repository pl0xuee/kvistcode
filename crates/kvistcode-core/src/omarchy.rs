//! Omarchy's own local models (`omarchy models`, Omarchy 4.6 and later).
//!
//! Omarchy runs each model it has set up as a systemd service with an
//! OpenAI-compatible endpoint on a stable loopback port of its own, behind a
//! bearer key kept in `~/.config/omarchy/agent-local/key`, and lists them with
//! `omarchy-models status --json`. Kvistcode treats one such model as one
//! server: it reads the key itself and starts a stopped model when an agent
//! needs it. All calls block: run them from `spawn_blocking`.

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail};
use serde_json::Value;

use crate::local::{get_json, openai_base, parse_openai_models};
use crate::model::{LocalKind, LocalModel, LocalProbe, LocalServer};

/// Omarchy's model command (`omarchy models ...` runs the same thing).
const CLI: &str = "omarchy-models";
/// Set to a path to use another `omarchy-models` (tests), or to `off` to ignore Omarchy.
const CLI_ENV: &str = "KVISTCODE_OMARCHY_MODELS";
/// The longest Kvistcode waits for a model it started to answer.
const START_TIMEOUT: Duration = Duration::from_secs(600);

/// One text model Omarchy has set up on this computer.
#[derive(Debug, Clone, PartialEq)]
pub struct OmarchyModel {
    /// The recipe id, e.g. `inkling-2-mini-llamacpp`. Also the model name the server takes.
    pub recipe: String,
    pub name: String,
    /// e.g. `http://127.0.0.1:11435/v1`
    pub endpoint: String,
    pub ctx: Option<i64>,
    pub running: bool,
    /// systemd's state for the model's service: `active`, `activating`, `failed`, ...
    pub unit: String,
}

fn cli() -> Option<String> {
    match std::env::var(CLI_ENV) {
        Ok(v) if v == "off" => None,
        Ok(v) if !v.trim().is_empty() => Some(v),
        // Omarchy is Linux only.
        _ => cfg!(target_os = "linux").then(|| CLI.to_string()),
    }
}

/// The models in `omarchy-models status --json` that an agent can run on, and
/// the one started last.
pub fn parse_status(v: &Value) -> (Vec<OmarchyModel>, Option<String>) {
    let mut out: Vec<OmarchyModel> = v["models"]
        .as_object()
        .map(|m| {
            m.iter()
                .filter(|(_, m)| m["kind"].as_str().unwrap_or("text") == "text")
                .filter_map(|(id, m)| {
                    let endpoint = m["endpoint"].as_str()?.trim_end_matches('/').to_string();
                    if endpoint.is_empty() {
                        return None;
                    }
                    let recipe = m["recipe"].as_str().unwrap_or(id).to_string();
                    Some(OmarchyModel {
                        name: m["name"].as_str().unwrap_or(&recipe).to_string(),
                        recipe,
                        endpoint,
                        ctx: m["ctx"].as_i64().filter(|c| *c > 0),
                        running: m["unit"].as_str() == Some("active")
                            && m["sub_state"].as_str() == Some("running"),
                        unit: m["unit"].as_str().unwrap_or("").to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a.recipe.cmp(&b.recipe));
    let last = v["last"]
        .as_str()
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    (out, last)
}

/// What Omarchy has set up, or `None` when Omarchy's models aren't on this computer.
pub fn status() -> Option<(Vec<OmarchyModel>, Option<String>)> {
    let out = Command::new(cli()?)
        .args(["status", "--json"])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let v: Value = serde_json::from_slice(&out.stdout).ok()?;
    Some(parse_status(&v))
}

/// The model to offer first: a running one, else the one started last, else any.
pub fn preferred<'a>(models: &'a [OmarchyModel], last: Option<&str>) -> Option<&'a OmarchyModel> {
    models
        .iter()
        .find(|m| m.running)
        .or_else(|| models.iter().find(|m| Some(m.recipe.as_str()) == last))
        .or_else(|| models.first())
}

fn key_path() -> Option<PathBuf> {
    Some(
        crate::providers::home_dir()?
            .join(".config")
            .join("omarchy")
            .join("agent-local")
            .join("key"),
    )
}

/// The bearer key Omarchy's model servers want.
pub fn key() -> Option<String> {
    let k = std::fs::read_to_string(key_path()?).ok()?;
    let k = k.trim();
    (!k.is_empty()).then(|| k.to_string())
}

/// The key to send to `server`: the one given, or Omarchy's for an Omarchy model.
pub fn key_for(server: &LocalServer, given: Option<&str>) -> Option<String> {
    match given.map(str::trim).filter(|k| !k.is_empty()) {
        Some(k) => Some(k.to_string()),
        // Omarchy's key is for its own servers on this computer, never another host. Only a
        // loopback IP or `localhost` itself: `*.localhost` goes to DNS on some systems.
        None if server.kind == LocalKind::Omarchy && strictly_local(&server.base_url) => key(),
        None => None,
    }
}

/// A loopback IP literal or exactly `localhost` (see [`key_for`]).
fn strictly_local(base_url: &str) -> bool {
    crate::local::is_loopback(base_url) && {
        let host = crate::local::url_host(base_url);
        host == "localhost" || host.parse::<std::net::IpAddr>().is_ok()
    }
}

/// How a model server answered `GET /models`.
#[derive(Debug, PartialEq)]
enum Answer {
    Up,
    /// Not listening, or still loading the model.
    Down,
    /// It is up but turned the key away.
    BadKey,
}

fn classify(result: &anyhow::Result<Value>) -> Answer {
    match result {
        Ok(_) => Answer::Up,
        Err(e) => {
            let e = format!("{e:#}");
            if e.contains("401") || e.contains("403") {
                Answer::BadKey
            } else {
                Answer::Down
            }
        }
    }
}

const BAD_KEY: &str = "Omarchy's model server didn't accept Kvistcode's key. Check that ~/.config/omarchy/agent-local/key exists, or run `omarchy models update`.";

fn same_endpoint(a: &str, b: &str) -> bool {
    a.trim_end_matches('/') == b.trim_end_matches('/')
}

fn as_local_model(m: &OmarchyModel) -> LocalModel {
    LocalModel {
        id: m.recipe.clone(),
        size_bytes: None,
        parameters: None,
        quantization: None,
        context_length: m.ctx,
        tools: None,
    }
}

/// `probe` for an Omarchy model. A model that is set up but stopped is
/// `running: false` with its model listed: Kvistcode starts it when needed.
pub fn probe(server: &LocalServer, api_key: Option<&str>) -> LocalProbe {
    let key = key_for(server, api_key);
    let live = get_json(&format!("{}/models", openai_base(server)), key.as_deref());
    let set_up = status().and_then(|(models, _)| {
        models
            .into_iter()
            .find(|m| same_endpoint(&m.endpoint, &openai_base(server)))
    });
    if classify(&live) == Answer::BadKey {
        return LocalProbe {
            kind: LocalKind::Omarchy,
            base_url: server.base_url.clone(),
            running: false,
            models: Vec::new(),
            error: Some(BAD_KEY.into()),
            remote: !crate::local::is_loopback(&server.base_url),
        };
    }
    let (running, models, error) = match (live, set_up) {
        // The recipe id is the model name Omarchy's own agents use, so list that.
        (Ok(_), Some(m)) => (true, vec![as_local_model(&m)], None),
        (Ok(v), None) => (true, parse_openai_models(&v), None),
        (Err(_), Some(m)) => (
            false,
            vec![as_local_model(&m)],
            Some(format!(
                "{} is set up in Omarchy but not running. Kvistcode starts it when an agent needs it.",
                m.name
            )),
        ),
        (Err(_), None) => (
            false,
            Vec::new(),
            Some(
                "This Omarchy model isn't set up. Run `omarchy models use best text` in a terminal to set one up."
                    .into(),
            ),
        ),
    };
    LocalProbe {
        kind: LocalKind::Omarchy,
        base_url: server.base_url.clone(),
        running,
        models,
        error,
        remote: !crate::local::is_loopback(&server.base_url),
    }
}

/// The Omarchy model to offer in the Add dialog, if Omarchy has one set up.
pub fn detect() -> Option<LocalProbe> {
    let (models, last) = status()?;
    let m = preferred(&models, last.as_deref())?;
    Some(probe(
        &LocalServer {
            kind: LocalKind::Omarchy,
            base_url: m.endpoint.clone(),
        },
        None,
    ))
}

/// What to tell the user when `omarchy-models start` fails: all of what it said
/// (the reason comes first, then hints such as which apps use the most memory).
fn start_error(name: &str, stderr: &str) -> String {
    let said: Vec<&str> = stderr
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .map(|l| l.strip_prefix("Error: ").unwrap_or(l))
        .collect();
    if said.is_empty() {
        format!("Omarchy couldn't start {name}")
    } else {
        format!("Omarchy couldn't start {name}. {}", said.join(" "))
    }
}

/// Starts the Omarchy model behind `server` if it isn't running, and waits until
/// it answers. Does nothing for other kinds of server.
pub fn ensure_running(server: &LocalServer, api_key: Option<&str>) -> anyhow::Result<()> {
    if server.kind != LocalKind::Omarchy {
        return Ok(());
    }
    let key = key_for(server, api_key);
    let models_url = format!("{}/models", openai_base(server));
    match classify(&get_json(&models_url, key.as_deref())) {
        Answer::Up => return Ok(()),
        Answer::BadKey => bail!(BAD_KEY),
        Answer::Down => {}
    }
    let (models, _) = status()
        .ok_or_else(|| anyhow!("Omarchy's local models aren't available on this computer"))?;
    let m = models
        .into_iter()
        .find(|m| same_endpoint(&m.endpoint, &openai_base(server)))
        .ok_or_else(|| {
            anyhow!("This Omarchy model isn't set up anymore. Run `omarchy models use best text` in a terminal, then add it again.")
        })?;
    let out = Command::new(cli().unwrap_or_else(|| CLI.to_string()))
        .args(["start", &m.recipe])
        .output()
        .map_err(|e| anyhow!("Couldn't start {}: {e}", m.name))?;
    if !out.status.success() {
        bail!(start_error(&m.name, &String::from_utf8_lossy(&out.stderr)));
    }
    let started = Instant::now();
    let mut checked = Instant::now();
    loop {
        match classify(&get_json(&models_url, key.as_deref())) {
            Answer::Up => return Ok(()),
            Answer::BadKey => bail!(BAD_KEY),
            Answer::Down => {}
        }
        // A service that died or was stopped won't answer: say so now, not after the timeout.
        if checked.elapsed() > Duration::from_secs(5) && started.elapsed() > Duration::from_secs(15)
        {
            checked = Instant::now();
            let unit = status()
                .and_then(|(all, _)| all.into_iter().find(|x| x.recipe == m.recipe))
                .map(|x| x.unit);
            if matches!(unit.as_deref(), Some("failed" | "inactive") | None) {
                bail!(
                    "{} stopped while starting. See `omarchy models logs {}`.",
                    m.name,
                    m.recipe
                );
            }
        }
        if started.elapsed() > START_TIMEOUT {
            bail!(
                "{} didn't come up in time. See `omarchy models logs {}`.",
                m.name,
                m.recipe
            );
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn status_json() -> Value {
        json!({
            "models": {
                "inkling-2-mini-llamacpp": {
                    "recipe": "inkling-2-mini-llamacpp", "kind": "text", "name": "Inkling 2 Mini",
                    "ctx": 131072, "unit": "inactive", "sub_state": "dead",
                    "endpoint": "http://127.0.0.1:11435/v1"
                },
                "qwen3.6-35b-a3b-llamacpp": {
                    "recipe": "qwen3.6-35b-a3b-llamacpp", "kind": "text", "name": "Qwen 3.6",
                    "ctx": 65536, "unit": "active", "sub_state": "running",
                    "endpoint": "http://127.0.0.1:11436/v1/"
                },
                "flux2-klein-4b-sdcpp": {
                    "recipe": "flux2-klein-4b-sdcpp", "kind": "image", "name": "Flux",
                    "unit": "active", "sub_state": "running", "endpoint": "http://127.0.0.1:11437/v1"
                }
            },
            "last": "inkling-2-mini-llamacpp"
        })
    }

    #[test]
    fn status_lists_only_text_models() {
        let (models, last) = parse_status(&status_json());
        assert_eq!(last.as_deref(), Some("inkling-2-mini-llamacpp"));
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].name, "Inkling 2 Mini");
        assert_eq!(models[0].ctx, Some(131072));
        assert!(!models[0].running);
        assert!(models[1].running);
        assert_eq!(models[0].unit, "inactive");
        assert_eq!(models[1].endpoint, "http://127.0.0.1:11436/v1");
    }

    #[test]
    fn a_running_model_is_offered_before_the_last_one() {
        let (models, last) = parse_status(&status_json());
        let m = preferred(&models, last.as_deref()).unwrap();
        assert_eq!(m.recipe, "qwen3.6-35b-a3b-llamacpp");
        let stopped: Vec<_> = models
            .into_iter()
            .map(|m| OmarchyModel {
                running: false,
                ..m
            })
            .collect();
        assert_eq!(
            preferred(&stopped, last.as_deref()).unwrap().recipe,
            "inkling-2-mini-llamacpp"
        );
        assert!(preferred(&[], None).is_none());
    }

    #[test]
    fn a_turned_away_key_is_told_apart_from_a_server_that_is_down() {
        assert_eq!(classify(&Ok(json!({}))), Answer::Up);
        assert_eq!(classify(&Err(anyhow!("http status: 401"))), Answer::BadKey);
        assert_eq!(classify(&Err(anyhow!("http status: 503"))), Answer::Down);
        assert_eq!(classify(&Err(anyhow!("Connection refused"))), Answer::Down);
    }

    #[test]
    fn omarchys_key_never_goes_to_another_host() {
        let remote = LocalServer {
            kind: LocalKind::Omarchy,
            base_url: "https://example.com/v1".into(),
        };
        assert_eq!(key_for(&remote, None), None);
        // `*.localhost` may be answered by DNS, so it doesn't count.
        assert!(!strictly_local("http://evil.localhost:11435/v1"));
        for ok in [
            "http://127.0.0.1:11435/v1",
            "http://localhost:11435/v1",
            "http://[::1]:11435/v1",
        ] {
            assert!(strictly_local(ok), "{ok}");
        }
        assert!(!strictly_local("http://192.168.1.5:11435/v1"));
    }

    #[test]
    fn a_failed_start_says_why_not_just_the_last_line() {
        let e = start_error(
            "Inkling 2 Mini",
            "Error: Not enough free memory right now: the model needs 22 GiB RAM.\nLargest memory users: blender (5.5 GiB)\n",
        );
        assert_eq!(
            e,
            "Omarchy couldn't start Inkling 2 Mini. Not enough free memory right now: the model needs 22 GiB RAM. Largest memory users: blender (5.5 GiB)"
        );
        assert_eq!(start_error("X", "\n"), "Omarchy couldn't start X");
    }

    #[test]
    fn junk_status_lists_nothing() {
        assert!(parse_status(&json!({})).0.is_empty());
        assert!(
            parse_status(&json!({ "models": { "x": { "endpoint": "" } } }))
                .0
                .is_empty()
        );
    }

    #[test]
    fn a_typed_key_wins_and_other_servers_get_no_omarchy_key() {
        let custom = LocalServer {
            kind: LocalKind::Custom,
            base_url: "http://box:8000/v1".into(),
        };
        assert_eq!(key_for(&custom, None), None);
        assert_eq!(key_for(&custom, Some(" k ")).as_deref(), Some("k"));
        let omarchy = LocalServer {
            kind: LocalKind::Omarchy,
            ..custom
        };
        assert_eq!(key_for(&omarchy, Some("typed")).as_deref(), Some("typed"));
    }
}
