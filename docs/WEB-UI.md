# The desktop UI in a browser (kvistcode-server)

`kvistcode-server` serves the desktop app's own React UI at `/desktop/` (wide screens get it at `/`). The goal is the same app as the desktop window, in looks and features, with nothing left over: every Tauri command is either served, adapted for a browser, or desktop-only for a reason a user can read. `python3 scripts/check_contract.py --release` enforces "nothing left over" before a release.

## How it fits together

```
browser: apps/desktop built with `npm run build:web` (dist-web, embedded in kvistcode-server)
  lib/host.ts              host = "server"
  lib/api.ts               every call goes through invoke(): Tauri IPC in the app, HTTP here
  lib/server/gate.ts       pairing, then GET /api/invoke: this browser's level + the served commands
  lib/server/transport.ts  POST /api/invoke/<command>, the event stream, browser-side commands
  lib/capabilities.ts      what is greyed out here, and why
server: crates/kvistcode-remote
  invoke.rs                the routes, device levels, the walk over the areas
  commands/mod.rs          AppState, ProviderCache, masking, shared helpers
  commands/<area>.rs       the shared command functions + that area's SERVED / dispatch
  lib.rs                   GET /api/events?ui=desktop (every event the window gets, masked)
desktop: apps/desktop/src-tauri/src/commands.rs  thin #[tauri::command] wrappers over commands::<area>
```

