<div align="center">

<img src="apps/desktop/src-tauri/icons/icon.svg" width="96" alt="Kvistcode icon" />

# Kvistcode

**Every coding agent, one calm place.**

Run Claude Code, OpenAI Codex, xAI Grok, local models and any ACP agent side by side,<br />
across all your accounts, each in its own git worktree.

[![CI](https://github.com/pl0xuee/kvistcode/actions/workflows/ci.yml/badge.svg)](https://github.com/pl0xuee/kvistcode/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/pl0xuee/kvistcode?include_prereleases&sort=semver)](https://github.com/pl0xuee/kvistcode/releases/latest)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platforms](https://img.shields.io/badge/platforms-Windows%20%7C%20Linux-lightgrey)
[![Support](https://img.shields.io/badge/Support-the%20project-4FC3F7?logo=githubsponsors&logoColor=white)](https://kvistcode.com/support/)

<img width="100%" src="docs/screenshots/mission-control.png" alt="Kvistcode's Mission Control, All agents tab: a grid of Claude, Codex and Grok agent cards. Some wait for an approval, an answer or a plan review (with Allow once, Deny, Answer and Review plan buttons), two are rate limited (Switch account, Resume), one is ready to review and several are working. The project list is on the left" />

[Install](#install) · [Server](#server-without-a-window) · [Local models](#run-models-locally) · [Shortcuts](#keyboard-shortcuts) · [Build](#build-from-source) · [Changelog](CHANGELOG.md)

</div>

> The screenshots come from Kvistcode's built-in demo data (fictional projects and accounts), not a real workspace.

## What it is

Kvistcode is a desktop app for running several coding agents at once. It drives each vendor's official agent runtime (it never reimplements an agent or scrapes a login), so your subscriptions are used the way the vendor intends. Every agent gets its own branch and working copy, and one live view shows who is working, who is stuck and who needs you.

There is also a phone companion and `kvistcode-server`, which runs the same app on an always-on Linux machine and serves it to your browser.

### Highlights

- Claude Code, Codex, Grok, Gemini CLI, OpenCode, local models (Ollama, LM Studio, any OpenAI-compatible server) and any [ACP](https://agentclientprotocol.com) agent.
- Several accounts per provider, each with its own isolated sign-in.
- Up to 8 agents side by side, each in its own git worktree.
- Mission Control: one queue for every approval, question, error and finished task.
- Review diffs, commit, merge and handle pull requests without leaving the app.
- Spending limits, usage per provider and account, and search across every conversation.
- Phone app and browser access, over Tailscale or your own network.

## Features

### Agents from every provider

- **Claude Code, OpenAI Codex and xAI Grok Build**, plus any agent that speaks the [Agent Client Protocol](https://agentclientprotocol.com) (Gemini CLI, Goose, OpenCode or your own), added with a connection test.
- **Local models** on Ollama, LM Studio or any OpenAI-compatible server. Free, no sign-in, and nothing leaves your computer unless you point at another machine. See [Run models locally](#run-models-locally).
- **Multiple accounts per provider.** Two Claude Max accounts and three ChatGPT accounts at once, each with its own login and usage meters. API keys go in your OS keychain. When an account hits its limit, Kvistcode can ask to continue on another one, or switch by itself.
- **Compare.** Send one prompt to several providers, read the answers side by side and keep the best. **Handoff** has one agent review another's work.
- **Import terminal sessions.** Continue a Claude Code or Codex session you started in a terminal, or open an agent's session in its CLI with **Open in terminal**.
- Agents keep running when you close the window (Kvistcode lives in the tray) and resume after a crash or reboot.

<img width="100%" src="docs/screenshots/compare.png" alt="Compare view: one prompt, 'Debounce the product search input', answered by Claude, ChatGPT (Codex) and Grok in three columns, each with its cost, tokens and file changes, Grok marked cheapest, and a Keep this one button under each" />

<img width="100%" src="docs/screenshots/accounts.png" alt="The Accounts page: a rate-limit setting (Do nothing, Ask me, Switch automatically), two Claude Max accounts, one with its 5-hour and weekly usage meters, a ChatGPT Pro subscription with its meters and an API-key account billed per token, and a Grok account that is not signed in with a Sign in button" />

### Conversations

- **A quiet timeline.** Tool calls and thoughts fold into one "Worked · N steps" line; answers, approvals, plans and errors stay in view.
- **What needs you stays pinned** above the message box: approvals, questions with pickers, plans to review, blockers and sub-agents with a timer.
- **Queue messages** while the agent works, then edit, drop or send one now. Paste or attach images and `@`-mention files.
- **Side questions.** `/btw <question>` asks about the agent's work in a separate read-only run, without interrupting it.
- **Pictures inline.** Screenshots an agent takes show as images, not file paths.
- **Two looks and nine themes.** Clean reads like a chat app; Terminal reads like Claude Code in a terminal. Six dark themes, three light, or follow the system.
- Every agent gets a short built-in guide to what Kvistcode can show it (question pickers, plan and permission cards, pictures, file links, the Preview pane), so it uses them.

<img width="100%" src="docs/screenshots/agent-conversation.png" alt="A Claude agent's conversation: a results table, a syntax-highlighted TypeScript block, then the end-of-turn card with three changed files, the turn's time and cost, and a Commit & merge button. The header shows the project, pull request #77 and an All changes button" />

<img width="100%" src="docs/screenshots/agent-activity.png" alt="The top of the same conversation: the prompt, its tool calls folded into a 'Worked · 4 steps' line, and a screenshot of a checkout page the agent captured, shown as a picture" />

### Workspace: terminals, files, scripts, preview

Each agent has a workspace panel (`` Ctrl+` ``) in its own folder:

- **Terminals**, with "Send to agent" to paste output into the message box.
- **Files**: browse, read and make quick edits.
- **Scripts** found in your project (npm, pnpm, yarn, bun, cargo, make, just, pytest, go), one click to run.
- **Live preview** of dev servers started by the agent or your terminals, beside the conversation.
- **Run from the chat.** Shell code blocks in replies have a Run button; risky commands ask first.

<img width="100%" src="docs/screenshots/workspace-panel.png" alt="The workspace panel under a conversation, Scripts tab open, listing the npm scripts dev, build and test and a cargo test script found in the agent's folder, each with a Run button" />

### Review and git

- **Worktree isolation.** Every agent gets its own branch and working copy. When main moves ahead, the header shows "main +3" and can update the branch.
- **Diff review** with syntax highlighting, per-file and per-hunk revert, a Viewed checkbox, and line comments that go back to the agent.
- **Commit, merge and pull requests.** The end-of-turn card offers the likely next step (Commit & merge or Open PR). The PR panel shows checks and review state, merges, and has **Fix CI** and **Address comments**.
- **Second opinion** (per project, off by default): another provider reviews each turn's diff and its findings show next to the lines.
- **GitHub issues**: start an agent on an issue, in a branch named after it.
- **Checkpoints.** Every message you send snapshots the agent's files first; "Restore to here" puts them back.

<img width="100%" src="docs/screenshots/review-diff.png" alt="The review sheet for 'Checkout totals off by a cent': one changed file, a red and green diff of totals.ts moving from rounded numbers to a Money type, Revert file, Revert hunk and Viewed controls, and a commit message box with Commit, Commit & merge and More buttons" />

<img width="100%" src="docs/screenshots/pr-merge.png" alt="The pull request panel opened from an agent's header: PR #91 into main, approved and ready to merge, with three passing CI checks and Address comments and Merge buttons. Below, a Codex approval for a prisma migrate command is pinned above the message box" />

### Mission Control and the grid

- **Needs you** lists every pending approval, question, error, spending hold and finished task, with keyboard triage (`J` / `K` / `E`).
- **All agents** shows the whole fleet live, as tiles or rows. **Board** shows one project in columns: Backlog, Working, Needs review, Done and Merged.
- **Side by side.** Ctrl+click agents in the list to tile up to 8; each tile is a full conversation.
- **Sub-agents** that Claude, Codex or Grok start appear as their own cards, with their tool calls inside.
- **Notifications** when an agent needs you: sounds, desktop notifications (with Approve / Deny on Linux), phone pushes via ntfy, and alerts to Slack, Discord or any webhook.

<img width="100%" src="docs/screenshots/agent-grid.png" alt="Seven agents of one project tiled in a grid: the same task answered by Grok, Codex and Claude, a finished agent with its changed files, and agents waiting for an approval, answers to two questions and a plan review, each with its buttons in the tile" />

### Search, usage and limits

- **Search every conversation** with `Ctrl+Shift+F` (or `?` in the command palette): messages, commands, file paths and plans, archived agents included. It runs on your computer only.
- **Usage** shows spend for today, 7 days, 30 days or all time, by provider, account, project or model.
- **Spending limits** per agent, per project or per day, in dollars, tokens or turns. At the limit the agent finishes its turn, then waits: raise the limit, continue once, or stop.
- **Storage** (Settings → Storage) shows the disk used by each agent's worktree, its build output and its temp files, and cleans them. By default, build output in worktrees idle for 7 days is removed, and agents' temp files after a day without use.

<img width="100%" src="docs/screenshots/search.png" alt="Conversation search in the command palette: the query 'retry' with matches grouped by agent, each showing the highlighted message, tool call or plan line and how long ago it happened" />

<img width="100%" src="docs/screenshots/spending-limit.png" alt="Mission Control's Needs you queue with 'Write e2e tests for checkout' paused at a spending limit: $3.08 of $3.00, with Raise limit by $5, Raise by $10, Continue once and Stop buttons" />

<img width="100%" src="docs/screenshots/storage.png" alt="Settings, Storage page: disk free space, Kvistcode's own data split into database, tools, voice models, pictures, logs and temp files with a Clear temp files button, automatic clean-up settings, and agent worktrees with their size, build output and a Clean button" />

### Automation

- **Schedules**: "every weekday at 9:00, check for dependency updates".
- **Triggers** start an agent when a CI check fails on a pull request, a comment mentions a word you choose, or a webhook arrives (Linear, Sentry, your own scripts). Each trigger has a daily cap and asks before acting unless you allow it.
- **Prompt templates**, **MCP servers** for every agent, and **project rules** (`CLAUDE.md`, `AGENTS.md`, permissions, hooks, worktree setup).
- **Kvistcode as an MCP server** (off by default): other MCP clients can list agents, read their status and diffs, and, if you allow it, start and message them.

### Voice

- **Dictation** (`Ctrl+Shift+D`): speech is transcribed on your computer with Whisper; audio never leaves it.
- **Voice assistant** (optional, off by default, `Ctrl+Shift+A`): ask what you missed or how a project is doing, start, message or stop agents, answer their questions, and work with their queue, reviews, issues and automations. It uses OpenAI's Realtime API or GPT-Live, so it needs an OpenAI API key, **sends your voice and what it reads for you (parts of code changes too, when you ask about them) to OpenAI**, and is billed per minute. It can never approve permissions, delete agents, commit or push. An optional wake phrase ("Hey Kvistcode") is detected on your computer; nothing goes to OpenAI until it is heard.

### Phone companion

Pair your phone with a QR code and run your agents from it, over Tailscale or on the same Wi-Fi: start agents, send prompts with photos, approve or deny, answer questions, review diffs, commit and merge, handle pull requests and follow sub-agents live. It has dark and light themes. **Read-only share links** let a teammate follow one agent.

<img width="100%" src="docs/screenshots/phone-companion.png" alt="Three phone screens of the companion app in the dark theme: the agent list with a '5 agents need you' banner, an agent working with a sub-agent, a running command and two queued messages, and a finished agent with a Done summary, 3 review findings and a Review & commit button" />

> **Remote access.** Choose **Tailscale** in Settings → Phone & remote: Kvistcode listens on this computer only and Tailscale shares it with your own devices over HTTPS. Local network access is plain HTTP, for networks you trust. Never expose the port to the internet.

### Safety and privacy

- **Sandbox** (per project, off by default): agents run in Bubblewrap on Linux or in a Docker container, with write access only to their worktree and no network unless you allow it.
- Each account runs in its own config folder (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `GROK_HOME`); API keys live in your OS keychain.
- Local-model agents talk only to the server you configure. Dictation runs on-device.
- On Linux, agents keep their temp files in Kvistcode's data folder, not in `/tmp`.
- Updates are signed and verified before installing.
- Checkpoints are local git refs under `refs/kvistcode/*`, never pushed on their own (but `git push --mirror` would send them). Credential files such as `.env` and `*.pem` are left out.
- Phone pushes say only which agent needs you unless you opt in to full text, with secrets scrubbed.

## Install

Download the installer for your system from the [latest release](https://github.com/pl0xuee/kvistcode/releases/latest):

| OS | Download |
|---|---|
| Windows | `-setup.exe` |
| Linux | `.AppImage`, `.deb` or `.rpm` |

On first run, setup installs the agent CLIs for you (with a private Node.js if you have none; no admin rights needed). Then sign in to each account on the Accounts page.

Kvistcode checks for updates shortly after launch and every 6 hours. Windows and AppImage installs update in place; `.deb` and `.rpm` installs link to the release page.

Upgrading from Armada? It is the same app under a new name: agents, settings and sign-ins carry over. The command is now `kvistcode` (on Linux, `kvistcode --new-agent` opens the New agent dialog), and new branches start with `kvistcode/`.

### Server without a window

Run your agents on an always-on Linux machine (home server, VPS, Raspberry Pi) and use the full app from any browser. One command installs it, starts it on boot and keeps it updated:

```sh
curl -fsSL https://github.com/pl0xuee/kvistcode/releases/latest/download/kvistcode-server-install.sh | sh
```

Step by step, including a note you can hand to an AI agent to do it for you: [docs/SERVER-SETUP.md](docs/SERVER-SETUP.md). Reference: [docs/HEADLESS.md](docs/HEADLESS.md).

### Run models locally

1. Install [Ollama](https://ollama.com) (or LM Studio) and start it.
2. In Kvistcode, open **Accounts → Add local model server**. Ollama and LM Studio are detected and their models listed; with Ollama you can download a recommended coding model from the app ("Get a model").
3. Start a new agent, choose **Local** and pick a model.

Ollama's own default context window (4k tokens) is too small for an agent, so Kvistcode starts local agents with a larger one that fits your memory; change it in the account's settings. A GPU with enough memory helps a lot, and small models can struggle with tool use and long tasks. Local agents run on the Codex CLI and need a server that supports the OpenAI Responses API.

<img width="100%" src="docs/screenshots/local-model-picker.png" alt="The New agent dialog with the Local provider and an Ollama server selected, and the model list open showing qwen3-coder:30b, gpt-oss:20b, devstral:24b and llama3.2:3b with their size, quantization and context length" />

## How it works

| Provider | Runtime | Protocol |
|---|---|---|
| Claude | Claude Code + [`claude-agent-acp`](https://www.npmjs.com/package/@agentclientprotocol/claude-agent-acp) | [Agent Client Protocol](https://agentclientprotocol.com) |
| ChatGPT | Codex CLI | `codex app-server` (JSON-RPC) |
| Grok | Grok Build | ACP (`grok agent stdio`) |
| Local | Codex CLI pointed at your Ollama / LM Studio / OpenAI-compatible server | `codex app-server` |
| Anything else | Gemini CLI (`gemini --acp`), Goose (`goose acp`), OpenCode (`opencode acp`), ... | ACP |

[`docs/PLAN.md`](docs/PLAN.md) is the original design, kept for history; [`CHANGELOG.md`](CHANGELOG.md) says what shipped.

The light themes (here, Titanium):

<img width="100%" src="docs/screenshots/light-theme.png" alt="An agent conversation in the light Titanium theme: a Codex agent migrating billing to PaymentIntents, waiting for approval to run a prisma migrate command, with Allow once, Always allow, Deny and Deny with a note buttons above the message box" />

## Keyboard shortcuts

Press `Ctrl+/` in the app for the full list; most shortcuts can be changed in Settings → Keyboard. In the server's web app on a Mac, the list shows the Mac keys.

| Shortcut | Action |
|---|---|
| `Ctrl+K` | Command palette (type `>` to start an agent, `?` to search) |
| `Ctrl+N` | New agent |
| `Ctrl+J` | Mission Control: Needs you (again for the next one) |
| `Ctrl+Shift+M` | Mission Control: All agents |
| `Ctrl+Shift+F` | Search every conversation |
| `Ctrl+1` to `9` | Jump to an agent, or to a tile in the grid |
| `Alt+Up` / `Alt+Down` | Previous / next agent |
| `Ctrl+B` | Show or hide the agent list |
| `` Ctrl+` `` | Show or hide the workspace panel |
| `Ctrl+Shift+P` | Show or hide the web preview |
| `Ctrl+Shift+R` | Review the agent's changes |
| `Ctrl+F` | Find in this conversation |
| `Ctrl+Shift+D` | Dictate |
| `Ctrl+Shift+A` | Voice assistant (when turned on) |
| `A` / `D` | Allow once / deny a pending approval |
| `J` / `K` / `E` | In Needs you: next / previous / done |
| `Esc` | Close a dialog, or stop the turn (twice from an empty message box) |

## Build from source

Prerequisites:

- Rust (stable) and Node.js 22
- `cmake`, a C++ compiler and libclang (dictation builds whisper.cpp)
- On Linux, the Tauri system libraries:
  ```bash
  sudo apt-get install -y \
    build-essential pkg-config cmake \
    libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev \
    libxdo-dev libssl-dev libasound2-dev libdbus-1-dev libclang-dev patchelf
  ```

```bash
# The phone companion is embedded into the desktop binary; build it first
# (release builds refuse to compile without apps/remote/dist).
(cd apps/remote && npm ci && npm run build)

cd apps/desktop
npm ci
npm run tauri dev      # run the app with hot reload
npm run dev            # UI only, in a browser, with a mock backend and demo data
npm run tauri build -- --no-bundle   # just the binary: target/release/kvistcode
npm run tauri build -- --config '{"bundle":{"createUpdaterArtifacts":false}}'   # installers for your OS
```

The first release build takes a while (link-time optimisation). A plain `npm run tauri build` fails at the end with "A public key has been found, but no private key", because only the maintainer's CI can sign update bundles; use one of the two commands above.

The screenshots above come from `npm run dev`; the phone companion has the same (`cd apps/remote && npm run dev`). Releases follow [`docs/RELEASING.md`](docs/RELEASING.md).

Handy tools for working on the core:

```bash
# One-click installer from the command line
cargo run -p kvistcode-core --example install -- /tmp/kvistcode-data all

# Drive a real agent end to end (prints every event, auto-approves)
cargo run -p kvistcode-core --example smoke -- /tmp/kvistcode-data ~/some/repo grok "Say hi"

# Point a provider at a development build of an agent
KVISTCODE_GROK_COMMAND="python3 my_agent.py" npm run tauri dev
```

## Project layout

```
crates/kvistcode-core/     agent supervisor, ACP + Codex clients, storage, accounts, installer
crates/kvistcode-remote/   phone server (HTTP + live updates, pairing), GitHub and git review
crates/kvistcode-server/   kvistcode-server: the core and the phone server, no window
apps/desktop/src-tauri/    Tauri shell: commands, tray, sounds, notifications, terminals
apps/desktop/src/          React UI
apps/remote/               phone companion (single-file web app served by the desktop app and the server)
docs/                      server, local models, release process, screenshots, design history
scripts/                   release notes and CI checks
```

## Contributing

Tests need no network or tokens (mock agents stand in for the real ones). CI runs all of these, so please run them before opening a pull request:

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
(cd apps/desktop && npx tsc --noEmit && npm test)
(cd apps/remote && npx tsc --noEmit && npm test)
python3 scripts/check_contract.py
python3 scripts/check_unix_tests.py
python3 scripts/check_docs.py
```

See [`CONTRIBUTING.md`](CONTRIBUTING.md) for details and [`SECURITY.md`](SECURITY.md) to report a vulnerability privately. For anything people using the app will notice, add an entry under `## Unreleased` in [`CHANGELOG.md`](CHANGELOG.md), written for them.

## Reporting problems

Open an issue at [github.com/pl0xuee/kvistcode/issues](https://github.com/pl0xuee/kvistcode/issues), or use **Report a problem** in the app's Help and support menu. You can also turn on **Agents can report Kvistcode problems** (Settings → New agents, off by default) and ask an agent to draft the issue: it leaves out anything private, shows you every word and posts only after you say yes. [How it works and what it sends](docs/REPORTING-PROBLEMS.md).

## Support

Kvistcode is free and open source. If it saves you time, you can help keep it maintained. It is entirely optional and unlocks nothing.

**By card (USD):** [GitHub Sponsors](https://github.com/sponsors/pl0xuee), one-time or monthly.

**With crypto:**

| Network | Address |
|---|---|
| Bitcoin | `bc1qytsjzn85eax5th8qdfvspluzlnfmempzcr7e8g` |
| Litecoin | `ltc1q29q307pv35z8sz8n0mtuvhz7xxeweuuf0vyfez` |
| Ethereum (ETH, and USDC on the Ethereum network) | `0x494b9d0Da5E587cF41468183Aa26a9B54432bF42` |
| Solana | `GNXW4PiETBs8tXNstYfhKsjQ2xkyfL3YosZ2Qm6a2Sts` |

The same addresses are listed, with QR codes, at [kvistcode.com/support](https://kvistcode.com/support/). If the two ever differ, don't send anything and open an issue. Crypto transfers can't be reversed, so check the network before you send.

## License

[MIT](LICENSE)
