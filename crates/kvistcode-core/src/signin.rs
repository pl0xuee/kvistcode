//! Signing in to an agent tool on a machine without a browser: which program and arguments
//! print a sign-in link (and maybe a code) instead of opening a browser, and reading that
//! link and code back out of what the tool prints. Shared by `kvistcode-server --sign-in`
//! (in a terminal) and the web app's sign-in (kvistcode-remote, in the browser).

use std::path::{Path, PathBuf};

use crate::gemini::{self, UsageCheck};
use crate::{providers, toolchain, Provider};

/// How a tool's sign-in goes once it has printed its link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flow {
    /// Open the link, sign in, and paste the code the page shows back into the tool
    /// (Claude Code's `claude auth login`). The tool exits when it's done.
    PasteCode,
    /// Open the link and type the code the tool printed into the page (Codex's
    /// `codex login --device-auth`). The tool waits and exits when it's done.
    DeviceCode,
    /// Like `PasteCode`, but the tool never says it's done: it opens its own prompt
    /// (Antigravity CLI). A usage check afterwards tells whether the sign-in took.
    Gemini,
    /// Any other tool's own login: whatever it prints.
    Other,
}

pub fn flow(provider: Provider) -> Flow {
    match provider {
        Provider::Claude => Flow::PasteCode,
        Provider::Codex => Flow::DeviceCode,
        Provider::Gemini => Flow::Gemini,
        _ => Flow::Other,
    }
}

/// The tool's name as the sign-in talks about it.
pub fn tool_name(provider: Provider) -> &'static str {
    match provider {
        Provider::Claude => "Claude Code",
        Provider::Codex => "Codex",
        Provider::Gemini => "Antigravity CLI",
        other => other.display_name(),
    }
}

/// The CLI the sign-in runs: the same one Kvistcode's own sign-in and agents use.
pub fn program(provider: Provider, data_dir: &Path) -> Option<PathBuf> {
    match provider {
        Provider::Claude => providers::claude_binary(data_dir),
        _ => providers::find_cli(provider),
    }
}

/// A program's arguments and the environment variables to add.
pub type ArgsAndEnv = (Vec<String>, Vec<(String, String)>);

/// Arguments and extra environment that make the tool sign in without opening a browser
/// here: it prints a link instead. `gemini_profile` is the Gemini folder to sign in (see
/// `gemini::default_profile`, `gemini::config_dir`). `None` for tools without one.
pub fn no_browser_args(provider: Provider, gemini_profile: &Path) -> Option<ArgsAndEnv> {
    match provider {
        Provider::Claude => Some((vec!["auth".into(), "login".into()], Vec::new())),
        Provider::Codex => Some((vec!["login".into(), "--device-auth".into()], Vec::new())),
        // Antigravity CLI has no login command: with NO_BROWSER it prints a sign-in link
        // and waits for the code.
        Provider::Gemini => Some((
            gemini::profile_args(gemini_profile),
            vec![("NO_BROWSER".into(), "true".into())],
        )),
        _ => None,
    }
}

/// Installs Kvistcode's own copy of the tool when none is found. Returns whether it had
/// to; fails only when there is still nothing to run afterwards.
pub async fn install_if_missing(
    provider: Provider,
    data_dir: &Path,
    log: toolchain::Log,
) -> Result<bool, String> {
    if program(provider, data_dir).is_some() {
        return Ok(false);
    }
    let name = tool_name(provider);
    log(&format!("Installing Kvistcode's own copy of {name}..."));
    if let Err(e) = toolchain::install(provider, data_dir, log).await {
        if program(provider, data_dir).is_none() {
            return Err(format!("couldn't install {name}: {e:#}"));
        }
    }
    if program(provider, data_dir).is_none() {
        return Err(format!("{name} isn't installed."));
    }
    Ok(true)
}