- `POST /api/invoke/<command>` takes the same JSON object the window passes to Tauri's `invoke` and answers the command's result as JSON (`null` for none) or `{"error": "..."}`. Bearer token in a header, never a cookie or the URL.
- `GET /api/invoke` answers `{"level": "phone" | "full", "commands": {name: level}}`. The web app reads it once after pairing; a feature lights up by itself when its command shows up there.
- `GET /api/events?ui=desktop` streams core events: the phone app's ones plus the desktop-only ones an area claims (`desktop_event`), with secrets masked. Terminal output and install logs (`streaming::full_only`, `Remote::publish_full`) go only to `full` devices' streams, on a channel of their own. `{"type": "resync"}` tells the page to reload its state.
- Both routes are the headless server's only: the desktop app's own phone server answers 404 to `/api/invoke` and `?ui=desktop`, like `/desktop/` (its paired phones keep the phone app's API).
- The browser mock (`lib/mock.ts`) still answers everything in dev and tests; it is unaffected.

## The command table: `scripts/web_commands/<chunk>.tsv`

One file per chunk, one row per Tauri command (plus web-only commands):

```
command <TAB> chunk <TAB> class <TAB> level <TAB> note
```

| class | meaning | level |
| --- | --- | --- |
| `served` | in its area's `SERVED`, the same shared code as the Tauri command | `phone` or `full` |
| `adapted` | works another way; the note says how. Level `-`: the browser does it itself (`browserCommand`), never sent to the server. Otherwise served, with a server variant | `-`, `phone` or `full` |
| `web-only` | served for the web app only; there is no Tauri command (something a browser adaptation needs from the server, like browsing server folders) | `phone` or `full` |
| `desktop-only` | never in the web app. The note is the user-facing reason shown on the greyed-out control | `-` |
| `not-yet` | still to do; the level is the planned one, the note any plan | any |

`python3 scripts/web_commands.py` regenerates `apps/desktop/src/lib/server/webCommands.gen.ts` (the desktop-only reasons) after you edit a note; `python3 scripts/web_commands.py --todo [chunk]` lists what is left.

`scripts/check_contract.py` fails when: a registered command has no row, or a row names an unknown command; the row's chunk, class or level disagree with the area file that serves it (`commands/<area>.rs` belongs to one chunk, below); a `SERVED` entry has no `dispatch` arm or the other way round; `invoke.rs`'s `areas!(...)` misses a file; the generated TS file is stale. With `--release` it also fails while any row is `not-yet`. CI runs it without `--release`; the release checklist in [RELEASING.md](RELEASING.md) runs it with.

Desktop-only is for what cannot make sense in a browser against a remote server: interface zoom (the browser has its own; CSS zoom throws popovers off), opening a local code editor. Everything else (voice, notifications, sounds, clipboard, exports, terminals, settings; the window title and tray badge become the tab's title and icon, the updater the server's) gets a browser version.

## Chunks: who owns what

Each chunk owns its TSV file, its area file(s) and the UI of its features. Moving a command to another chunk means moving its row and its code together, agreed with both owners.

| chunk | area file(s) in `crates/kvistcode-remote/src/commands/` | owns |
| --- | --- | --- |
| A | `settings.rs` | settings, onboarding, token saver, sandbox detection, alert tests, the phone server (pairing, share links), the local MCP server |
| B | `agents.rs`, `git.rs` | agent detail and config, fork/handoff, helpers, side questions, budget, auto-review, queue, permissions; diffs, checkpoints, commit/merge/ship/discard, patches, branch pushes |
| C | `github.rs` | pull requests, `github_*`, `pr_*`, issues |
| D | `projects.rs` | projects, folder browsing on the server, files for @-mentions, Files tab reads, images, instructions, skills, project permission rules |
| E | `accounts.rs` | accounts, providers, installs, logins, tool updates, companions, the ACP registry, local models |
| F | `automation.rs` | schedules, triggers, conversation search, external sessions, diagnostics, the board |
| G | `streaming.rs` | terminals and their output events, preview proxy and port probes, Tauri-channel commands, worktree hooks, full-only writes and command tests |
| H | `platform.rs` | notifications, sounds, focus, links, clipboard, exports and save dialogs, the pending navigation; every desktop-only row |
| J | `voice.rs` | dictation and Talk to Kvistcode, with the browser's microphone and speakers |

Dependencies between chunks: `github_login` (C) and `login_account` (E) run in a terminal, so they need G's terminal stream; the "Check for updates" controls stay desktop-only (H), but the server's own updater (`/api/server-update`, already in the phone app) should be offered in their place.

## Serving a command

1. **Shared function.** In your area file, move the body of the Tauri command into a `pub fn` / `pub async fn` over `&Core` (and whatever else it needs) that knows nothing about Tauri or HTTP. Make the `#[tauri::command]` in `apps/desktop/src-tauri/src/` call `shared::<area>::<name>(...)`. State that lives in the Tauri shell (terminals, the voice engine, the preview proxy) moves into a crate both can use, or gets a server counterpart owned by `Remote`.
2. **`SERVED`.** Add `("name", Phone)` or `("name", Full)` to your area's `SERVED` (rules below), and the name to `UPLOADS` if it can carry pictures (the large body limit; call `check_images`).
3. **`dispatch` arm.** Read the arguments into a `#[derive(Deserialize)] #[serde(rename_all = "camelCase")]` struct with `args(a)?` (names as api.ts sends them), call the shared function, return `to_json(result)` or `Ok(UNIT)`. Mask anything secret before it leaves (below). An empty area's `dispatch` is a placeholder: turn it into a `match command { ... _ => Err(not_served()) }` like `agents.rs`.
4. **Events.** If the window needs an event the phone app doesn't, claim it in your area's `desktop_event` (masked). One area per event; a test checks it. A Tauri window event (`listen("va-event")` in api.ts) can travel too: send `{"type": "window_event", "event": "va-event", "payload": ...}` and `api.ts`'s `listen` delivers it on the server host.
5. **Row.** Set the row in your TSV to `served` (or `adapted` / `web-only`) with the same level. Run `python3 scripts/check_contract.py`.
6. **Frontend.** Usually nothing: api.ts already calls the command through `invoke()`, which goes over HTTP on the server. Grey out controls with `<NeedsCommand command="name">` or `commandState("name")` (from `lib/capabilities.ts`) so they light up by themselves; add a line to `NEEDS` in `capabilities.ts` only for a feature that needs several commands. Anything the browser does itself (a notification, a sound, a download) goes in a new file in `apps/desktop/src/lib/server/browser/` that calls `browserCommand("name", (args) => ...)`; files there are loaded automatically.
7. **Tests** (below), then the checks in AGENTS.md plus `npm run build:web`.

## Security rules

- **Deny by default.** Only commands in an area's `SERVED` exist over HTTP; anything else is a 404, whatever the desktop app registers. Never add a catch-all.
- **Viewers never.** Share links (read-only, `Scope::Viewer`) cannot call `/api/invoke` at all, not even reads, and never get the desktop event stream. Don't add exceptions.
- **`full` level** (a browser paired with `kvistcode-server --pair --full`) for anything that can run a program or command of the caller's choosing (terminals, installs, custom agents, MCP tests, hooks), change sandboxing or a project's permission rules, read or change secrets or tokens (API keys, webhook URLs, pairing and MCP tokens), write arbitrary files, or reach other services on the server (the preview proxy, probing typed-in addresses). When in doubt, `full`.
- **Agent modes are not gated.** A `phone` device may pick any permission mode (Ask, Plan, Run without asking, Full access, bypass, ...) for new agents, running agents, schedules, triggers and new agents' default. The phone app's routes and `/api/invoke` give the same answer for the same token.
- **Mixed commands** stay `phone` and check `call.level` per field: `update_settings` accepts changes to custom agents, MCP servers, sandbox, worktree hooks and secret values only from `full` devices, and treats a value equal to `commands::MASKED` as "keep the stored one".
- **Mask what leaves the machine.** Settings go out through `commands::mask_settings` (via `AppState::mask_secrets` or the `SettingsChanged` event); local server addresses through `redact::redact_secrets`. Tokens, keys and webhook secrets never go to a `phone` device; mask them, or make the command `full`.
- **Redaction.** Errors leave through `ApiError` (its `From<anyhow::Error>` redacts) and argument errors through `args()`; never build an error that quotes a secret yourself. No secrets in logs (`redact.rs`).
- **In the UI.** A control that calls a `full` command: `NeedsCommand` (it greys out with the re-pairing hint for a `phone` browser). A setting `update_settings` only takes from `full` browsers: `NeedsFullAccess` around the control and `NeedsFullAccessNote` above the group (both in `components/ui/Unavailable.tsx`, from `fullAccessState()`). Settings kvistcode-server owns are `DesktopOnly` with the `desktopShell` (tray, launch at login, global shortcuts) or `remoteAccessSettings` (its start flags) capability.
- **Paths come from the server.** A browser can't pick a folder on the server: use D's folder browser, and validate paths in the core as the desktop does (project and worktree folders only).

## Known limits

- **Previews of apps with a client-side router.** A preview lives at `/preview/<cap>/` on the server's origin, and the page sees that in `location.pathname` (the proxy rewrites addresses the page asks for, not the address it reads back). A router that matches on the full path (React Router without `basename`, Vue Router's `createWebHistory()` without a base) finds no route and shows its 404 page; links it builds with `history.pushState` drop the prefix, so a reload lands outside the preview. Hash routing works, and so does setting the router's base from `location.pathname` up to the second `/` after `preview`. The desktop app gives each preview its own origin, so it doesn't have this limit.
- **Code previews (HTML artifacts)** load `/desktop/artifact.html`, a page with its own CSP (inline scripts and styles, `data:`/`blob:` images, no network) that renders the document from its URL fragment. The fragment never reaches the server. The frame is sandboxed without `allow-same-origin`, so the artifact can't read the web app's storage. The desktop app uses its own `kvartifact:` scheme for the same thing.

