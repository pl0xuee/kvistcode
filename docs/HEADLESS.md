# Running Kvistcode without a window

`kvistcode-server` is Kvistcode with no window. It runs your agents on a machine (a home server, a VPS, a spare laptop) and serves the same web app a phone uses with the desktop app. You open that app in any browser, on a phone or a desktop, and pair it the same way.

It has the agents, queue, schedules, triggers, budgets and the phone app's review and ship tools. It sends the same background alerts as the desktop app: Slack, Discord and webhook targets and phone pushes (ntfy), with the same quiet hours, per-alert switches and reminders for approvals left waiting (Settings → Alerts & sounds). In a browser it also has voice (dictation and the voice assistant; browsers allow the microphone only over HTTPS, so use `--tailscale` or `--lan --https`) and preview panes (served through the server, so a dev server on the box shows up in your browser). It does not have the desktop shell: no tray, hotkeys, or desktop notifications or sounds from the server itself.

## Install

For a step-by-step guide (and a note you can give an AI agent to do it for you), see [SERVER-SETUP.md](SERVER-SETUP.md). The short version, as your normal user:

```sh
curl -fsSL https://github.com/pl0xuee/kvistcode/releases/latest/download/kvistcode-server-install.sh | sh
```

It downloads the server for your machine (x86_64 or ARM64), checks the download, installs it to `~/.local/bin`, sets up the systemd user unit below, starts it and, on a terminal, prints a pairing link with full access for your own browser (`kvistcode-server --pair --full`). It never prints the link when its output isn't a terminal (a log, a CI job). Add `--tailscale`, `--lan` or `--local` to choose how it is reached (`--https` with `--lan` for HTTPS on your home network), `--no-service` to skip start-on-boot, or `--uninstall` to remove it. Running it again updates the server and keeps your choice.

