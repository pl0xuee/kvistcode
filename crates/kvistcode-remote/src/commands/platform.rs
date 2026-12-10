//! Chunk H: what the desktop app does through the computer it runs on (notifications,
//! sounds, the window, the clipboard, save dialogs, links), adapted for a browser far from
//! the server. Most of these are done by the browser itself; the server answers only what it
//! must (see `scripts/web_commands/H.tsv`): the conversation export to download, the phone
//! push test, and the sound files (custom sounds live on the server, uploaded from the page).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use axum::http::StatusCode;
use base64::Engine;
use kvistcode_core::{AttentionReason, Core, KvistcodeEvent, SoundSettings};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{blocking, MASKED};
use crate::invoke::{
    args, not_served, to_json, Answer, Call,
    DeviceLevel::{Full, Phone},
    Served, UNIT,
};
use crate::ApiError;

// ---- conversation export ----------------------------------------------------------

/// A file name stem from an agent title that's valid on every OS.
pub fn export_file_stem(title: &str) -> String {
    const MAX_CHARS: usize = 80;
    let cleaned: String = title
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '-',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let stem: String = collapsed.chars().take(MAX_CHARS).collect();
    let stem = stem.trim_matches(|c: char| c == '.' || c == ' ' || c == '-');
    if stem.is_empty() {
        "conversation".to_string()
    } else if is_reserved_windows_name(stem) {
        format!("_{stem}")
    } else {
        stem.to_string()
    }
}

/// Windows device names (CON, PRN, AUX, NUL, COM1–9, LPT1–9, CONIN$, CONOUT$) are
/// reserved in any case and with any extension ("con.txt", "Nul.tar.gz"): the part
/// before the first dot, ignoring trailing spaces, decides.
fn is_reserved_windows_name(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or("").trim_end();
    let upper = base.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ((upper.starts_with("COM") || upper.starts_with("LPT"))
        && upper.len() == 4
        && matches!(upper.as_bytes()[3], b'1'..=b'9'))
}

/// A conversation export, for a browser to download (it has no save dialog on the server).
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct ExportFile {
    pub file_name: String,
    pub mime_type: &'static str,
    pub content: String,
}

/// The transcript as a file to download: Markdown, or JSON (pictures inline) with `json`.
/// Secrets are redacted by the core, as in a desktop export.
pub async fn export_agent_file(core: &Core, agent_id: String, json: bool) -> Result<ExportFile> {
    let core = core.clone();
    blocking(move || {
        let agent = core.agent(&agent_id)?;
        let content = core.export_agent_content(&agent_id, json)?;
        let (ext, mime_type) = if json {
            ("json", "application/json")
        } else {
            ("md", "text/markdown")
        };
        Ok(ExportFile {
            file_name: format!("{}.{ext}", export_file_stem(&agent.title)),
            mime_type,
            content,
        })
    })
    .await
}

// ---- phone pushes (ntfy) ------------------------------------------------------------

/// Longest message body pushed to the phone (agent text can be long; the push is a
/// nudge, the details are in the app).
pub const MAX_PUSH_BODY_CHARS: usize = 200;

/// Sends one push (blocking). Errors never contain the topic: anyone who knows it can
/// read the pushes, so it stays out of logs and error messages.
pub fn send_ntfy(
    url: &str,
    reason: AttentionReason,
    title: &str,
    body: &str,
) -> Result<(), String> {
    validate_ntfy_url(url).map_err(|e| format!("ntfy push refused: {e}"))?;
    let shown = redact_url(url);
    let priority = match reason {
        AttentionReason::Permission => "high",
        AttentionReason::Error => "default",
        AttentionReason::Done => "default",
    };
    let tags = match reason {
        AttentionReason::Permission => "warning",
        AttentionReason::Error => "x",
        AttentionReason::Done => "white_check_mark",
    };
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .tls_config(kvistcode_core::toolchain::platform_tls())
            .timeout_global(Some(Duration::from_secs(10)))
            // A redirect could send the message (and the topic in the URL) anywhere,
            // including plain http.
            .max_redirects(0)
            .build(),
    );
    let response = agent
        .post(url)
        .header(
            "Title",
            header_value(&truncate_chars(title, MAX_PUSH_BODY_CHARS)),
        )
        .header("Priority", priority)
        .header("Tags", tags)
        .send(truncate_chars(body, MAX_PUSH_BODY_CHARS).as_bytes())
        .map_err(|e| {
            format!(
                "ntfy push to {shown} failed: {}",
                redact_topic(&e.to_string(), url)
            )
        })?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!(
            "ntfy push to {shown} failed: the server answered {status}"
        ));
    }
    Ok(())
}