## Testing

- **Rust, over real HTTP.** Each area tests its commands in its own `#[cfg(test)] mod tests` with the shared harness in `invoke_tests.rs` (see `automation.rs`):

  ```rust
  let s = crate::invoke_tests::Running::start().await;   // a real server on a free port, memory secrets
  let phone = s.device(DeviceLevel::Phone);
  let (code, body) = s.invoke("search_conversations", &phone, json!({ "query": "x" })).await;
  s.stop().await;                                         // also removes its temp dir
  ```

  Cover: the phone/full split (a `full` command answers 403 to a phone device), masking (no secret value in the body or on `stream(.../api/events?ui=desktop)`), redaction of errors, and argument names. `invoke_tests.rs` keeps the cross-cutting tests (allowlist, viewers, levels).
- **Frontend.** `npm test` (vitest; `lib/server/*.test.ts` for the transport and extension points), `npx tsc --noEmit`, `npm run build:web`.
- **In a real browser.** `scripts/web_ui_smoke.mjs` drives the served UI through Chrome's DevTools protocol (pairing, creating an agent with the ACP mock, a prompt, a screenshot) and fails on any 4xx/5xx from `/api/invoke` or console error. Every `scripts/web_ui_smoke*.mjs` starts its own scratch server (temp HOME and data dir, memory secrets, `--no-tool-updates`, mock agents) and a headless Chrome with a temp profile (`--password-store=basic --use-mock-keychain`), and stops both by pid; `scripts/web_ui_smoke_lib.mjs` has that setup for new scripts. Each has its own ports (481xx–483xx; never 1420). `scripts/web_ui_smoke_all.sh [--build] [names…]` builds once and runs them all with a PASS/FAIL table (CI's `web UI smoke` job); a script that fails is run once more and shows `PASS (retried)` if it passes then, with the first try's log kept next to it, and one that fails twice fails the run. `SMOKE_PATIENCE` (default 2 on CI, 1 elsewhere) stretches every wait in the scripts. Every script finds Chrome through `findChrome` in the lib (`$CHROME`, else google-chrome-stable, google-chrome, chromium). With Playwright's chrome-headless-shell as `$CHROME` outside CI, the checks it can't run (browser notifications in H, looking inside the sandboxed preview frame in followups) show as `skipped: needs full Chrome` instead of failing; on CI they always run. For a new area write `scripts/web_ui_smoke_<chunk>.mjs` on free ports and add it to the list in `web_ui_smoke_all.sh`: `web_ui_smoke_A.mjs`, for example, walks setup and every Settings page as a `full` and a `phone` browser, and lists what is greyed out and why.