/// After the Antigravity CLI sign-in: whether it took (the usage check no longer asks to
/// sign in), and if so writes the marker Kvistcode looks for (see `gemini::google_sign_in`).
pub fn finish_gemini(check: &UsageCheck, profile: &Path) -> Result<(), String> {
    if matches!(check, UsageCheck::NeedsSignIn) {
        return Err(
            "the sign-in didn't take: Antigravity CLI still asks to sign in. Try again.".into(),
        );
    }
    gemini::mark_signed_in(profile)
        .map_err(|e| format!("couldn't save the sign-in in {}: {e}", profile.display()))
}

/// Terminal output as plain text: escape sequences (colours, cursor moves, OSC links) and
/// carriage returns removed. An OSC 8 link keeps its visible text.
pub fn plain_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                // CSI: parameters, then one final byte in @..~
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('@'..='~').contains(&c) {
                            break;
                        }
                    }
                }
                // OSC (and DCS, PM, APC): up to BEL or ESC \
                Some(']' | 'P' | '^' | '_') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1b' {
                            if chars.peek() == Some(&'\\') {
                                chars.next();
                            }
                            break;
                        }
                    }
                }
                // A charset choice takes one more byte.
                Some('(' | ')' | '*' | '+') => {
                    chars.next();
                }
                _ => {}
            },
            '\r' => {}
            c if c.is_control() && c != '\n' && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

/// What a sign-in printed so far.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// The sign-in link to open.
    pub url: Option<String>,
    /// A one-time code to type into the page (device sign-in).
    pub device_code: Option<String>,
    /// The tool asks for a code to be pasted back.
    pub asks_for_code: bool,
}

/// Reads the sign-in link, a device code and whether a code is asked for out of `text`
/// (plain text: see [`plain_text`]).
pub fn find(text: &str) -> Found {
    let urls = urls(text);
    let url = urls
        .iter()
        .find(|u| looks_like_sign_in(u))
        .or_else(|| urls.first())
        .cloned();
    let lower = text.to_lowercase();
    let asks_for_code = [
        "paste code",
        "paste the code",
        "paste your code",
        "paste the authorization code",
        "enter the authorization code",
        "authorization code:",
        "code here",
    ]
    .iter()
    .any(|p| lower.contains(p));
    Found {
        url,
        device_code: device_code(text),
        asks_for_code,
    }
}

fn urls(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = ["https://", "http://"]
        .iter()
        .filter_map(|p| rest.find(p))
        .min()
    {
        let tail = &rest[at..];
        let end = tail
            .find(|c: char| c.is_whitespace() || "\"'<>`".contains(c))
            .unwrap_or(tail.len());
        let url = tail[..end].trim_end_matches(['.', ',', ';', ':', ')', ']', '}']);
        if url.len() > "https://".len() {
            found.push(url.to_string());
        }
        rest = &tail[end..];
    }
    found
}

fn looks_like_sign_in(url: &str) -> bool {
    let u = url.to_lowercase();
    [
        "oauth",
        "authorize",
        "/auth",
        "auth.",
        "login",
        "device",
        "signin",
        "sign-in",
    ]
    .iter()
    .any(|k| u.contains(k))
}

/// A device code like `ABCD-1234`: on a line that talks about a code, or one of the two
/// lines after it.
fn device_code(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    for (i, line) in lines.iter().enumerate() {
        if !line.to_lowercase().contains("code") {
            continue;
        }
        for l in lines.iter().skip(i).take(3) {
            if let Some(code) = l.split_whitespace().find(|w| is_device_code(w)) {
                return Some(code.to_string());
            }
        }
    }
    None
}