/// Settings → "Send test": pushes a test message to `url`, or to the saved ntfy URL.
/// Blocking (HTTP). Ok(false) when no URL is configured (nothing to test).
pub fn test_push(saved: Option<&str>, url: Option<&str>) -> Result<bool, String> {
    let url = url
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .or(saved.map(str::trim).filter(|u| !u.is_empty()));
    let Some(url) = url else {
        return Ok(false);
    };
    send_ntfy(
        url,
        AttentionReason::Done,
        "Kvistcode",
        "Phone pushes are working. You'll hear from your fleet here.",
    )
    .map(|()| true)
}

/// Validates an ntfy topic URL (settings save path and before every push): https
/// (plain http only to this computer or a private network), no user name/password in
/// it, and a topic.
pub fn validate_ntfy_url(raw: &str) -> Result<(), String> {
    let raw = raw.trim();
    let url = url::Url::parse(raw).map_err(|e| format!("not a valid URL ({e})"))?;
    if !url.username().is_empty() || url.password().is_some() {
        return Err(
            "don't put a user name or password in the ntfy URL; use an access token (?auth=…)"
                .into(),
        );
    }
    let host = url.host_str().unwrap_or_default();
    if host.is_empty() {
        return Err("the ntfy URL needs a server, e.g. https://ntfy.sh/your-topic".into());
    }
    match url.scheme() {
        "https" => {}
        "http" if is_local_host(host) => {}
        "http" => {
            return Err("use https:// for the ntfy server (plain http only for this computer or a private network)".into())
        }
        _ => return Err("the ntfy URL must start with https://".into()),
    }
    if url.path().trim_matches('/').is_empty() {
        return Err("add your topic to the URL, e.g. https://ntfy.sh/your-topic".into());
    }
    Ok(())
}

/// Loopback, private, link-local and CGNAT (Tailscale) addresses, and names that only
/// resolve locally (localhost, single-label names, .local, .lan, .home.arpa,
/// .internal, Tailscale's .ts.net).
fn is_local_host(host: &str) -> bool {
    use std::net::IpAddr;
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = bare.parse::<IpAddr>() {
        let v4_local = |v4: std::net::Ipv4Addr| {
            let o = v4.octets();
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || (o[0] == 100 && (o[1] & 0xc0) == 64)
        };
        return match ip {
            IpAddr::V4(v4) => v4_local(v4),
            IpAddr::V6(v6) => {
                let first = v6.segments()[0];
                v6.is_loopback()
                    || (first & 0xfe00) == 0xfc00
                    || (first & 0xffc0) == 0xfe80
                    || v6.to_ipv4_mapped().is_some_and(v4_local)
            }
        };
    }
    let name = bare.trim_end_matches('.').to_ascii_lowercase();
    !name.contains('.')
        || [
            ".localhost",
            ".local",
            ".lan",
            ".home.arpa",
            ".internal",
            ".ts.net",
        ]
        .iter()
        .any(|suffix| name.ends_with(suffix))
}

/// `https://ntfy.sh/…` for logs: the topic (a shared secret) is left out.
fn redact_url(raw: &str) -> String {
    match url::Url::parse(raw.trim()) {
        Ok(url) => format!(
            "{}://{}/…",
            url.scheme(),
            url.host_str().unwrap_or_default()
        ),
        Err(_) => "the ntfy server".into(),
    }
}

