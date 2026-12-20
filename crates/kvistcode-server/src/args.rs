//! Command line: a handful of flags, parsed by hand.

use std::path::PathBuf;

use kvistcode_core::Provider;

pub const HELP: &str = "\
kvistcode-server: Kvistcode without a window.

Runs your agents on this machine and serves the Kvistcode web app, which you open and
pair from any browser (the same app a phone uses with the desktop app).

USAGE
    kvistcode-server [OPTIONS]

OPTIONS
    --data-dir <path>   Where the server keeps its data (default: kvistcode-server in
                        your user data folder, separate from the desktop app's).
    --port <number>     Port to listen on (default: the saved one, 47821 at first).
    --lan               Listen on this machine's private network address, so other
                        devices on the same network can connect (plain HTTP).
    --https             With --lan: serve HTTPS with the server's own certificate (made
                        on first use, kept in the data folder). Browsers warn once;
                        check the fingerprint the server prints, then continue. Needed
                        for voice and other features browsers keep to HTTPS.
    --tailscale         Listen on this machine only and publish it to your tailnet
                        with Tailscale Serve (HTTPS). Recommended away from home.
    --no-tool-updates   Don't install or update agent tools, don't check provider
                        sign-ins or usage, and don't ask a login shell for PATH at
                        startup. For tests and sandboxes (also KVISTCODE_NO_TOOL_UPDATES=1).
    --pair              Print a new pairing link for the server already running on
                        this data folder, and exit.
    --full              With --pair: the link pairs with full access, for settings
                        that can run commands on this machine (agent commands,
                        MCP servers, terminals). Without it a device gets everyday
                        access: agents, prompts, approvals.
    --unpair-all        Sign out every browser and phone paired with the server
                        running on this data folder, and exit. Pair again with --pair.
    --sign-in <tool>    Sign this machine's user in to claude, codex or gemini, right
                        here in the terminal (installs Kvistcode's own copy first if
                        it's missing), and exit. A running server picks it up at once.
    --update            Update to the latest version now. A running server installs it
                        and restarts once no agent is working; otherwise the file is
                        replaced and you start it again.
    --now               With --update: restart the running server right away, even
                        while agents work (their turns are stopped).
    --rollback          Go back to the version the last update replaced (kept next to
                        the binary as kvistcode-server.previous), and exit. Restart
                        the server to run it. The server does this by itself when a
                        new version fails to start twice.
    --status            Show how the server is doing (address, uptime, updates,
                        devices, agents) and exit.
    --no-auto-update    Don't install updates by themselves (the web app still says
                        when one is out). By default the server installs updates
                        when no agent is working.
    -h, --help          Show this help.
    -V, --version       Show the version.

By default the server listens on 127.0.0.1 only. --lan and --tailscale can't be combined.
";

#[derive(Debug, PartialEq, Default)]
pub struct Args {
    pub data_dir: Option<PathBuf>,
    pub port: Option<u16>,
    pub lan: bool,
    pub https: bool,
    pub tailscale: bool,
    pub pair: bool,
    pub full: bool,
    pub unpair_all: bool,
    pub update: bool,
    /// `--update --now`: don't wait for the agents.
    pub now: bool,
    pub sign_in: Option<Provider>,
    pub rollback: bool,
    pub status: bool,
    pub no_auto_update: bool,
    pub no_tool_updates: bool,
    pub help: bool,
    pub version: bool,
}

/// On/off flags. They take no value: `--lan=false` must not turn LAN on.
const SWITCHES: &[&str] = &[
    "--lan",
    "--https",
    "--tailscale",
    "--pair",
    "--full",
    "--unpair-all",
    "--update",
    "--now",
    "--rollback",
    "--status",
    "--no-auto-update",
    "--no-tool-updates",
    "--help",
    "--version",
];

/// One of this command's own options (`--port` or `--port=5000`, say).
fn is_option(arg: &str) -> bool {
    let flag = arg.split_once('=').map_or(arg, |(f, _)| f);
    SWITCHES.contains(&flag) || ["--data-dir", "--port", "--sign-in", "-h", "-V"].contains(&flag)
}

pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut out = Args::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        // `--flag=value` as well as `--flag value`.
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (arg, None),
        };
        let mut value = |name: &str| {
            // `--data-dir --lan`: the value was left out, not a folder called "--lan".
            let next = || args.next().filter(|v| !is_option(v));
            inline
                .clone()
                .or_else(next)
                .filter(|v| !v.is_empty())
                .ok_or_else(|| format!("{name} needs a value"))
        };
        if inline.is_some() && SWITCHES.contains(&flag.as_str()) {
            return Err(format!("{flag} takes no value"));
        }
        match flag.as_str() {
            "--data-dir" => {
                let v = value("--data-dir")?;
                // Absolute from here on: agents, terminals and PATH entries resolve a relative
                // path against their own folder, not the one the server was started in.
                let dir = std::path::absolute(&v).map_err(|e| {
                    format!(
                        "couldn't tell where the data folder '{v}' is ({e}); give its full path"
                    )
                })?;
                out.data_dir = Some(dir);
            }
            "--port" => {
                let v = value("--port")?;
                out.port = Some(
                    v.parse::<u16>()
                        .ok()
                        .filter(|p| *p >= 1024)
                        .ok_or_else(|| format!("'{v}' isn't a port between 1024 and 65535"))?,
                );
            }
            "--lan" => out.lan = true,
            "--https" => out.https = true,
            "--tailscale" => out.tailscale = true,
            "--pair" => out.pair = true,
            "--full" => out.full = true,
            "--unpair-all" => out.unpair_all = true,
            "--update" => out.update = true,
            "--now" => out.now = true,
            "--rollback" => out.rollback = true,
            "--status" => out.status = true,
            "--sign-in" => {
                let v = value("--sign-in")?;
                out.sign_in = Some(match v.to_ascii_lowercase().as_str() {
                    "claude" => Provider::Claude,
                    "codex" => Provider::Codex,
                    "gemini" => Provider::Gemini,
                    _ => {
                        return Err(format!(
                            "--sign-in takes claude, codex or gemini, not '{v}'"
                        ))
                    }
                });
            }
            "--no-auto-update" => out.no_auto_update = true,
            "--no-tool-updates" => out.no_tool_updates = true,
            "-h" | "--help" => out.help = true,
            "-V" | "--version" => out.version = true,
            other => return Err(format!("unknown option '{other}' (see --help)")),
        }
    }
    if std::env::var_os("KVISTCODE_NO_TOOL_UPDATES").is_some_and(|v| v == "1") {
        out.no_tool_updates = true;
    }
    if [
        out.pair,
        out.unpair_all,
        out.update,
        out.sign_in.is_some(),
        out.rollback,
        out.status,
    ]
    .iter()
    .filter(|x| **x)
    .count()
        > 1
    {
        return Err(
            "--pair, --unpair-all, --update, --rollback, --status and --sign-in can't be combined; pick one".into(),
        );
    }
    if out.now && !out.update {
        return Err("--now only goes with --update".into());
    }
    if out.full && !out.pair {
        return Err("--full only goes with --pair".into());
    }
    if out.lan && out.tailscale {
        return Err("--lan and --tailscale can't be combined; pick one".into());
    }
    if out.https && out.tailscale {
        return Err("--tailscale is already HTTPS; --https goes with --lan".into());
    }
    if out.https && !out.lan {
        return Err("--https goes with --lan".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Args, String> {
        parse(args.iter().map(|s| s.to_string()))
    }

    #[test]
    fn parses_flags() {
        let a = p(&["--data-dir", "/x", "--port=5000", "--lan", "--pair"]).unwrap();
        assert_eq!(a.data_dir, Some(std::path::absolute("/x").unwrap()));
        assert_eq!(a.port, Some(5000));
        assert!(a.lan && a.pair && !a.tailscale);
        assert!(p(&["--unpair-all"]).unwrap().unpair_all);
        assert!(p(&["--update"]).unwrap().update);
        assert!(p(&["--no-auto-update"]).unwrap().no_auto_update);
        let full = p(&["--pair", "--full"]).unwrap();
        assert!(full.pair && full.full);
        assert!(!p(&["--pair"]).unwrap().full);
    }

    #[test]
    fn rejects_bad_input() {
        assert!(p(&["--port"]).is_err());
        assert!(p(&["--port", "80"]).is_err());
        assert!(p(&["--port", "abc"]).is_err());
        assert!(p(&["--lan", "--tailscale"]).is_err());
        assert!(p(&["--nope"]).is_err());
        assert!(p(&["--pair", "--unpair-all"]).is_err());
        assert!(p(&["--update", "--pair"]).is_err());
        let now = p(&["--update", "--now"]).unwrap();
        assert!(now.update && now.now);
        assert!(!p(&["--update"]).unwrap().now);
        assert!(p(&["--now"]).is_err());
        assert!(p(&["--now=yes", "--update"]).is_err());
        assert!(p(&["--full"]).is_err(), "--full needs --pair");
    }

    #[test]
    fn https_goes_with_lan_only() {
        let a = p(&["--lan", "--https"]).unwrap();
        assert!(a.lan && a.https);
        assert!(p(&["--https", "--lan", "--port", "5000"]).unwrap().https);
        assert!(!p(&["--lan"]).unwrap().https);
        let alone = p(&["--https"]).unwrap_err();
        assert!(alone.contains("--lan"), "{alone}");
        let tailscale = p(&["--tailscale", "--https"]).unwrap_err();
        assert!(tailscale.contains("already HTTPS"), "{tailscale}");
    }

    #[test]
    fn parses_sign_in() {
        assert_eq!(
            p(&["--sign-in", "claude"]).unwrap().sign_in,
            Some(Provider::Claude)
        );
        assert_eq!(
            p(&["--sign-in=Codex"]).unwrap().sign_in,
            Some(Provider::Codex)
        );
        let a = p(&["--data-dir", "/x", "--sign-in", "gemini"]).unwrap();
        assert_eq!(a.sign_in, Some(Provider::Gemini));
        assert_eq!(a.data_dir, Some(std::path::absolute("/x").unwrap()));
        assert_eq!(p(&["--lan"]).unwrap().sign_in, None);
        assert!(p(&["--sign-in"]).is_err());
        assert!(p(&["--sign-in", "grok"]).is_err());
        assert!(p(&["--sign-in", "claude", "--pair"]).is_err());
        assert!(p(&["--unpair-all", "--sign-in", "codex"]).is_err());
        assert!(p(&["--sign-in", "gemini", "--update"]).is_err());
    }

    #[test]
    fn on_off_flags_take_no_value() {
        let e = p(&["--lan=false"]).unwrap_err();
        assert!(e.contains("--lan takes no value"), "{e}");
        assert!(p(&["--https=0"]).is_err());
        assert!(p(&["--no-auto-update=yes"]).is_err());
        assert!(p(&["--lan"]).unwrap().lan);
        assert_eq!(p(&["--port=8080"]).unwrap().port, Some(8080));
    }

    #[test]
    fn a_relative_data_folder_is_made_absolute() {
        // Agents and terminals run in their project folder: a relative path would point there.
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(
            p(&["--data-dir", "kv"]).unwrap().data_dir,
            Some(cwd.join("kv"))
        );
        assert_eq!(
            p(&["--data-dir=a/b"]).unwrap().data_dir,
            Some(cwd.join("a/b"))
        );
        assert!(p(&["--data-dir", "kv"])
            .unwrap()
            .data_dir
            .unwrap()
            .is_absolute());
    }

    #[test]
    fn a_missing_value_is_not_taken_from_the_next_option() {
        for args in [
            &["--data-dir", "--port", "5000"][..],
            &["--data-dir", "--lan"],
            &["--port", "--lan"],
            &["--sign-in", "--update"],
            &["--data-dir", "--port=5000"],
        ] {
            let e = p(args).unwrap_err();
            assert!(e.contains("needs a value"), "{args:?}: {e}");
        }
        // A folder that only starts with a dash is still a folder.
        let a = p(&["--data-dir", "-kv"]).unwrap();
        assert!(a.data_dir.unwrap().ends_with("-kv"));
        let a = p(&["--data-dir=--lan"]).unwrap();
        assert!(a.data_dir.unwrap().ends_with("--lan") && !a.lan);
    }

    #[test]
    fn parses_rollback_and_status() {
        assert!(p(&["--rollback"]).unwrap().rollback);
        let a = p(&["--status", "--data-dir", "/x"]).unwrap();
        assert!(a.status && !a.rollback);
        assert!(p(&["--status", "--pair"]).is_err());
        assert!(p(&["--rollback", "--update"]).is_err());
        assert!(p(&["--status=yes"]).is_err());
    }
}