fn is_device_code(word: &str) -> bool {
    let parts: Vec<&str> = word.split('-').collect();
    parts.len() >= 2
        && parts.iter().all(|p| {
            (3..=10).contains(&p.len())
                && p.chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        })
        && word.chars().any(|c| c.is_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_claude_codes_link_through_an_osc_8_hyperlink() {
        let raw = "Opening browser to sign in…\r\nIf the browser didn't open, visit:\r\n\x1b]8;;https://claude.ai/oauth/authorize?code=true&state=abc\x07https://claude.ai/oauth/authorize?code=true&state=abc\x1b]8;;\x07\r\nPaste code here if prompted > ";
        let text = plain_text(raw);
        assert!(!text.contains('\x1b'), "{text:?}");
        let f = find(&text);
        assert_eq!(
            f.url.as_deref(),
            Some("https://claude.ai/oauth/authorize?code=true&state=abc")
        );
        assert!(f.asks_for_code);
        assert_eq!(f.device_code, None);
    }

    #[test]
    fn reads_codexs_device_link_and_code() {
        let raw = "\nWelcome to Codex [v\x1b[90m0.175.0\x1b[0m]\n\x1b[90mOpenAI's command-line coding agent\x1b[0m\n\nFollow these steps to sign in with ChatGPT using device code authorization:\n\n1. Open this link in your browser and sign in to your account\n   \x1b[94mhttps://auth.openai.com/codex/device\x1b[0m\n\n2. Enter this one-time code \x1b[90m(expires in 15 minutes)\x1b[0m\n   \x1b[94mTAUR-20KIY\x1b[0m\n\n";
        let f = find(&plain_text(raw));
        assert_eq!(
            f.url.as_deref(),
            Some("https://auth.openai.com/codex/device")
        );
        assert_eq!(f.device_code.as_deref(), Some("TAUR-20KIY"));
        assert!(!f.asks_for_code);
    }

    #[test]
    fn prefers_a_sign_in_link_and_trims_punctuation() {
        let f = find("See https://example.com/docs. Then open (https://accounts.google.com/o/oauth2/auth?x=1).");
        assert_eq!(
            f.url.as_deref(),
            Some("https://accounts.google.com/o/oauth2/auth?x=1")
        );
        assert_eq!(find("nothing here").url, None);
        assert_eq!(find("plain http://x").url, None, "too short to be a link");
    }

    #[test]
    fn device_codes_need_a_code_line_and_capitals() {
        assert_eq!(find("Your code:\n  ab12-cd34").device_code, None);
        assert_eq!(find("Build 2026-12-09").device_code, None);
        assert_eq!(
            find("Enter code WXYZ-1234 at the page")
                .device_code
                .as_deref(),
            Some("WXYZ-1234")
        );
    }

    #[test]
    fn plain_text_drops_cursor_moves_and_carriage_returns() {
        assert_eq!(plain_text("\x1b[2K\x1b[1Gabc\r\n\x1b(Bdef\x07"), "abc\ndef");
    }

    #[test]
    fn flows_and_arguments() {
        let profile = Path::new("/p/.gemini");
        assert_eq!(flow(Provider::Claude), Flow::PasteCode);
        assert_eq!(flow(Provider::Codex), Flow::DeviceCode);
        assert_eq!(flow(Provider::Gemini), Flow::Gemini);
        assert_eq!(flow(Provider::Grok), Flow::Other);
        let (args, env) = no_browser_args(Provider::Gemini, profile).unwrap();
        assert!(args.contains(&"/p/.gemini".to_string()), "{args:?}");
        assert_eq!(env, vec![("NO_BROWSER".to_string(), "true".to_string())]);
        assert_eq!(
            no_browser_args(Provider::Codex, profile).unwrap().0,
            ["login", "--device-auth"]
        );
        assert!(no_browser_args(Provider::Grok, profile).is_none());
    }

    #[test]
    fn gemini_marker_is_written_only_when_the_sign_in_took() {
        let dir = std::env::temp_dir().join(format!("kvt-signin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(finish_gemini(&UsageCheck::NeedsSignIn, &dir).is_err());
        assert!(!gemini::google_sign_in(&dir).0);
        finish_gemini(&UsageCheck::Unavailable, &dir).unwrap();
        assert!(gemini::google_sign_in(&dir).0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