/// `message` with the URL's path and query (topic, token) blanked out.
fn redact_topic(message: &str, raw: &str) -> String {
    let mut out = message.replace(raw.trim(), &redact_url(raw));
    if let Ok(url) = url::Url::parse(raw.trim()) {
        let topic = url.path().trim_matches('/');
        if !topic.is_empty() {
            out = out.replace(topic, "…");
        }
        if let Some(query) = url.query().filter(|q| !q.is_empty()) {
            out = out.replace(query, "…");
        }
        // Tokens (`?auth=…`) also on their own, raw and decoded.
        for (_, value) in url.query_pairs() {
            if value.len() >= 4 {
                out = out.replace(value.as_ref(), "…");
            }
        }
        for (_, value) in url
            .query()
            .unwrap_or_default()
            .split('&')
            .filter_map(|kv| kv.split_once('='))
        {
            if value.len() >= 4 {
                out = out.replace(value, "…");
            }
        }
    }
    out
}

/// At most `max` characters, ending in "…" when cut.
fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// HTTP header values must be ASCII; ntfy accepts RFC 2047 encoded words for the rest.
fn header_value(s: &str) -> String {
    let clean: String = s.chars().filter(|c| !c.is_control()).collect();
    if clean.is_ascii() {
        clean
    } else {
        format!(
            "=?UTF-8?B?{}?=",
            base64::engine::general_purpose::STANDARD.encode(clean.as_bytes())
        )
    }
}

// ---- sounds ---------------------------------------------------------------------------

/// Custom sounds are short alerts; anything bigger is a mistake (or a device/FIFO
/// that would never finish reading) and isn't loaded into memory.
pub const MAX_SOUND_BYTES: usize = 10 * 1024 * 1024;

/// The audio formats a custom sound may have, told by their first bytes (never by the
/// name): a sound file is the only thing these commands ever read or write.
fn audio_kind(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WAVE" {
        Some(("wav", "audio/wav"))
    } else if bytes.starts_with(b"OggS") {
        Some(("ogg", "audio/ogg"))
    } else if bytes.starts_with(b"fLaC") {
        Some(("flac", "audio/flac"))
    } else if bytes.starts_with(b"ID3")
        || (bytes.len() >= 2 && bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0)
    {
        Some(("mp3", "audio/mpeg"))
    } else {
        None
    }
}

fn reason_word(reason: AttentionReason) -> &'static str {
    match reason {
        AttentionReason::Permission => "permission",
        AttentionReason::Done => "done",
        AttentionReason::Error => "error",
    }
}

/// The user's custom sound for `reason`, if one is configured.
pub fn custom_sound(settings: &SoundSettings, reason: AttentionReason) -> Option<PathBuf> {
    let path = match reason {
        AttentionReason::Permission => settings.custom_permission.as_deref(),
        AttentionReason::Done => settings.custom_done.as_deref(),
        AttentionReason::Error => settings.custom_error.as_deref(),
    }?;
    let path = path.trim();
    (!path.is_empty()).then(|| PathBuf::from(path))
}

/// A sound for the page to play.
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SoundFile {
    pub name: String,
    pub mime_type: &'static str,
    /// Base64.
    pub data: String,
}

