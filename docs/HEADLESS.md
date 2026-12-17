# Running Kvistcode without a window

`kvistcode-server` is Kvistcode with no window. It runs your agents on a machine (a home server, a VPS, a spare laptop) and serves the same web app a phone uses with the desktop app. You open that app in any browser, on a phone or a desktop, and pair it the same way.

It has the agents, queue, schedules, triggers, budgets and the phone app's review and ship tools. It sends the same background alerts as the desktop app: Slack, Discord and webhook targets and phone pushes (ntfy), with the same quiet hours, per-alert switches and reminders for approvals left waiting (Settings → Notifications and Alerts). It does not have the desktop shell: no tray, hotkeys, desktop notifications or sounds from the server itself, voice, or preview panes.

## Install

For a step-by-step guide (and a note you can give an AI agent to do it for you), see [SERVER-SETUP.md](SERVER-SETUP.md). The short version, as your normal user:

```sh
curl -fsSL https://github.com/pl0xuee/kvistcode/releases/latest/download/kvistcode-server-install.sh | sh
```

It downloads the server for your machine (x86_64 or ARM64), checks the download, installs it to `~/.local/bin`, sets up the systemd user unit below, starts it and prints a pairing link. Add `--tailscale`, `--lan` or `--local` to choose how it is reached (`--https` with `--lan` for HTTPS on your home network), `--no-service` to skip start-on-boot, or `--uninstall` to remove it. Running it again updates the server and keeps your choice.

To install by hand, download `kvistcode-server-<version>-linux-<arch>.tar.gz` and its `.sha256` from the [releases page](https://github.com/pl0xuee/kvistcode/releases/latest), check it with `sha256sum -c`, and copy `kvistcode-server` to `~/.local/bin`. It needs a Linux with glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36 and later).

## Updates

The server checks GitHub for a new version a minute after it starts and then every 6 hours. When one is out it downloads it, checks its signature (the same key as the desktop app's updater; an unsigned or wrongly signed download is refused), and installs it as soon as no agent is working. Then it stops cleanly and starts the new version in its place, keeping the same address and paired browsers.

- Update now: `kvistcode-server --update`, or **Settings → Update** in a paired browser (owners only). Both wait for working agents to finish; `kvistcode-server --update --now` and the browser's "Restart now" don't.
- `--no-auto-update` keeps the check and the notice but installs only when you ask.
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

It prints the address, a one-time pairing link and a QR code, then keeps running until you press Ctrl+C or stop it (SIGTERM). Agents are stopped cleanly on exit, as when you quit the desktop app.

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
| `--no-auto-update` | Tell you about new versions but don't install them by itself. |
| `--no-tool-updates` | Don't install agent tools, don't check sign-ins, don't update itself, don't run a login shell for PATH. For tests and sandboxes. |

With no `--lan` or `--tailscale` the server listens on `127.0.0.1` only. The flags are applied on every start; they are not remembered.

## Pairing

Open the link the server printed (or scan the QR code) in the browser you want to use. The link works once and expires after 5 minutes. The browser trades it for its own access token and stores it; the link is then useless.

You can pair as many browsers as you like. For a new one, run this on the server while it is running:

```sh
kvistcode-server --pair            # add --data-dir <path> if you used one
```

It asks the running server (over a private socket in the data folder, readable only by you) for a fresh link. Anyone who can run that command as your user can already read your data, so it adds no new exposure.

On a wide screen the server shows the desktop app's own UI instead of the phone app (switch with "Phone view" in Settings > About, or "Desktop view" in the phone app; the choice is remembered). A browser paired with plain `--pair` can run and answer agents in any permission mode, like a phone. Settings that run commands on the server (agent commands, MCP servers, terminals) will need a browser paired with `kvistcode-server --pair --full`; pair only a device you trust that way.

Lost a device, or think someone else paired? Run `kvistcode-server --unpair-all` (add `--data-dir` if you used one). Every browser and phone is signed out at once and its live connection ends; pair the ones you keep again with `--pair`. There is no way yet to sign out just one device.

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

The server has no window, so sign in on the box over SSH. The easy way:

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

Each provider's "System" account uses that login, so agents pick it up on the next start. The phone app cannot add accounts, including API-key accounts: it has no screen or route for that. Add API-key accounts in the desktop app, or set the key in the tool's own config on the server.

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
journalctl --user -u kvistcode-server  # the pairing link is printed here at each start
```

To get a new link later: `kvistcode-server --pair`.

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
| `admin.sock` | The private socket `--pair` uses (mode 0600). |

Back up the whole folder to move the server. Set `KVISTCODE_LOG` (a tracing filter such as `debug`) for more logging.

## Security notes

- Only one server per data folder. Two servers would corrupt each other's database, so the lock is exclusive.
- Pairing links are single use and last 5 minutes. The server prints them to its output, so under systemd they land in the journal: anyone who can read your journal in those 5 minutes could pair first. If that matters, run `kvistcode-server --pair` from your own terminal instead. Device tokens are stored hashed.
- The data folder must belong to you; the server makes it private (0700) and refuses to start if it can't.
- `--lan` serves plain HTTP. Use it only on a network you trust; anywhere else use `--tailscale`. With `--https` the traffic is encrypted, and once you've checked the fingerprint, nobody on the network can read or change it without the browser warning again. What it can't do: protect a first visit where you click through the warning without checking, or stand in for a certificate authority (every browser warns once). See [SECURITY.md](../SECURITY.md).
- Requests must carry the server's own Host and Origin, which blocks DNS rebinding and other websites from driving it.
- `secrets.json` is plain JSON protected by file permissions only, like `~/.ssh`. Anyone who can read your home folder can read it. Use disk encryption on a machine you don't physically control.
- A paired browser can start agents that run commands and edit files as your user. Treat pairing like giving someone a shell.