To install by hand, download `kvistcode-server-<version>-linux-<arch>.tar.gz` and its `.sha256` from the [releases page](https://github.com/pl0xuee/kvistcode/releases/latest), check it with `sha256sum -c`, and copy `kvistcode-server` to `~/.local/bin`. It needs a Linux with glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36 and later).

## Updates

The server checks GitHub for a new version a minute after it starts and then every 6 hours. When one is out it downloads it, checks its signature (the same key as the desktop app's updater; an unsigned or wrongly signed download is refused), and installs it as soon as no agent is working. It also waits for work an agent left running in the background, for up to 4 hours. Then it stops cleanly and starts the new version in its place, keeping the same address and paired browsers.

- Update now: `kvistcode-server --update`, or **Settings → Update** in a paired browser (owners only). Both wait for working agents to finish; `kvistcode-server --update --now` and the browser's "Restart now" don't.
- `--no-auto-update` keeps the check and the notice but installs only when you ask.
- An agent waiting for an approval holds an update back for an hour at most. If the restart cuts off agents (that one, or working ones with `--now`), the new version resumes exactly those and sends an alert ("Kvistcode restarted for an update to 1.2.0: 2 agents resumed"). New installs also resume interrupted work by themselves after any restart (the "Auto-resume interrupted agents" setting).
- The version an update replaces is kept next to the binary as `kvistcode-server.previous`. If the new version fails to start twice in a row, the server goes back to the previous one by itself, sends an alert, and doesn't install that version again by itself. `kvistcode-server --rollback` does the same by hand.
- It can only replace a binary your user can write, so keep it in `~/.local/bin`, not `/usr/local/bin`.

## Build from source

The server serves the phone app and, for wide screens, the desktop app's UI from inside
the binary, so build both first.

```sh
cd apps/remote && npm ci && npm run build && cd ../..
cd apps/desktop && npm ci && npm run build:web && cd ../..
cargo build --release -p kvistcode-server    # needs cmake on PATH
```

The binary is `target/release/kvistcode-server`. Copy it anywhere on your PATH.

## Run

```sh
kvistcode-server
```

It prints the address and, when its output is a terminal, a one-time pairing link and a QR code. Under systemd (or with output to a file) it prints no link, because others may read the log: run `kvistcode-server --pair --full` for your own browser. It keeps running until you press Ctrl+C or stop it (SIGTERM). Agents are stopped cleanly on exit, as when you quit the desktop app.

| Flag | What it does |
| --- | --- |
| `--data-dir <path>` | Where the server keeps its data. Default: `kvistcode-server` in your user data folder (`~/.local/share/kvistcode-server` on Linux). It is never the desktop app's folder. |
| `--port <n>` | Port to listen on. Default: the saved one, 47821 at first. |
| `--lan` | Also reachable from your private network (plain HTTP). |
| `--https` | With `--lan`: serve HTTPS with the server's own certificate instead (see below). Refused with `--tailscale`, which is already HTTPS. |
| `--tailscale` | Reachable from your tailnet over HTTPS through Tailscale Serve. |
| `--pair` | Print a new pairing link for the server that is already running. |
| `--full` | With `--pair`: the link pairs with full access (settings that can run commands on the server). |
| `--unpair-all` | Sign out every paired browser and phone (and share link) of the running server. |
| `--sign-in <claude\|codex\|gemini>` | Sign in to a tool from this terminal (installs Kvistcode's copy first if needed), then tell the running server to check the account again. |
| `--update` | Update now: asks the running server to install the latest version, or replaces the binary if none is running. |
| `--now` | With `--update`: the running server restarts right away instead of waiting for working agents. |
| `--rollback` | Go back to the version the last update replaced (`kvistcode-server.previous`). Restart the server to run it. |
| `--status` | Show how the running server is doing: address, uptime, why it last started, updates, Tailscale, paired devices and working agents. The same block starts its diagnostics (without the address). |
| `--no-auto-update` | Tell you about new versions but don't install them by itself. |
| `--no-tool-updates` | Don't install agent tools, don't check sign-ins, don't update itself, don't run a login shell for PATH. For tests and sandboxes. |

With no `--lan` or `--tailscale` the server listens on `127.0.0.1` only. The flags are applied on every start; they are not remembered.

## Pairing

Open the pairing link (or scan the QR code) in the browser you want to use. The link works once and expires after 5 minutes. The browser trades it for its own access token and stores it; the link is then useless.

You can pair as many browsers as you like. For a new one, run this on the server while it is running:

```sh
kvistcode-server --pair --full     # your own browser: full access
kvistcode-server --pair            # a phone or another browser: phone access
# add --data-dir <path> to either if you used one
```

It asks the running server (over a private socket in the data folder, readable only by you) for a fresh link. Anyone who can run that command as your user can already read your data, so it adds no new exposure.

On a wide screen the server shows the desktop app's own UI instead of the phone app (switch with "Phone view" in Settings > About, or "Desktop view" in the phone app; the choice is remembered). A browser paired with plain `--pair` can run and answer agents in any permission mode, like a phone. Settings that run commands on the server (agent commands, MCP servers, terminals), accounts and keys need a browser paired with `kvistcode-server --pair --full`; pair only a device you trust that way.

Settings → Phone & remote lists every paired browser and phone, with its access and when it was last seen. In a browser with full access you can **Revoke** one there, rename it or change its access (a browser can't change its own). The phone app's Settings sheet has the same list (Paired devices): read-only with phone access; with full access it can sign another device out or pair one more. A device can also sign itself out with **Unpair this device** there, at any access level. The server forgets its token at once; a device that was offline at the time stays listed until you revoke it. Lost a device, or think someone else paired? Run `kvistcode-server --unpair-all` (add `--data-dir` if you used one). Every browser and phone is signed out at once and its live connection ends; pair the ones you keep again with `--pair`.

## Reaching it: LAN or Tailscale

- **Same network (home).** `--lan` listens on the machine's private address. Traffic is plain HTTP, so use it only on a network you trust. Add `--https` for HTTPS (below).
- **Away from home: use Tailscale.** `--tailscale` keeps the server on loopback and publishes it to your tailnet over HTTPS with Tailscale Serve. Nothing is opened to the internet. Install and sign in to Tailscale on the server and on the device first.
- **SSH tunnel.** `ssh -L 47821:127.0.0.1:47821 you@server` and open `http://localhost:47821`. Use the same port on both sides: the server only accepts requests addressed to its own port.

Do not put the plain HTTP port on the public internet.

### HTTPS on your home network (`--lan --https`)

Browsers only allow the microphone (voice), and a few other features, on HTTPS pages, and they mark plain HTTP pages "Not secure". `kvistcode-server --lan --https` serves everything over HTTPS: the phone app, the desktop UI, live updates and pairing. Pairing links and QR codes then start with `https://`.

No certificate authority will sign a certificate for a private address, so the server makes its own the first time: valid for 2 years, for the LAN address, the machine's name, `<name>.local` and `localhost`. It keeps it in `tls/` in the data folder (the private key is mode 0600) and reuses it across restarts. It makes a new one when the LAN address changes and a month before it expires; the fingerprint changes when it does.

The server prints the certificate's SHA-256 fingerprint at startup and with every `--pair`. The browser warns about the certificate the first time you open the link. **Check the fingerprint once:** open the certificate details from the warning (or the padlock), compare its SHA-256 fingerprint with the one the server printed, and only continue if they match. The app also shows it (Settings > About, or "This device" in the phone app), but that copy comes from the server itself, so compare with your terminal, not with the app.

Plain `http://` requests to the port are redirected to `https://`. The server doesn't send HSTS, so switching back to plain `--lan` keeps working. A browser paired over plain HTTP is a different site to the browser after the switch: pair it again with `kvistcode-server --pair`.

## Signing in to providers

The easiest way is from the browser: in a browser paired with full access, open Settings → Accounts and sign in there. The tool's sign-in runs on the server and its link and code show in the page. This works for every tool the server installs (Claude, Codex, Grok, Gemini, OpenCode and Cursor). You can also add API-key accounts there; the key goes to the server's secret store and is never sent back to a browser.

Over SSH, for Claude, Codex and Gemini:

```sh
kvistcode-server --sign-in claude     # or codex, gemini
```

It installs Kvistcode's own copy of the tool if it's missing, runs the tool's sign-in without a browser (it prints a link to open on any device, and may ask for a code back), and then has the running server check the account again. Each tool's own login works too:

```sh
claude          # then /login
codex login
NO_BROWSER=true ~/.local/share/kvistcode-server/runtime/agy/agy   # Gemini (Antigravity CLI)
touch ~/.gemini/antigravity-cli/kvistcode-authenticated          # after the Gemini sign-in
```

Each provider's "System" account uses that login, so agents pick it up on the next start. The phone app can't add accounts; use the desktop view in a browser with full access, or set the key in the tool's own config on the server.

Agent tools that Kvistcode installs itself are kept under the data folder and updated in the background (not with `--no-tool-updates`).

Tools you install yourself are looked up on PATH and then in `~/.local/bin`, `~/.claude/local`, `~/.npm-global/bin`, `~/.bun/bin` and mise's shims, each time they're needed, so one installed while the server runs is found without a restart. For anywhere else, set `Environment=PATH=...` in a drop-in (`systemctl --user edit kvistcode-server`).

## Run it as a service (systemd user unit)

The installer writes this for you. By hand, save it as `~/.config/systemd/user/kvistcode-server.service`:

```ini
[Unit]
Description=Kvistcode server
After=network-online.target
Wants=network-online.target

[Service]
ExecStart=%h/.local/bin/kvistcode-server --tailscale
Environment=PATH=%h/.local/bin:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
Restart=on-failure
TimeoutStopSec=30

[Install]
WantedBy=default.target
```

```sh
systemctl --user daemon-reload
systemctl --user enable --now kvistcode-server
loginctl enable-linger "$USER"        # keep it running after you log out
journalctl --user -u kvistcode-server  # its log (no pairing links: those only go to a terminal)
kvistcode-server --pair --full         # a pairing link for your own browser
```

The agents run as your user with your files. A user unit is deliberate: don't run it as root. To keep it away from your own files, give it a user of its own; see "Run it as its own user" in [SERVER-SETUP.md](SERVER-SETUP.md) for lingering, `systemctl --user` from `sudo -iu`, and reading its log (`sudo journalctl _SYSTEMD_USER_UNIT=kvistcode-server.service`).

## Where things live

All in the data folder (mode 0700):

| Path | What |
| --- | --- |
| `armada.db` | Agents, sessions and history (the file name is kept from the old app name). |
| `secrets.json` | Provider keys and tokens, one file, mode 0600, written atomically. Used because most servers have no OS keychain. |
| `remote.json` | Paired browsers (only a hash of each token), mode 0600. |
| `tls/` | With `--lan --https`: the server's own certificate (`cert.pem`) and its private key (`key.pem`, mode 0600). Delete the folder to get a new one. |
| `logs/` | Size-capped logs. Secrets are redacted. |
| `server.lock` | Held while the server runs; a second server on the same folder refuses to start. |
| `admin.sock` | The private socket `--pair`, `--status` and `--update` use (mode 0600). |
| `server-run.json` | This run's version and start, and how the last one ended (for `--status`). |
| `resume-after-update.json` | Agents a restart for an update cut off, until the new version has resumed them. |
| `update-pending.json`, `update-skip` | An update not yet proven to start, and a version that was rolled back. |
| `tmp/` | Agents' temp files, one folder per agent (mode 0700), given to them as `TMPDIR` and `CLAUDE_CODE_TMPDIR` so they don't fill `/tmp`, which is often a small RAM disk. Kvistcode removes an agent's folder with the agent and, while an agent isn't running, files in its folder untouched for a day. Settings → Storage shows the size and clears it. A `TMPDIR` you set yourself, or a sandbox, is left as it is. |

Back up the whole folder to move the server. Set `KVISTCODE_LOG` (a tracing filter such as `debug`) for more logging.

## Security notes

- Only one server per data folder. Two servers would corrupt each other's database, so the lock is exclusive.
- Pairing links are single use and last 5 minutes. The server and the installer print them only to a terminal, never to the journal or a log. Device tokens are stored hashed.
- The data folder must belong to you; the server makes it private (0700) and refuses to start if it can't.
- `--lan` serves plain HTTP. Use it only on a network you trust; anywhere else use `--tailscale`. With `--https` the traffic is encrypted, and once you've checked the fingerprint, nobody on the network can read or change it without the browser warning again. What it can't do: protect a first visit where you click through the warning without checking, or stand in for a certificate authority (every browser warns once). See [SECURITY.md](../SECURITY.md).
- Requests must carry the server's own Host and Origin, which blocks DNS rebinding and other websites from driving it.
- `secrets.json` is plain JSON protected by file permissions only, like `~/.ssh`. Anyone who can read your home folder can read it. Use disk encryption on a machine you don't physically control.
- A paired browser can start agents that run commands and edit files as your user. Treat pairing like giving someone a shell.