/// Reads `path` if it is a regular file of at most [`MAX_SOUND_BYTES`] that is audio.
fn read_sound(path: &Path) -> Result<SoundFile> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        bail!("not a regular file");
    }
    if meta.len() > MAX_SOUND_BYTES as u64 {
        bail!("larger than {} MB", MAX_SOUND_BYTES / (1024 * 1024));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    // `take` guards against the file growing between the size check and the read.
    std::fs::File::open(path)?
        .take(MAX_SOUND_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_SOUND_BYTES {
        bail!("grew past the size limit while reading");
    }
    let (_, mime_type) = audio_kind(&bytes).context("not a sound file")?;
    Ok(SoundFile {
        name: path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        mime_type,
        data: base64::engine::general_purpose::STANDARD.encode(&bytes),
    })
}

/// The custom sound saved for `reason`, for the page to play; `None` plays the sound pack's
/// own (no custom sound, or one that can't be used: missing, too big, not audio).
pub async fn sound_file(core: &Core, reason: AttentionReason) -> Result<Option<SoundFile>> {
    let core = core.clone();
    blocking(move || {
        let Some(path) = custom_sound(&core.settings()?.sounds, reason) else {
            return Ok(None);
        };
        Ok(read_sound(&path)
            .inspect_err(|e| tracing::warn!("can't use the custom {reason:?} sound: {e:#}"))
            .ok())
    })
    .await
}

/// Where uploaded custom sounds are kept.
fn sounds_dir(core: &Core) -> PathBuf {
    core.data_dir().join("sounds")
}

/// Stores a sound uploaded from a browser as the custom sound file for `reason` (in the
/// server's data folder, replacing the one uploaded before) and returns its path, which the
/// page then saves in the sound settings. Only audio of at most [`MAX_SOUND_BYTES`].
pub async fn upload_sound(core: &Core, reason: AttentionReason, data: &str) -> Result<String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data.trim())
        .context("The sound file didn't arrive intact")?;
    if bytes.len() > MAX_SOUND_BYTES {
        bail!(
            "That file is larger than {} MB. Choose a short sound.",
            MAX_SOUND_BYTES / (1024 * 1024)
        );
    }
    let Some((ext, _)) = audio_kind(&bytes) else {
        bail!("That isn't a .wav, .ogg, .mp3 or .flac file.");
    };
    let dir = sounds_dir(core);
    blocking(move || {
        std::fs::create_dir_all(&dir).context("creating the sounds folder")?;
        let stem = format!("custom-{}", reason_word(reason));
        let path = dir.join(format!("{stem}.{ext}"));
        let tmp = dir.join(format!(".{stem}.{}.part", uuid::Uuid::new_v4().simple()));
        std::fs::write(&tmp, &bytes)
            .and_then(|()| std::fs::rename(&tmp, &path))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&tmp);
            })
            .context("saving the sound")?;
        // The one uploaded before in another format.
        for other in ["wav", "ogg", "flac", "mp3"]
            .into_iter()
            .filter(|e| *e != ext)
        {
            let _ = std::fs::remove_file(dir.join(format!("{stem}.{other}")));
        }
        path.to_str()
            .map(str::to_string)
            .context("The server's data folder has a name this can't store")
    })
    .await
}

// ---- served over HTTP (POST /api/invoke; see docs/WEB-UI.md) ------------------

/// The commands this area serves to the desktop web app, and the device level each needs.
pub(crate) const SERVED: Served = &[
    ("take_pending_navigation", Phone),
    ("export_agent", Phone),
    ("test_notification", Phone),
    ("sound_file", Phone),
    ("upload_sound", Phone),
];

/// The served commands that may carry pictures (the large body limit).
pub(crate) const UPLOADS: &[&str] = &["upload_sound"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportArgs {
    agent_id: String,
    /// "md" (the default) or "json".
    #[serde(default)]
    format: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TestNotificationArgs {
    #[serde(default)]
    ntfy_url: Option<String>,
}

#[derive(Deserialize)]
struct ReasonArgs {
    reason: AttentionReason,
}

#[derive(Deserialize)]
struct UploadSoundArgs {
    reason: AttentionReason,
    /// Base64.
    data: String,
}

/// Runs one of [`SERVED`]: reads the arguments, calls the shared function, masks the result.
pub(crate) async fn dispatch(call: &Call<'_>, command: &str, a: Value) -> Answer {
    let core = call.core();
    match command {
        // Where a cold start of the desktop app asked to go: never anywhere here.
        "take_pending_navigation" => Ok(Value::Null),
        // The browser downloads what this renders (it has no save dialog on the server).
        "export_agent" => {
            let a: ExportArgs = args(a)?;
            let json = a.format.as_deref() == Some("json");
            to_json(export_agent_file(&core, a.agent_id, json).await?)
        }
        // The browser shows its own test notification; the phone push test runs here.
        "test_notification" => {
            let a: TestNotificationArgs = args(a)?;
            // The settings screen shows the saved URL masked: that means "the saved one".
            let typed = a
                .ntfy_url
                .filter(|u| !u.trim().is_empty() && u.trim() != MASKED);
            // A typed URL makes this server post to an address of the caller's choosing.
            if typed.is_some() && call.level != Full {
                return Err(ApiError(
                    StatusCode::FORBIDDEN,
                    "Testing a new push address needs a browser paired with full access: run `kvistcode-server --pair --full` and open its link. Save it first to test it from here.".into(),
                ));
            }
            let saved = core.settings().map_err(ApiError::from)?.ntfy_url;
            let pushed =
                tokio::task::spawn_blocking(move || test_push(saved.as_deref(), typed.as_deref()))
                    .await
                    .map_err(|e| ApiError::from(anyhow::anyhow!("{e}")))?;
            match pushed {
                Ok(_) => Ok(UNIT),
                Err(e) => Err(ApiError(
                    StatusCode::BAD_GATEWAY,
                    kvistcode_core::redact::redact_secrets(&format!(
                        "The notification was shown, but the phone push failed: {e}"
                    ))
                    .into_owned(),
                )),
            }
        }
        "sound_file" => {
            let a: ReasonArgs = args(a)?;
            to_json(sound_file(&core, a.reason).await?)
        }
        "upload_sound" => {
            let a: UploadSoundArgs = args(a)?;
            to_json(upload_sound(&core, a.reason, &a.data).await?)
        }
        _ => Err(not_served()),
    }
}

/// The events of this area the desktop web app gets and the phone app doesn't, as sent.
pub(crate) fn desktop_event(_event: &KvistcodeEvent) -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    use crate::invoke_tests::Running;
    use crate::DeviceLevel;

    #[test]
    fn export_file_stems() {
        assert_eq!(export_file_stem("Fix auth bug"), "Fix auth bug");
        assert_eq!(export_file_stem("a/b\\c: d?*"), "a-b-c- d");
        assert_eq!(export_file_stem("  ..hidden..  "), "hidden");
        assert_eq!(export_file_stem("line\nbreak\ttab"), "line break tab");
        assert_eq!(export_file_stem(""), "conversation");
        assert_eq!(export_file_stem("///"), "conversation");
        assert_eq!(export_file_stem("con"), "_con");
        assert_eq!(export_file_stem("COM1"), "_COM1");
        assert_eq!(export_file_stem("CON.txt"), "_CON.txt");
        assert_eq!(export_file_stem("nul .tar.gz"), "_nul .tar.gz");
        assert_eq!(export_file_stem("lpt9.notes"), "_lpt9.notes");
        assert_eq!(export_file_stem("COM0"), "COM0");
        assert_eq!(export_file_stem("Compute"), "Compute");
        assert_eq!(export_file_stem("console.log"), "console.log");
        assert_eq!(export_file_stem(&"x".repeat(200)).chars().count(), 80);
    }

    #[test]
    fn ntfy_urls_are_validated() {
        for ok in [
            "https://ntfy.sh/my-topic",
            "https://ntfy.example.com/alerts?auth=tk_abc",
            "http://localhost:8080/topic",
            "http://127.0.0.1/t",
            "http://192.168.1.20:2586/t",
            "http://10.0.0.5/t",
            "http://172.20.0.1/t",
            "http://100.101.102.103/t",
            "http://[::1]:80/t",
            "http://[fd12::1]/t",
            "http://nas/t",
            "http://pi.local/t",
            "http://ntfy.home.arpa/t",
            "  https://ntfy.sh/padded  ",
        ] {
            assert!(
                validate_ntfy_url(ok).is_ok(),
                "{ok}: {:?}",
                validate_ntfy_url(ok)
            );
        }
        for bad in [
            "http://ntfy.sh/topic",
            "http://8.8.8.8/topic",
            "http://172.32.0.1/t",
            "https://user:pass@ntfy.sh/topic",
            "https://user@ntfy.sh/topic",
            "https://ntfy.sh",
            "https://ntfy.sh/",
            "ftp://ntfy.sh/topic",
            "file:///etc/passwd",
            "ntfy.sh/topic",
            "",
        ] {
            assert!(validate_ntfy_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn ntfy_logs_never_show_the_topic() {
        let url = "https://ntfy.sh/secret-topic?auth=tok123";
        assert_eq!(redact_url(url), "https://ntfy.sh/…");
        let msg = redact_topic(
            &format!("io error connecting to {url}: refused (secret-topic, tok123)"),
            url,
        );
        assert!(
            !msg.contains("secret-topic") && !msg.contains("tok123"),
            "{msg}"
        );
        assert!(msg.contains("ntfy.sh"), "{msg}");
    }

    #[test]
    fn push_bodies_are_truncated() {
        assert_eq!(truncate_chars("short", 200), "short");
        let long = "é".repeat(500);
        let cut = truncate_chars(&long, MAX_PUSH_BODY_CHARS);
        assert_eq!(cut.chars().count(), MAX_PUSH_BODY_CHARS);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn rfc2047_titles() {
        assert_eq!(header_value("Fix auth bug"), "Fix auth bug");
        assert_eq!(header_value("é"), "=?UTF-8?B?w6k=?=");
        assert_eq!(header_value("a\nb"), "ab");
    }

    #[test]
    fn sounds_are_told_by_their_bytes() {
        assert_eq!(audio_kind(b"RIFF\0\0\0\0WAVEfmt ").unwrap().0, "wav");
        assert_eq!(audio_kind(b"OggS\0\x02").unwrap().0, "ogg");
        assert_eq!(audio_kind(b"fLaC\0\0").unwrap().0, "flac");
        assert_eq!(audio_kind(b"ID3\x04\0").unwrap().0, "mp3");
        assert_eq!(audio_kind(&[0xFF, 0xFB, 0x90]).unwrap().0, "mp3");
        for not_audio in [
            &b"-----BEGIN OPENSSH PRIVATE KEY-----"[..],
            b"RIFF\0\0\0\0AVI ",
            b"{\"token\":1}",
            b"",
        ] {
            assert!(audio_kind(not_audio).is_none());
        }
    }

    fn wav() -> Vec<u8> {
        let mut b = b"RIFF\x24\0\0\0WAVEfmt ".to_vec();
        b.extend_from_slice(&[0u8; 32]);
        b
    }

    fn b64(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn custom_sounds_are_uploaded_and_read_back_but_only_audio() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);

        // Nothing configured: the page plays the pack's own sound.
        let (code, body) = s
            .invoke("sound_file", &phone, json!({ "reason": "done" }))
            .await;
        assert_eq!((code, &body), (200, &Value::Null));

        let (code, body) = s
            .invoke(
                "upload_sound",
                &phone,
                json!({ "reason": "done", "data": b64(&wav()) }),
            )
            .await;
        assert_eq!(code, 200, "{body}");
        let path = body.as_str().unwrap().to_string();
        assert!(path.ends_with("custom-done.wav"), "{path}");
        assert!(path.starts_with(s.core.data_dir().to_str().unwrap()));
        assert_eq!(std::fs::read(&path).unwrap(), wav());

        // Not audio (whatever the name): refused, nothing written.
        let (code, body) = s
            .invoke(
                "upload_sound",
                &phone,
                json!({ "reason": "error", "data": b64(b"#!/bin/sh\nrm -rf ~\n") }),
            )
            .await;
        assert_eq!(code, 400, "{body}");
        assert!(!sounds_dir(&s.core).join("custom-error.wav").exists());
        let (code, _) = s
            .invoke(
                "upload_sound",
                &phone,
                json!({ "reason": "error", "data": "not base64!" }),
            )
            .await;
        assert_eq!(code, 400);

        // Saved in the settings, it comes back to play.
        // A path to something that isn't a sound is never read out, whoever set it.
        let secret = s.dir.join("id_ed25519");
        std::fs::write(&secret, "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n").unwrap();
        s.core
            .update_settings(|settings| {
                settings.sounds.custom_done = Some(path.clone());
                settings.sounds.custom_error = Some(secret.to_string_lossy().into_owned());
            })
            .unwrap();
        let (code, body) = s
            .invoke("sound_file", &phone, json!({ "reason": "done" }))
            .await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["mimeType"], "audio/wav");
        assert_eq!(body["name"], "custom-done.wav");
        assert_eq!(body["data"], b64(&wav()));
        let (code, body) = s
            .invoke("sound_file", &phone, json!({ "reason": "error" }))
            .await;
        assert_eq!((code, &body), (200, &Value::Null), "{body}");
        assert!(!body.to_string().contains("PRIVATE"));

        let (code, _) = s
            .invoke("sound_file", &phone, json!({ "reason": "loud" }))
            .await;
        assert_eq!(code, 400, "the reason is checked");

        let viewer = s.share();
        assert_eq!(
            s.invoke("sound_file", &viewer, json!({ "reason": "done" }))
                .await
                .0,
            403
        );
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn push_tests_to_a_typed_address_need_full_access() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let full = s.device(DeviceLevel::Full);

        // No address anywhere: nothing to push, the browser shows its own notification.
        let (code, body) = s.invoke("test_notification", &phone, json!({})).await;
        assert_eq!((code, &body), (200, &Value::Null), "{body}");
        // The masked saved address means the saved one (none here).
        let (code, _) = s
            .invoke("test_notification", &phone, json!({ "ntfyUrl": MASKED }))
            .await;
        assert_eq!(code, 200);
        // A typed address: full only.
        let (code, body) = s
            .invoke(
                "test_notification",
                &phone,
                json!({ "ntfyUrl": "https://ntfy.sh/secret-topic" }),
            )
            .await;
        assert_eq!(code, 403, "{body}");
        assert!(body["error"].as_str().unwrap().contains("--pair --full"));
        // A refused address never echoes its topic.
        let (code, body) = s
            .invoke(
                "test_notification",
                &full,
                json!({ "ntfyUrl": "http://8.8.8.8/secret-topic" }),
            )
            .await;
        assert_eq!(code, 502, "{body}");
        let msg = body["error"].as_str().unwrap();
        assert!(msg.contains("phone push failed"), "{msg}");
        assert!(!msg.contains("secret-topic"), "{msg}");

        let viewer = s.share();
        assert_eq!(
            s.invoke("test_notification", &viewer, json!({})).await.0,
            403
        );
        s.stop().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn exports_of_unknown_agents_fail_and_viewers_are_refused() {
        let s = Running::start().await;
        let phone = s.device(DeviceLevel::Phone);
        let (code, _) = s
            .invoke("export_agent", &phone, json!({ "agentId": "nope" }))
            .await;
        assert_eq!(code, 404);
        let (code, _) = s.invoke("export_agent", &phone, json!({})).await;
        assert_eq!(code, 400, "the agent is required");
        let viewer = s.share();
        assert_eq!(
            s.invoke("export_agent", &viewer, json!({ "agentId": "a1" }))
                .await
                .0,
            403
        );
        s.stop().await;
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn exports_render_the_transcript_for_a_download() {
        use kvistcode_core::{CreateAgentRequest, Provider};
        let mock = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../kvistcode-core/tests/mock_acp.py"
        );
        std::env::set_var("KVISTCODE_GROK_COMMAND", format!("python3 {mock}"));
        let s = Running::start().await;
        let project = s.dir.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let account = s
            .core
            .accounts()
            .unwrap()
            .into_iter()
            .find(|a| a.provider == Provider::Grok)
            .unwrap();
        let agent = s
            .core
            .create_agent(CreateAgentRequest {
                provider: Provider::Grok,
                account_id: account.id,
                project_path: project.to_string_lossy().into_owned(),
                prompt: "export me: sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789".into(),
                title: Some("Fix: the/auth bug".into()),
                worktree: false,
                model: None,
                group_id: None,
                custom_agent_id: None,
                permission_mode: None,
                attachments: vec![],
                config_choices: Default::default(),
            })
            .await
            .unwrap();
        let phone = s.device(DeviceLevel::Phone);
        let (code, body) = s
            .invoke("export_agent", &phone, json!({ "agentId": agent.id }))
            .await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["fileName"], "Fix- the-auth bug.md");
        assert_eq!(body["mimeType"], "text/markdown");
        let md = body["content"].as_str().unwrap();
        assert!(md.contains("export me"), "{md}");
        assert!(!md.contains("abcdefghijklmnopqrstuvwxyz0123456789"), "{md}");
        let (code, body) = s
            .invoke(
                "export_agent",
                &phone,
                json!({ "agentId": agent.id, "format": "json" }),
            )
            .await;
        assert_eq!(code, 200, "{body}");
        assert_eq!(body["fileName"], "Fix- the-auth bug.json");
        let doc: Value = serde_json::from_str(body["content"].as_str().unwrap()).unwrap();
        assert_eq!(doc["agent"]["id"], json!(agent.id));
        s.stop().await;
    }
}
