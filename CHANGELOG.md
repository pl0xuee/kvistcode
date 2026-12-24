# Changelog

What's new in each Kvistcode release. The section for a version becomes its GitHub release notes
and the notes shown by the in-app updater, so write for people using the app.
`scripts/release_notes.py` refuses to cut a release whose section is missing or empty (see
docs/RELEASING.md).

## v1.1.12 — 2026-12-24

- Phone: a conversation with many screenshots opens again instead of saying "Kvistcode took too long to respond." Each picture now loads when you scroll to it, so long conversations also open faster and use less data.

## v1.1.11 — 2026-12-23

**Voice assistant: a colleague who keeps an eye on your projects**

- Ask "what did I miss?" or "how is the shop project doing?" and it tells you what needs you first.
- It can do much more by voice: answer an agent's question, send a message now or after the current turn, sort out the queue, change an agent's model, hand work to another agent, start a helper, ask an agent about its work without interrupting it, and look at what an agent changed.
- It can work with reviews, checks, GitHub issues, the backlog and automations: run a review, send failing checks or review comments back to the agent, start an agent on an issue, run or pause an automation.
- It says what really happened: whether a message was read, queued or put on hold, and what a new agent is waiting for.
- "Undo that" takes back the last thing it did, if it can be taken back. The panel has an Undo button too.
- During a session it can tell you when an agent you use by voice finishes, fails or needs you. Choose which agents, or turn it off, under Settings > Voice > Speaks up by itself.
- Say "remember that…" and it knows it in every later session. Ask it to talk a certain way ("slower", "keep it short") and it keeps doing so; say "just for now" if it should not be saved. Both are listed in Settings, where you can change or remove them.
- It still can't approve what agents ask permission for, delete or archive agents, merge, or raise a spending limit.
- When you ask about an agent's code changes, parts of them are sent to OpenAI.

**Voice panel and sound**

- In a browser, the assistant's voice no longer crackles. It played in short pieces with too little slack between them; now it is one unbroken stream.
- With "Run actions without asking" on, the GPT-Realtime models no longer speak twice for every action.
- On speakers in a browser, the assistant no longer hears the end of its own voice and answers it.
- What you say right after the wake phrase is no longer lost while the session starts.
- The panel shows which model the session runs on and what the assistant is working on. The conversation stays readable after a session ends, and you can type instead of talk.
- A dropped connection picks up where it was, with the conversation so far. If you had just asked something, it is asked again; if an action was still waiting for you, the assistant says it was not done. In a browser, a session also survives a reload, and "Talk here" moves it to another window.
- You get a warning a minute before a session reaches its maximum length, with a "Keep going" button.
- New settings: whether agents it starts ask first or use your default mode, short tones, and a daily limit for what voice may cost. The Usage page shows the voice cost.

**Sub-agents**

- A copy of the main agent working in the background (shown as "Fork") no longer stays on "working" for up to half an hour after it has finished.

## v1.1.10 — 2026-12-22

- Voice assistant: you can now pick GPT-Live, OpenAI's newest kind of voice model, under Settings > Voice > Model. It keeps listening while it talks, and it can do everything in Kvistcode the other two models can. OpenAI bills it at about $0.05 for every minute a session is open. The default model has not changed.
- On a phone, opening another agent or project no longer pops up the keyboard every time.

The rest are fixes from a full check of the app.

**Agents and queue**

- Stop now works the moment you press it. It could be missed while an agent was starting, and pressing it just as a turn finished could leave the agent on "Working" forever and use up the next queued message.
- Stopping while a message is on its way to a working agent holds that message in the queue. Before, it could start the agent again right after the stop.
- A message put back in the queue after a crash or restart keeps its pictures, and the message that started the turn is no longer lost when you had sent another one after it.
- If an agent fails to launch after a cancelled start, you now see the error. Before, it stayed on "Starting".
- Checkpoints work again in projects that contain a new git repository without any commits.

**Worktrees, sandbox and automations**

- Sandboxed agents that are allowed to use the network can now look up addresses on Linux systems that use systemd-resolved.
- Turning a GitHub CI trigger back on no longer starts an agent for every pull request that failed while it was off.
- Starting a worktree agent in a folder that isn't committed to git now says so, instead of creating an agent that can't run.
- "Copy files" finds every matching file again in projects with very deep folders.
- Worktrees with git submodules can be deleted from the app. If a submodule holds work that isn't pushed, Kvistcode asks first.
- Windows: worktree setup and teardown commands that contain double quotes now run correctly.

**Phone and server**

- Commit, merge, delete, Send now and switching account finish even if the phone or browser loses its connection halfway.
- A message you are sending is kept if the page is closed or reloaded, and one you take out of the queue is no longer lost on a weak connection.
- Double-tapping Allow can no longer approve the next request before you have seen it.
- After a reconnect, statuses and approvals that failed to load are fetched again. Before, the phone could show old ones while saying it was live.
- If you close Commit & merge while it runs, a message tells you how it ended.
- "Stop & send" empties the message box right away and keeps what you type next. The new agent screen keeps the last words you typed before going back.
- An automatic update waits up to 4 hours for commands, helpers and workflows that agents left running, instead of ending them.

**Desktop**

- Files: unsaved edits are kept when you open another file from a link or type while a save is running, and Reload file asks before it discards them.
- Project rules and the pull request form keep what you typed when settings change or the form closes, and review comments added while others are being sent are kept.
- Leaving Home while an agent starts no longer pulls you back or lets you start it twice.
- Closing the command palette or search with Esc puts the cursor back in the message box, so the next letter you type can't answer an approval.
- Narrow windows and phone-width browsers: the Send button, the review window, the Usage page and the first-run setup fit the screen.

**Voice**

- In a browser, the assistant says why when it can't use the microphone, and picks up another one if yours is unplugged.
- With two browser windows open, "this agent" always means the one in the window where you started the assistant.
- Closing a tab while dictating no longer turns the wake phrase off.

## v1.1.9 — 2026-12-22

- Messages you send while an agent is working are no longer lost if you stop the turn before the agent reads them. Until the agent reads one, it shows "Waiting to be read". If you stop the turn first, the message is marked "Not delivered" and a note lets you send it again with Resend, on desktop and on the phone.
- If a turn ends by itself before the agent reads your message, the message goes back to the front of the queue and runs next. The same happens to messages left unread when Kvistcode closed: they come back in the queue, on hold.
- Steps no longer show a bare "Working…": a running command shows the command from the start, on the desktop and the phone (where "Working…" used to flash up first). A step the agent kept running while you sent a message stays one row and finishes properly, instead of leaving a second untitled row and the first one spinning forever.
- A step that has run for more than 30 seconds shows how long ("2m 14s"), and says "no output for 2m" when a running command has printed nothing for 2 minutes.
- Phone: a message you queue while the agent works goes straight into the queue above the message box. It no longer shows up in the conversation first and then jumps into the queue.
- Phone: when the connection comes back after a turn ended, the "Idle" status and the agent's last reply now appear together. Before, the "Working…" line could disappear a moment before the reply showed up.
- Phone: a connection that drops without closing is noticed within 30 seconds instead of 50, so the phone stops showing an old status sooner.
- Reviewing changes: "This turn" now shows up after a very quick turn too; before, it could be missing.
- Reviewing changes: deleting a file while the changes were loading no longer makes the review fail with an error.

## v1.1.8 — 2026-12-21

- On Linux, agents now keep their temp files in Kvistcode's data folder instead of /tmp, so a small /tmp can no longer fill up and break Claude Code. A temp folder you set yourself is left alone, and sandboxed agents keep their own private /tmp.
- Agents' temp files are removed when you delete or archive the agent, and after a day without use. Settings > Storage shows how much space they take and has a Clear temp files button.
- Kvistcode warns when the system temp folder is almost full, if it is on a different disk from Kvistcode's data.

## v1.1.7 — 2026-12-20

- Grid tiles: approval buttons such as "This session" and "Keep planning" now show their full names. In a very narrow tile the buttons wrap onto two lines instead of being cut short.
- Issues: if you aren't signed in to GitHub, the dialog shows a Sign in to GitHub button, and the issues load once you've signed in.
- Phone: if you install the app while using the light theme, its Android splash screen is light too.
- Keyboard shortcuts (Ctrl+/): the sheet is shorter, with no large empty gaps. The agent list has its own section, and Shift is written the same way everywhere.

## v1.1.6 — 2026-12-20

A big polish release: every screen of the desktop and phone apps was reviewed, cleaned up and made consistent.

### New

- Put agents side by side: Ctrl/Cmd+click an agent in the list, or choose "Show beside current", to add it to the grid (up to 8). Ctrl/Cmd+1-8 jump to its tiles. Eight agents now fit on a 1600x1000 screen and on smaller ones.
- Usage shows spend for today, 7 days, 30 days or all time, split by model and account, with a bar for each day, on desktop and on the phone. Spending by agents you delete still counts toward their project's budget.
- New agents can start from the current branch, the default branch (fetched first) or a named branch. Schedules and triggers can start from the current or the default branch.
- When main moves ahead of an agent's branch, the agent header shows "main +3". Click it to update the branch; Kvistcode tells you first if the update would conflict (needs git 2.38 or later).
- Compare puts agents side by side; pick one with "Keep this one".
- Schedules is now Automations, with Schedules and Triggers on their own tabs. Both list their recent runs and share one "Run without asking" control. Schedules can pick a model and effort, repeat every few hours, and skip a run while the last one is still working.
- Triggers can react to every event or only to the event types you choose. Triggers you already have keep firing on every event. Linear and Sentry webhooks give the agent a short summary (title, link, description or the key stack frames) instead of the raw payload, and new Linear and Sentry triggers start an agent only for new issues and alerts.
- New "Archive settled agents" on a project's menu. It skips working agents and agents with unmerged work, and one Undo puts them all back.
- "Open in terminal" resumes the agent's session in a terminal as the agent's account.
- The command palette finds any setting and jumps to it, and can start a new schedule, trigger, template or account, or pair a phone.
- Home opens with a live summary: what is working, what needs you, and today's spend against your daily cap, which turns amber at 80% and red at the cap.
- New "Tools & MCP" settings page for MCP servers and skills, for all projects or one.
- Keyboard settings: click a shortcut to change it or clear it. New shortcuts can open Projects, Board, Compare, Schedules, Usage and Accounts.
- The voice assistant can start local-model and custom agents.

### Phone

- The phone app has a light theme. It follows your phone's setting, or pick Dark or Light under Appearance.
- See a pull request's status and checks, mark it ready, merge it, ask the agent to fix CI, create a pull request and push branches, right from the agent screen. Merging warns when the pull request conflicts with its base branch.
- PR, review, rename and share actions now also work when the phone is paired with the desktop app, not only with kvistcode-server.
- Settings show which computer the phone is paired with and every paired device. From a browser with full access you can sign a device out or show a QR code to pair another one. Unpairing a phone signs it out on your computer too.
- When an agent hits a usage limit, the phone shows when it continues ("Continues 9:25 PM") and lets you switch account or choose not to resume.
- Auto-review findings show on the agent and can be sent to the agent or dismissed. Long-press a diff line to quote it in your message.
- Rename an agent and create or revoke share links from the agent menu.
- Sending needs a short hold and stopping a turn needs two taps, so a stray tap does nothing.
- Approving a plan offers the same first choice as the desktop app. "Approve" is now "Allow" and "With feedback…" is now "Give feedback…", as on the desktop.
- The inbox lists critical items first, and the connection pill only shows when you are not connected. The working line says what the agent is waiting for when it has been quiet for a while.
- Opening the Permissions setting on an agent no longer freezes the app.
- Buttons such as "Commit & merge", "Raise by 10 turns" and "Continue once" are no longer cut off on narrow phones, small buttons are easier to tap, and a long file path in an approval wraps at a folder.
- Text sizes follow the desktop's scale, headings are no longer in capitals, borders and secondary text are easier to see, and the status bar matches the app.

### Server

- If an update fails to start twice, kvistcode-server goes back to the previous version by itself, resumes the agents the update cut off, and tells you. `kvistcode-server --rollback` does it by hand.
- New `kvistcode-server --status` shows the version, address, uptime, why the server last started, update state, paired devices and busy agents. Diagnostics include the same block.
- After an automatic update, agents that were waiting for your approval are resumed, and a notice says how many came back. New installs resume interrupted work after a restart by default.
- A browser with full access can rename paired devices and choose phone or full access for each one. Unpairing from a browser or phone signs out only that device.
- Phone & remote shows how the server is reached and the command to change it. About has a Server card with uptime, updates, devices and agents. Settings say your keys are kept in a private file on the server.
- With full push detail and remote access on, tapping a push opens that agent, or the inbox for grouped alerts.

### Changed

- The old Classic layout is gone. If you had picked Classic, Kvistcode now opens in Clean.
- Approvals use the same words everywhere: Allow once, Always allow, Deny, Deny with a note. When you approve a plan, the highlighted button is the one the A key presses. A plan waiting for you shows in full under its own title, in the conversation and in Mission Control, and its card shrinks to one line while the approval waits above the message box.
- Finished turns are quieter: every fold says "Worked · N steps", the turn's time appears once, and background work is mentioned once. The working line stays still ("Thinking…" with a timer).
- Changes have one set of names: "This turn" and "All changes". The changed-files card shows one likely next step (Commit & merge or Open PR) and puts the rest under "…".
- Error cards always offer Retry when there is something to retry; "Switch account" and "Open settings" appear only when they help. A stopped agent keeps its message box, and sending a message resumes it.
- Board: finished agents no longer sit under Working. Agents with unmerged changes go to Needs review, the rest to a folded Done column, and Merged shows the last 14 days.
- Settings: one card per provider with one button to install or update, one Setup choice for models (Recommended, Save tokens or Custom), rate-limit failover only on the Accounts page, shorter text with details under "More". Claude's own sub-agents are "Sub-agents"; the AI review of a turn is "Second opinion".
- Setup asks how much agents may do on their own and only ticks tools you already have a sign-in for.
- The agent menu is grouped into Agent, Open and Share, the header warns when a spending limit is close, and tiles say when an agent needs you, hit an error or is rate limited.
- Text sizes, spacing, corners, shadows and icons follow one scale across the app, status colours are distinct in every theme, light themes are easier to read, and progress bars animate more smoothly.
- The README and the server guide cover the features above and no longer mention macOS, which has no build.

### Fixed

- A Codex approval answered with "Deny and stop" reads "Denied and stopped", not "Always denied".
- The rate limit is no longer shown twice in an agent's header, and its reset time no longer splits across lines in narrow tiles.
- Mission Control no longer shows "today: $0.00" before anything is spent.
- "Pair a phone…" opens Phone & remote at the pairing code.
- The details panel closes with Escape or a click outside, and its header lines up with the agent header.

## v1.1.5 — 2026-12-17

- Phone app: the conversation no longer hops up and down while an agent works. New text and steps stay in place under the "Working…" line, and the end of a turn no longer jerks the page.
- Phone app: the end of the conversation stays in view while you type a long message, when a card docks above the box, and when the keyboard opens. Sending a message brings you to the end, where it lands. Loading earlier messages no longer shows "New activity", and scrolling up while an agent works is no longer pulled back down.
- Server: an update waiting for agents to finish now says so ("Update waiting") instead of "Updating…", with a Restart now button in the title bar and in Settings. An agent stuck waiting for an approval no longer holds the restart back for more than an hour.
- Server: running the install command for an older version no longer downgrades a server that has already updated itself, and running it again no longer restarts the server (and its agents) when nothing changed.
- Security: a sandboxed agent can no longer get code run outside its sandbox by pointing its git folder at hooks it wrote; Kvistcode refuses to run git in such a folder. On Windows, a page open in the Preview can no longer embed Kvistcode itself.
- The webhook and local MCP ports can't be set to the remote control port any more (the phone would lose its connection), and the Preview never offers them as dev servers.
- Unsaved edits in the Files tab survive switching tabs, hiding the panel or opening another agent.
- Settings: the clean-up days and the helper model are saved when you leave Settings by keyboard too.
- No "done" or "needs you" pop-up for an agent you can already see beside the open one.
- Phone app: a message that fails to send is no longer lost if the page reloads; it comes back into the message box so you can send it again. Loading the oldest messages no longer makes the conversation jump.
- Security: with a project's sandbox on, its clean-up command (and a setup you retry after the agent has worked) now runs inside the sandbox, so an agent can't plant something that later runs outside it.
- Preview on the server: a preview's private address now ends 30 minutes after you stop using it (it was 12 hours), other websites can't read it even if they learn the address, and a previewed site's scripts can never run as the Kvistcode page.
- Server: other programs on the same computer can no longer pose as a device on your tailnet. After an abrupt stop, Kvistcode removes its old Tailscale sharing entry when it next starts.
- The Preview no longer offers the desktop app and a headless server on the same computer as each other's dev server, and no longer stays stuck on an old address that pointed at Kvistcode itself.
- `kvistcode-server --update --now` installs the latest version and restarts at once, without waiting for working agents.
- A question or approval that couldn't be sent no longer leaves a stuck entry behind, and one that arrives just as a turn ends stays answerable. Grok: a question Grok stops waiting for always closes, and one it asks twice is shown once.

## v1.1.4 — 2026-12-15

- The Preview pane no longer tries to show Kvistcode itself when the server is shared over Tailscale (it showed "refused to connect"). It now only offers your project's own dev servers.

## v1.1.3 — 2026-12-15

- Claude agents can ask you multiple-choice questions again: they show as a picker with buttons instead of a numbered list to answer by letter. The same goes for OpenCode and Antigravity agents.
- Codex and local-model agents can ask you questions as a picker in normal work too, not only while planning.
- Grok agents' questions now show as a picker as well, and close by themselves if Grok stops waiting for an answer.
- Every agent now knows what Kvistcode can show and do for it (the picker, plan and permission cards, pictures, file links, the Preview pane), from a short guide it reads when it needs to.

## v1.1.2 — 2026-12-15

- New Settings → Storage page: how much disk space each agent's worktree takes, how much of that is build output (target, node_modules, dist, .venv and the like), and what Kvistcode's own data uses. Clean one agent or all idle ones at once; your code, commits, `.env` files and uncommitted changes stay.
- Build output is now cleaned up automatically: when an agent is archived, and from worktrees idle for 7 days (change the days or turn it off in Settings → Storage). Agents that are working or setting up are never touched.
- Worktree folders left behind with no agent (after a crash, for example) are listed in Settings → Storage and can be removed there; their git branch is kept.
- Settings → Storage shows that it is measuring while it does, the total size of all worktrees, and Kvistcode's own data even when the disk's free space can't be read. In a browser paired with phone access it says which pairing it needs instead of an error.
- A warning when the disk Kvistcode uses is almost full (less than 10% or 10 GB left), as a notification, phone push and alert. On by default; quiet hours apply.
- Build output stays while the worktree is in use: by an agent you handed the work off to, a dev server the agent left running (also after you archive the agent, however long ago it started), or a script or command running in Kvistcode's terminal. A terminal waiting at its prompt doesn't count (on Windows, one you have typed a command in counts until you close it). Settings → Storage marks such a worktree "in use".
- A worktree in use is never listed as left behind, also when the agent's sub-folder is missing for now or while a new agent's worktree is still being made.
- Cleaning never removes a build folder reached through a link, or one with a repository anywhere inside it (such as a package you installed from git to edit, in `.venv/src`). Each folder is checked again right before it goes, and a worktree that has lost its `.git` file isn't cleaned.
- A left-behind folder that isn't a git checkout is shown as having unsaved changes before you remove it, since Kvistcode can't tell what in it is unsaved.
- Deleting an agent with its worktree counts new files as unsaved work even when the repository hides them from `git status`, so they are no longer deleted without asking.
- The model menu fits the window: Claude's effort levels sit in one row again instead of a long list, and any menu taller than the window scrolls.
- A model Claude Code no longer offers in a conversation shows by its name (such as "Opus 5.5") instead of its ID, with a note saying so.
- Right-click menus that are taller than the window now scroll too.
- Phone app: models show by name (such as "Opus 5.5") instead of their ID, here too.
- Phone app: "Delete all" and "Archive all" leave alone an agent that started working while you were confirming.
- Phone app: while Kvistcode is closed on a computer reached through Tailscale, the phone says "Can't reach Kvistcode" and reconnects by itself once it's back, instead of "Something went wrong".
- Phone app: on narrow phones, "Reconnecting" and "Offline" no longer cover the agent list's title.
- Phone app: an agent opened from a notification or link shows "Couldn't load this agent" with Try again when the agents can't load, instead of loading forever.
- Phone app: unsent drafts, attached photos, and reply reasons are no longer written back after you unpair, delete an agent, or revoke the phone.
- Phone app: an Undo toast after swiping to approve stays on screen until its timer runs out, even when other alerts arrive.
- Phone app: action buttons ("Switch account", "Approve", "Mark done") stack on narrow screens instead of cutting off.
- Headless server: a link that opens the code-preview page on its own can no longer read the browser's pairing token. Update the server.
- Headless server: two browsers saving settings at about the same time no longer lose each other's new MCP servers or alert targets, and a phone-level browser is no longer refused for a change it didn't make.
- Headless server: saving a workspace file larger than 256 KB, or a large CLAUDE.md or AGENTS.md, works from the browser.
- Headless server: alerts for an agent that asks or finishes right before the server stops still go out. `--pair` and `--unpair-all` keep working after a brief "too many open files" error, a self-update can't leave an empty binary after a power cut, and `--lan=false` is refused instead of turning LAN access on.
- Sandboxed agents can no longer change the repository's git settings, where a planted command would run outside the sandbox the next time an editor runs git.
- A review that says "No critical issues" no longer counts as a critical finding and starts an automatic fix. An automatic fix that couldn't be sent because you started a turn is no longer marked as sent.
- Approving worktree setup twice (from a second window or the phone) no longer runs it again while the agent works.
- A message sent while worktree setup is still running (or waiting for approval) is refused with a note instead of starting the agent early, before its first message. Stopping the agent or quitting during setup keeps that first message on hold in the queue instead of losing it.
- Deleting an agent while it was starting (or waiting to resume after a restart) no longer leaves a stray "Agent not found" error stored for it.
- Stop during a new agent's worktree setup now works: the agent no longer starts its first message once setup finishes. The message waits on hold in the queue and keeps the model you picked for it.
- A first message on hold after a Stop or a restart during worktree setup can't start the agent before setup is done, approved or skipped.
- Approving or retrying worktree setup while the agent works is refused, so setup no longer runs its commands under a working agent or shows it as idle while it waits for your approval.
- A closed /btw answer no longer opens again as more of it arrives. Account usage no longer jumps back to an older reading after "Check all".
- Pressing Enter to pick a Japanese or Chinese input candidate no longer submits a new board card or alert target.
- Restoring a checkpoint no longer overwrites or deletes files the checkpoint doesn't hold (such as ignored secret files); they are left as they are and listed. The safety checkpoint taken first never removes the one you are restoring.
- /btw side questions stop when their agent is stopped or deleted, and at most two run at once per agent.
- A message sent mid-turn whose delivery timed out is held in the queue with a note instead of being sent twice.
- A message sent right as you press Stop is no longer dropped: it runs once the agent has stopped.
- A review now covers a turn that ended while it was running, and an automatic fix is skipped if the code changed since the review started.
- Claude Code's Mode and Model pickers no longer disappear for agents that report them the older way. Codex's Reasoning picker shows the levels the chosen model supports. Cancelling /compact in Codex right after starting it now stops it.
- Files a repository asks to copy into new worktrees (such as `.env`) need your approval like its setup commands, and the approval card lists them. Skip copies only your own patterns.
- CI triggers skip pull requests from forks unless the trigger allows outside contributors.
- Starting with `--voice-assistant` when the app isn't running opens the assistant once the window is ready. A microphone that stops working during dictation ends the recording and says so, on the desktop and in the browser.
- Alerts that arrive after you already answered the question are dropped. Windows: clicking the tray icon hides the window again. Linux: pasting from a huge or stuck clipboard can't hang the app.
- Saving remembered model choices, helper models or local model preferences, and opening the voice settings, no longer freeze the window while the database or disk is busy.
- Local models: changing the context window or the model for condensing handoff briefs several times quickly no longer shows a false "Couldn't save", resets them, or keeps an older choice.
- Editors and terminals opened from Kvistcode no longer leave a finished process behind until you quit Kvistcode.
- macOS: the microphone permission prompt now says that the voice assistant sends your voice to OpenAI. Dictation and the wake phrase stay on your Mac.
- The timeline no longer leaves a gap after a long disconnect. Drafts in one tab no longer bring back sent drafts or erase another tab's drafts. Pressing Up twice quickly no longer says the queued message "already ran".
- Phone app: account and layout changes that arrive while the app loads are no longer lost.
- Headless server: the browser app no longer misses events that happen while it first connects.
- Headless server: each agent gets its own MCP token. Agents started over MCP always ask before acting, and an agent can only start or message agents sandboxed at least as strictly as itself.
- Headless server: the install before browser sign-in has a time limit and stops on Cancel. Testing an MCP server or custom agent from the browser keeps a renamed variable's value.
- Headless server: alerts held during quiet hours or a webhook failure are no longer stuck, and go to the target as it is when they leave. Quiet hours name the server's time zone.
- Headless server: phone-level devices can only create folders inside the home folder, and never hidden ones.
- Headless server: "New project" from a phone-level browser follows the same folder rules, and no phone-level browser can make a folder where keys, logins or Kvistcode's data are kept (such as `~/.ssh`).
- Headless server: those folder rules also hold when `~/.ssh` or `~/.config` is a link (into a dotfiles folder, say), for a data folder set with `--data-dir` or `XDG_DATA_HOME`, and for names typed in other upper or lower case on macOS and Windows.
- Headless server: a phone-level browser can't turn an existing empty folder outside the home folder, or in a key or data folder, into a new project either.
- At most 200 share links work at once. Past that, Kvistcode asks you to revoke some first.
- Headless server: failed sign-ins from a flood of made-up addresses can no longer make it use more and more memory.
- Headless server: keeps running on SIGHUP when started with `nohup`. Unpairing or revoking a device also ends the terminals it opened.
- A Claude account you added in Kvistcode no longer runs on a `claude setup-token` token exported in your shell; it uses its own sign-in.
- Claude and Codex accounts you added in Kvistcode no longer send their requests, and with them their sign-in, to a server address exported in your shell (`ANTHROPIC_BASE_URL`, `OPENAI_BASE_URL`); they talk to Anthropic and OpenAI directly. Your own account still follows your shell.
- Grok: when your shell sets `GROK_HOME`, your own account's status is read from that folder, the one your agents use, instead of showing as signed out.
- A tool check that hangs (a version manager's wrapper, say) is stopped together with everything it started when it times out, instead of leaving them running.
- An agent that can't use remote (HTTP) MCP servers says which ones it started without, instead of leaving them out silently.
- Leftovers from a Gemini (Antigravity CLI) download that was cut short are cleaned up by the next install.
- Gemini: the usage check for your own Google account reads the same profile your agents and your sign-in use. A usage line such as "Weekly: 35% used, resets in 1 day 5 hours" is no longer shown as the 5-hour limit.
- Setting up tools: Gemini shows as done right away when it is already installed, instead of waiting for the other tools.
- Agents waiting out a rate limit know when it resets from messages such as "wait 5 minutes and try again" or a reset time at the end of a sentence, instead of guessing.
- Searching conversations with text that holds an invisible control character (pasted from a terminal, say) finds matches instead of showing an error.
- Triggers are no longer lost if the computer loses power just as one is saved.
- A dictation model download cut short by quitting the app no longer leaves a hidden file of up to a gigabyte behind; the next download removes it.
- The larger dictation models now download on slower connections too, instead of stopping after a minute with "download interrupted".
- If you go back to this version from a newer Kvistcode, a trigger the newer one made no longer takes all your other triggers with it: they keep working, and that one is kept for when you update.
- A rate limit message that names only a month (such as "resets in November") is no longer read as a reset at midnight.
- Local models: a virtual machine's or server's display adapter is no longer called an "Intel GPU".
- Headless server: two servers (or `--update`) updating the same installed copy at once can no longer leave it unable to start.
- Headless server: alerts held back by the rate limit when the server stops or updates no longer go out for an event you switched off for that target meanwhile.
- Headless server: its log in the journal or `nohup.out` no longer has colour codes around every line, and the "Need a new link?" command works when the data folder's path has spaces or was given relative.
- Headless server: started with a relative `--data-dir` (such as `--data-dir kv`), agents can start with the Claude Code and Codex copies Kvistcode installed for them.
- Headless server: an alert for an agent that asks, fails or finishes just as the server stops or updates is no longer lost to the rate limit.
- Headless server: after `--pair --full`, the "Need a new link?" command asks for full access again.
- Headless server: Ctrl+C or a stop while it waits for Tailscale at startup ends agents and cleans up like any other stop.
- Headless server: `--update` run while the server is already looking for an update waits for that instead of failing.
- Headless server: an update file left half-installed by a crash is removed by a later update.
- Headless server: an option left without its value (`--data-dir --port 5000`) is reported instead of the next option being taken as the value.
- A deleted agent no longer pops back up for the few seconds before it's gone when a slow reply or a reconnect arrives meanwhile.
- Scrolling up a long conversation while the browser app reconnects no longer leaves part of it missing.
- Headless server: when the browser app can't load agents, after a reconnect or when the page opens, it keeps trying by itself instead of showing old ones. An open conversation that couldn't update after a reconnect tries again too, and says so with Try again.
- Text typed while new agents start is no longer erased when they start. A prompt that did start after you closed the New agent dialog isn't offered again as "Not sent last time", also when you open the dialog again while its agents are still starting; that new dialog stays open, and a note says they started, with Open. If none started, the prompt comes back.
- Pressing Enter or Esc to pick a Japanese or Chinese input candidate in Find no longer jumps to the next match or closes Find.
- Headless server: Schedules show the next run in the server's time zone (matching its real offset even if the zone name is stale, and accurate across daylight-saving changes), Budgets say daily limits reset at midnight in the server's time zone, and Search and the webhook listener say "on the server" instead of "on this computer".
- Clicking "Import GitHub issues" on the Board again while it imports no longer adds every issue twice, waits until the project's backlog has loaded, and skips issues an active agent is already working on.
- The last step of first-run setup no longer offers "Skip setup" next to "Launch Kvistcode".
- Settings → Projects: the Auto-review tab (and Sandbox, in smaller windows) is no longer cut off at the right edge; wrapped tab and provider rows wrap cleanly at their own width instead of stretching a single choice across the whole row.
- In narrow windows the title bar's buttons no longer overlap (including when an update pill is showing), select lists fit inside short windows and scroll, a schedule's next run and the account usage bars are no longer cut off or squeezed together, and "Schedules" in the side bar fits.
- A message that couldn't be sent comes back into that agent's message box, with its pictures and pastes, also when you switched agents or closed and opened the conversation meanwhile.
- Unsent drafts are no longer deleted when an agent's update arrives before Kvistcode has loaded its agents.
- Pressing Esc to drop a Japanese or Chinese input candidate no longer closes the reason box for a denied request, plan feedback or an "Other" answer.
- Undoing an agent's delete keeps the size of its tile in the grid, also when the agents were reloaded meanwhile.

## v1.1.1 — 2026-12-12

- Headless server: Claude agents' shell commands no longer end in a hook error, and they can start helpers again. The server didn't answer the hooks it sets up for them (tidying command output and choosing the helper model); only the desktop app did.
- After Kvistcode or the server is upgraded while it runs (a package update, the server updating itself), new Claude agents' hooks keep working until the restart.

## v1.1.0 — 2026-12-09

- **The full desktop app in your browser.** `kvistcode-server` now serves the same interface as the desktop app at its address: projects, agents, Review, Settings, first-run setup, schedules, triggers, Mission Control, the terminal, scripts, previews, pull requests and GitHub issues, accounts and tool installs, local models, voice, notifications and alert sounds. The phone app stays as it is. Features that only make sense on a desktop show greyed out with the reason.
- Pairing levels: a browser paired with `kvistcode-server --pair` can work with agents in any mode, review and commit. Running commands, terminals, hooks, keys and tokens need a browser paired with `kvistcode-server --pair --full`; with phone access, MCP addresses, webhook addresses and keys stay hidden, and the Files tab won't open the home folder, Kvistcode's data folder or key stores.
- HTTPS on your network: `kvistcode-server --lan --https` (and the installer's `--lan --https`) serves the web apps with the server's own certificate, so voice and other HTTPS-only browser features work. Check the fingerprint it prints once. Webhook addresses then start with https:// too.
- Sign in to Claude, Codex and Gemini accounts and to GitHub from the browser: open the link, paste the code, done. `kvistcode-server --sign-in` waits for an install the running server already started instead of clashing with it.
- The server sends Slack, Discord, webhook and phone (ntfy) alerts when an agent needs you, finishes or fails, with the same quiet hours, per-alert switches and approval reminders as the desktop app. "Send test" uses the saved address.
- Voice in the browser: dictation, Talk to Kvistcode and the wake phrase, with the speech model and your OpenAI key on the server. They need HTTPS (`--lan --https` or Tailscale) and say so on plain http.
- Previews in the browser are served from the server's own address and sandboxed: a previewed page can't clear Kvistcode's storage, sign you out or set cookies for the server. Unpairing a device closes the previews it opened.
- The browser app reconnects by itself (also in a background tab), shows a banner while the server is away, drops agents deleted in the meantime, picks up settings changed elsewhere after a server restart, and never sends a new agent or prompt twice after a dropped connection. The update pill updates the server and the page reloads when it's back.
- A folder browser for the server's folders wherever the app asks for a folder, with breadcrumbs, hidden folders, git repos marked, new folders and recent folders.
- `kvistcode-server --pair` works as soon as the server answers, so scripts and service setups can pair right after starting it. Stopping the server sends alerts that were waiting to go out instead of dropping them.
- On a server started with `--no-tool-updates`, a missing tool's message no longer says Kvistcode will install it.
- Headless server: sign in from the server's terminal with `kvistcode-server --sign-in claude`, `--sign-in codex` or `--sign-in gemini`. It installs the tool first if needed, works without a browser on the server (you open the printed link wherever you are and paste the code back), and tells the running server to check the account again.
- Headless server: tools you installed yourself in `~/.local/bin` (such as Claude Code from its official installer) are found even when the service starts with a bare PATH, or when you install them after the server started. The installer also writes that PATH into the service.
- Headless server: when an agent needs a tool that isn't installed yet, the server installs it right away instead of up to six hours later, and the error says so instead of pointing to a settings page the web app doesn't have.
- Accounts say why they're signed out, show "Not set up" for tools that were never installed, and have a "Check again" button. The server also re-checks signed-out accounts every 10 minutes and after an agent finishes a turn, so a sign-in done over SSH shows up by itself.
- Phone and web app: delete agents (with a second confirmation when that would lose unsaved work), archive or delete from a row's menu without opening the agent, and archive or delete all of a project's agents from its heading.
- Phone and web app: New agent has a folder browser for the server's folders, your recent folders, and offers to create a folder that doesn't exist yet. The agent's header has a visible Review button, and the message box puts the agent's mode first, like the desktop app.
- Text in HTML code previews no longer disappears on a dark system theme.
- A turn's "Turn diff" button no longer stays hidden when the turn starts and finishes while the conversation is still loading.
- A side question (`/btw`) whose answer comes back very quickly no longer stays on "Thinking".
- Docs: running the server as its own unprivileged user, including how to use `systemctl --user` and read its logs from an admin account.

## v1.0.6 — 2026-12-07

- Phone app: fixed the "agent is working" indicator repeatedly disappearing and coming back. Sub-agent timers now adjust for clock differences between your phone and computer, finished helpers no longer re-trigger the indicator, brief turn transitions keep background work steady while refreshing, and live events are applied before state snapshots.
- Phone app: "Stop & send" now stops the turn and runs your message next instead of pausing it in the queue; pinch-zooming no longer lifts the message box; bottom safe-area spacing above the composer is fixed; long button pairs no longer overflow on narrow phones; approval sheets stay open on retry; tapping a file in Review opens collapsed diffs; and diffs with `-- ` / `++ ` lines no longer split into extra files.
- Security: tightened sandboxing so `~/.claude.json`, `~/.claude/settings.local.json`, missing hook/plugin folders, `.git` directory replacement, `/btw` side questions, and Docker Windows/colon paths are all covered; switching out of Full access to "Ask first" now stays on "Ask first" after restarting or spawning helpers; and Codex no longer drops sandbox policy changes across `/compact` or failed turns.
- Desktop fixes: the dictation shortcut (`Cmd/Ctrl+Shift+D`) now works from Home and outside a focused message box; Minimal look's Home button returns to the start screen; Cursor no longer spins on "Setting up…" or breaks "Install everything"; Omarchy accounts no longer warn that they aren't running; Voice confirmation `Enter`/`Esc` works over diff reviews and voice sessions no longer get stuck on Thinking; custom Ollama downloads show progress and cancel; Mission Control protects plan approvals from single-key shortcuts; Command Palette confirms before shutting down a busy agent; and Preview stops polling while the window is in the background.

## v1.0.5 — 2026-12-05

- Helper agents start once. Claude named its own model when it started a helper, Kvistcode switched it to your helper setting, and auto mode refuses a call that was changed after Claude wrote it, so every helper failed once and was started again. Claude agents are now told your helper model and effort up front, and are told again with your next message if you change it while they run. Explore and other built-in helper types keep their own model.
- Security: an agent in a sandbox can no longer leave behind commands that run outside it later. Its provider's hook, MCP and plugin settings and the project's git hooks are read-only inside the sandbox.
- Security (Windows): clicking a file link in an agent's reply can no longer run a command hidden in the file's name when it opens in VS Code, Cursor or Windsurf.
- Security: Omarchy's model key is only sent to `localhost` or a loopback address on this computer.
- Headless server: the pairing link is no longer written to the system log. When the server runs as a service, get a link with `kvistcode-server --pair`, as the installer already does.

## v1.0.4 — 2026-12-02

- Omarchy's local models: on Omarchy 4.6 or later, Kvistcode finds the models you set up with `omarchy models` and offers them first when you add a local model account. You type no address or key. A model that isn't running is started when an agent needs it, which can take a minute the first time. Agents drive it like any other local model, and nothing goes to a cloud provider.
- Installing Cursor from Kvistcode works on Linux: its own install script now runs in the install window, where you can see the command and answer what it asks.
- The provider choice in Add account wraps onto two rows instead of running off the side of the window, so "Local" is always visible.

## v1.0.3 — 2026-12-02

- Talk to Kvistcode: pick the voice model in Settings → Voice. **Cheaper (default)** costs about a third as much and handles everyday requests well; **Best quality** is OpenAI's strongest voice model, better with names and numbers, noisy rooms and multi-step requests. OpenAI retired the old model, so if you used it you are moved to Best quality, which costs the same. The cost estimate now uses the prices of the model you picked.
- Talk to Kvistcode fixes: muting or asking something while it connects is no longer ignored; it no longer gets stuck when OpenAI refuses a reply; turning it off in Settings, switching its account or deleting that account ends a running session; confirmation cards can be answered while a diff review is open, and opening another screen by voice closes the review; it agrees with the sidebar on which agents need you; it understands "Antigravity" and the Mission Control Board, and knows the settings by the names you see; agent numbers it already gave you no longer change under it.
- Updated everything Kvistcode is built on to the latest versions, including Tauri 2.13 (the app's window, tray and embedded browser).

## v1.0.2 — 2026-12-01

- New permission choice: **Full access**. The agent works with no sandbox and never asks: it can change any file your account can, run any command and use the network. Pick it per agent from the Permissions menu when you start one (it is never a default, and schedules can't use it). The agent's header shows a red "Full access" badge, and choosing another permission takes it away again. For Codex this turns its sandbox off; Claude and Grok already run this way under "Run without asking".
- Permission choices have plain names that say what they do, the same on every agent, in Settings and on the phone: Ask first, Edit without asking, Plan only, Run without asking, Sandbox only and Full access. Each one says what the agent may do and where its limits are.

## v1.0.1 — 2026-12-01

- Optional: let agents help report a Kvistcode problem. It is off by default; turn it on in Settings → New agents. Then tell any agent (Claude, Codex, Antigravity, Grok or a local model) that something is wrong with Kvistcode, and it drafts a GitHub issue with you. It asks before reading Kvistcode's logs, leaves out anything private (keys, names, paths, your projects and code), and shows you every word. Nothing is posted until you say yes, and you can choose to submit it yourself on GitHub instead. Issues are public; Kvistcode never sends anything on its own. Exactly what it does: docs/REPORTING-PROBLEMS.md in the repository.
- Agents working in a git worktree can use git again in modes that limit them to the project folder (such as Antigravity's Auto mode): Kvistcode now gives them the repository's git folder as well.

## v1.0.0 — 2026-11-30

A calmer, cleaner Kvistcode: conversations stay where you're reading, the whole app is restyled, and idle agents say when work they started is still running.

- Reading a conversation: notes an agent writes while it works stay visible after the turn; only its tool calls fold into "Worked for…". Answers never fold by themselves (a long finished answer has "Fold this answer" next to Copy and Quote), and Find opens whatever holds a match.
- Sending: your new message moves near the top of the view so the reply grows under it. Scrolling up stops following, and a "Jump to latest" button (with the number of queued messages) brings you back. Messages from the queue or your phone never move the view.
- Pictures keep their size while they load, so the conversation no longer jumps under you.
- New look: flatter cards, tiles, sidebar and message box without glows or gradients, hairline tables, quieter inline code, and one quiet line at the end of each turn. Every button, menu, folder and turn action is still there. The phone app gets the same look.
- The model chip in the message box now shows the effort too ("gpt-5.1-codex · Medium"), and one menu picks both.
- GitHub issues in the agent header: for a project on GitHub, the header shows how many issues are open. Click it to pick one and give it to this agent; the issue lands in the message box to read over and send. The ⋯ menu lists them too and can refresh the count.
- Background work: when a Claude agent's turn ends but a command, helper or Monitor it started is still running, the sidebar, tile, header and message box say so ("1 command running in the background"), and the turn-end alert mentions it. The phone shows it too.
- Background checks (usage, sign-in status, versions) can no longer open a browser. A signed-out Antigravity account now shows that it needs signing in instead of opening Google's sign-in page.
- Settings changed on your phone at the same time as in the window are no longer lost.
- Fixes: the message box and tile headers no longer flicker at some pane widths; Stop, refusals and automatic resume keep your queued messages safe; approvals asked after Stop are declined; queued messages survive an unreadable agent; local-model turns no longer count toward the daily budget; credentials are hidden from error messages; share links never show pictures or settings they shouldn't.
- Phone app: a revoked device clears its drafts, a failed send has Retry, the approval button stands out again, and it fits better when held sideways.
- Headless server (`kvistcode-server`): ships the same 1.0 phone app and core, including background work and background checks that never open a browser.

## v0.9.1 — 2026-11-28

Fixes Codex MCP tool approvals and a sweep of desktop, security, and headless server bugs.

- Codex MCP tool approvals: Kvistcode now shows an approval card with the server name, tool name, arguments, and session/always options instead of silently declining MCP tool calls (and auto-allows them once in Auto mode). Codex `/btw` side-chats also decline interactive requests cleanly.
- Sub-agent status: Gemini/Antigravity (`invoke_subagent`), swarm, Codex (`spawnAgent`), and other background sub-agents now stay shown as running while they work instead of immediately showing a green Done checkmark at launch.
- Messages while an agent works: Gemini/Antigravity, Grok and OpenCode now take a message sent mid-turn right away instead of leaving it in the queue, like Claude and Codex. Cursor and local models can't yet, so they still send it when the turn ends.
- Antigravity sign-in: Kvistcode no longer opens Google's sign-in page in your browser at first launch; it only talks to Antigravity once you have signed in from Accounts.
- Settings and accounts: switching from API key to OpenCode in Add account no longer crashes the window; saving project sandbox, worktree hook, auto-review, or preferred editor settings now updates the app state immediately and no longer overwrites repository hook trust decisions.
- Review, questions, board, and shortcuts: auto-review findings now appear inline under diff lines in Review; keyboard shortcuts work on expanded question cards; Fork no longer shows a duplicate Local option; opening a project's board switches immediately even when Board is already open; resetting a shortcut checks for conflicts; and single-key shortcuts no longer act behind confirmation dialogs.
- Files tab and workspace safety: rapidly switching files in the Files tab no longer shows stale file contents, symlinks and `.GIT` paths cannot bypass the `.git` guard, and large non-UTF-8 files are properly detected as binary.
- Security and core stability: Docker sandboxes pass environment variables without exposing API keys in process arguments, guard normalized root paths, and skip missing host folders; open terminals no longer leak their master descriptor to child processes; Local MCP checks authentication before parsing requests; Gemini `/usage` parsing no longer panics on non-ASCII progress bars; concurrent usage updates and file-backed secret saves no longer race; and failed ACP queued prompts no longer duplicate in the timeline.
- Headless server and web app: self-updates no longer race on concurrent writability checks or drop progress polling, `--update` lets its reply flush before restarting, nested or sequential sheets no longer lock page scrolling, clicking a search result for the open conversation scrolls to it cleanly under the header, initial load errors show a Retry button in the wide layout, and unpairing clears queued events and pending undo timers.

## v0.9.0 — 2026-11-25

Run Kvistcode without a window on a server and drive it from any browser, plus a more accurate sub-agent count and Projects as the default sidebar view.

- New: `kvistcode-server`, Kvistcode with no window. Run your agents on a home server, a VPS or a spare laptop and control them from a browser on any phone or computer. Pair a browser with the printed link or QR code; `--pair` prints a new link and `--unpair-all` signs every browser out. It keeps its data in its own folder, never the desktop app's. It is a separate download for Linux (x86_64 and ARM64), so you don't need the desktop app. One command installs it, starts it on every boot and prints the pairing link; see docs/SERVER-SETUP.md, which also has a note you can hand to an AI agent to set it up for you.
- The server updates itself: it checks for new versions, refuses any download whose signature doesn't match, installs it once no agent is working and restarts in place. Update right away with `kvistcode-server --update` or from Settings in the browser; `--no-auto-update` turns the automatic install off.
- In a wide browser window the server's web app looks like the desktop app: the agent list on the left with Projects and Activity, a one-line header, the message box with its settings chips, and permission requests you can answer with A, Shift+A and D.
- Set the daily spending limit from the server's web app (Usage).
- The sidebar now shows Projects first, and it is the default view. If you picked Activity before, Kvistcode keeps it.
- "Waiting on sub-agents" no longer counts more sub-agents than are actually running: background sub-agents that have reported back count as done, and ones you resume count as running again.

## v0.8.1 — 2026-11-25

Add agents from the ACP Registry, more presets, a smarter message box, keyboard shortcuts you can change, and Codex, OpenCode and Cursor catching up with Claude.

- ACP Registry: Settings → Providers → Add agent can now browse the official ACP Registry and add an agent in one click, after a clear warning that it runs on your computer. Downloads are checksum-verified.
- New presets for Kiro CLI, Qwen Code, GitHub Copilot CLI, Kilo, Cline, Auggie and Amp. OpenCode is no longer a preset because it is built in.
- Message box: press Up in an empty box to bring back what you sent before, like a shell. Huge pastes become a chip you can remove or turn back into text. Quote any agent reply into your message.
- Keyboard shortcuts can be changed or unassigned in Settings → Keyboard. Kvistcode refuses a key that would clash with another action or stop you typing.
- Codex and Local agents now have a slash menu with /compact and your skills, and auto-compact works for them too. Cost limits no longer pretend to measure Codex when it reports no cost.
- "Run without asking" now works for OpenCode, Cursor and custom agents: Kvistcode approves their permission requests itself and still waits for plans and questions.
- Auto-review can pick OpenCode or Cursor as the reviewer, and the Local MCP server lists them too. The Add account dialog now says that OpenCode and Cursor share one login per computer (a Cursor API key stays separate).
- Pictures an agent saved outside its project now show when the agent gives their full path.
- The turn card no longer lists files a sub-agent changed in another checkout as this agent's changes, with Revert and Commit buttons; they get a quiet note instead.
- "Waiting on sub-agents" and the sub-agent strip now show the same elapsed time, and the stray "Not in a worktree" label next to the buttons is gone.

## v0.8.0 — 2026-11-24

A big one: two new agents, a project board, event triggers, automatic cross-agent review, sandboxing, and a lot more control over each turn.

- New agents: OpenCode and Cursor CLI are built in, next to Claude Code, Codex, Gemini and Grok, with sign-in, accounts, model picker and token counts.
- Project board: Mission Control has a Board for each project, with Backlog, Working, Needs review and Merged. Start a card to open a prefilled new agent, or drag it onto Working. You can import open GitHub issues as cards, and open the board from a project's menu in the sidebar.
- Event triggers: start an agent when a GitHub check fails on an open PR, when someone mentions a keyword, or when a webhook arrives. The webhook listener is off until you turn it on and only listens on this computer. Each trigger has a daily cap and asks before acting unless you allow it to run on its own.
- Cross-agent review: when an agent finishes, another provider can review its changes before the agent asks for you, and send the findings back for one round of fixes.
- Per-turn control: see the diff of each turn, fork an agent from any earlier checkpoint, and ask a quick side question with `/btw` without disturbing the main conversation.
- Sandboxing: optionally run agents inside Bubblewrap (Linux) or Docker, so they can only touch their project.
- Import terminal sessions: pick up Claude Code and Codex sessions you started in a terminal, and open any agent in a terminal.
- Worktree hooks: run a setup and teardown script when Kvistcode creates or removes a worktree. Hooks from a repo only run after you trust that repo.
- Open in your editor, plus a light Files tab to browse an agent's workspace.
- Inline previews: HTML and SVG code blocks in replies can be previewed right in the conversation, in a sandboxed frame with no network access.
- Local MCP server: let other tools see and drive your Kvistcode agents through an opt-in MCP server on this computer.

## v0.7.5 — 2026-11-23

Fixes Gemini usage bars and dedicated Gemini profiles, along with a sweep of stability, keyboard, privacy and phone-app fixes.

- Gemini usage bars now show up reliably on Accounts, Usage, the title bar and the phone app: Kvistcode now reads Antigravity's `/usage` JSON and text responses, finds manually installed `agy` binaries, checks pre-signed-in system Gemini accounts, and refreshes Gemini usage when an agent starts.
- Dedicated Gemini accounts now launch in their own isolated profile folder instead of sharing `~/.gemini`, and never fall back to the system account's usage limits.
- Voice assistant: paused time is no longer counted toward session length or cost when you stop while paused, Stop cancels connecting/reconnecting immediately, and pressing Enter in a terminal or confirmation dialog no longer triggers a pending voice confirmation.
- Budgets and accounts: the paused-budget banner respects per-agent raised limits and token/turn holds, unchecked accounts show "Not checked" instead of "Not signed in", and concurrent account checks can no longer overwrite updates or bring back a deleted account.
- Preview and approvals: live dev servers stay visible in Preview after their startup output scrolls out of recent history, switching tiled agents resets Preview to that agent's server, and Shift+D / Shift+N opens "Deny with reason" when an approval is docked above the message box.
- Security and privacy: diagnostic exports hide your sidebar project layout and custom sound paths, publishing a brand-new repo also excludes already-staged secret files, links with formatted text can no longer bypass the mismatched-address warning, and symlinks to macOS app bundles are revealed instead of opened.
- Phone app: cancelling a commit while Kvistcode checks for secret files no longer goes ahead and commits, and searching when you only have archived agents no longer traps you on "No agents yet".
- Reliability: swapping the global and voice-assistant hotkeys now works in one save, cancelling a Codex or ACP turn cleanly settles without leaking into the next turn, mic-open timeouts no longer hang, and archiving an idle agent stops its background watcher.

## v0.7.4 — 2026-11-23

- "Run without asking" now really runs without asking for Gemini and Codex. Kvistcode approves the actions Antigravity's Auto mode and Codex's sandbox would still stop to ask about, the way it already works for Claude. Plans to approve and questions the agent asks still wait for you.
- Gemini's mode menu calls this mode "Run without asking", like the other agents.

## v0.7.3 — 2026-11-22

Brings Gemini, Codex, Grok and custom agents closer to parity with Claude across sub-agents, usage limits, token tracking and guidance.

- Sub-agents started by Gemini (Antigravity) and Grok show up as sub-agent cards with nested tool steps, background status and inherited model/effort labels, and Codex sub-agent cards show their role and output.
- Usage and Accounts now track Gemini subscription limits (via Antigravity's `/usage`), read Codex rate limits right on connect and account check, and record active cooldown windows whenever a signed-in provider hits a timed rate limit.
- Grok and custom ACP agents report token and context usage from protocol metadata, and plan-approval prompts work for non-Claude agents too.
- Model/effort menu guidance and token-saving insights (such as spotting high effort or heavy turns) now work across Gemini, Codex and Grok, not only Claude.

## v0.7.1 — 2026-11-22

Gemini agents now use Google's Antigravity CLI, which supports Google-account sign-in for Gemini plans.

- Sign in to Gemini through Antigravity's ACP flow. Google sign-in uses the OS keychain and may be shared with other local Antigravity apps; the sign-in dialog explains this.
- Kvistcode installs Antigravity CLI from Google's platform manifest and verifies the published SHA-512 checksum.
- Gemini API-key accounts remain available, and Kvistcode sets Antigravity's API-key mode for them.

## v0.7.2 — 2026-11-22

Fixes Google sign-in for Gemini accounts.

- Antigravity now receives its app-data directory in the relative form it requires, so the Google sign-in flow can start.

## v0.7.0 — 2026-11-22

Gemini joins Claude, Codex and Grok as a built-in agent.

- Gemini CLI is now a built-in provider. Install and update Kvistcode's own copy from Settings → Providers, then start Gemini agents like any other, on the desktop or from your phone.
- Add Gemini accounts that sign in with your Google account (free, or Google AI Pro) or with an API key. Each account keeps its own profile, so you can stay signed in to several at once.
- Pick Gemini's model and mode in the message box. "Run without asking" uses Gemini's YOLO mode.
- Gemini accounts made in Kvistcode read your project's AGENTS.md as well as GEMINI.md.
- Gemini keeps its sign-in in an encrypted file in the account's folder and never touches the system keyring.
- In the New agent dialog, Alt+4 now picks Gemini and Alt+5 picks Local.
- The "Gemini CLI" custom agent preset is gone; use the built-in Gemini instead.
- No macOS build this release: Kvistcode now ships for Windows and Linux. Mac installs stay on v0.6.1.

## v0.6.1 — 2026-11-17

A wide sweep of fixes and polish: Find opens what hides a match, Mission Control gets a filter, Usage and Schedules fill out, and the phone app handles being offline.

- Find in a conversation now opens what hides a match (a long message, a thought, a folded code block) and scrolls to the words themselves. The match you are on is marked in a different colour from the others.
- Esc in Find puts you back where you were, usually the message box. Find no longer opens behind a dialog or inside a terminal, and on a Mac it uses ⌘F only, so Ctrl+F still moves the cursor in text fields.
- Find says "3 of 5+" while earlier messages are not loaded yet, since there may be more. With two conversations side by side, closing Find in one no longer clears the other's marks.
- Alt+Shift+↑ goes to the start of a message you sent that is cut off at the top, instead of skipping past it. On a Mac, ⌥⇧↑ in a text field selects text again, as it should.
- A paused queue shows how many messages are waiting.
- Mission Control: a filter box on All agents finds agents by name, project, branch or last message.
- Mission Control: in the compact list every agent can be scrolled to again (rows past the bottom of the window were cut off), and last messages read as plain text instead of showing markdown marks.
- Needs you: Enter on a link or button in an agent's answer now does what that link or button does instead of opening the agent. A rate-limited agent shows the provider's own limit message, "Spent" says Free for local models, and "1 command" is no longer "1 commands".
- Title bar: the "+3" beside the account pictures is no longer half hidden, and a small amber dot shows when an account isn't signed in.
- Usage: with Tokens picked, the top agents list ranks by tokens too. The project list adds up past the top eight ("3 more projects"), and agents that used nothing are left out.
- Usage and Accounts: rate-limit meters get their own line on narrow windows, so reset times no longer wrap.
- Schedules: a Duplicate button copies a schedule (the copy starts paused). A run that failed to start says "Didn't start" instead of linking an older agent or saying the agent was removed.
- Settings → Keyboard lists Find and Search shortcuts and has a "See all shortcuts" button.
- Setup: narrow windows show the current step's name, and the sound and sign-in rows wrap instead of overflowing.
- Dropping, pasting or sending in the same image twice attaches it once, and Kvistcode tells you it was already there.
- The New agent dialog keeps a prompt you typed and closed without launching, with a Clear link, and says why Launch is greyed out (no folder, no account, no model).
- The command palette can now hand off or delete the open agent, show or hide the agent list, start the voice assistant, go back and forward, and change the interface scale. Its ⌘1–9 numbers match the sidebar's order.
- Removing an attached image with the keyboard keeps focus in the message box area instead of losing it.
- Template picker: arrow keys keep the highlighted template in view, and it fits narrow windows.
- On Home, pressing Enter without a project folder opens the folder picker.
- The keyboard shortcuts sheet lists the keys for starting agents; the Handoff dialog shows its ⌘⏎ shortcut.
- A Codex agent's token count no longer drops when it starts a fresh conversation after a restart or an account switch, and the tokens it spends climbing back are no longer counted twice toward spending limits.
- A spending-limit warning says how far in you are ("94% of the limit") instead of always "80%", and token amounts near a million read "1.0M" rather than "1000.0k".
- Exported conversations (Markdown) stay readable when a command or its output contains code fences, multi-line notices stay quoted, and shortened output says so.
- Skills and commands saved with a byte-order mark (common on Windows) show their name and description, and a description with blank lines in it is read in full.
- A share link can no longer be made while remote access is off (it would have had no address and could never be opened); Kvistcode now asks you to turn remote access on first.
- Error messages sent to a paired phone have keys and tokens blanked out, like notifications already do.
- Phone: when the phone itself has no network, the "Can't reach Kvistcode" screen now says "Your phone is offline" and reconnects once you're back online, instead of pointing at your computer.
- Phone: code blocks with long lines have a Wrap button, so you can read them without scrolling sideways.
- Phone: the agent search has a clear button (Escape clears it too).
- Phone: if a screen hits an error, "Back to agents" gets you out of it.
- Phone: Escape on a confirmation now closes only the confirmation, not the panel behind it.
- Phone: an approval you swiped is sent right away if you leave the app, and its Undo button goes away with it.

## v0.6.0 — 2026-11-17

Two new looks, Clean and Terminal, plus find in a conversation and fewer duplicate cards.

- With many agents side by side, an approval or question above the message box is never cut off: its buttons always show in full, and other items there make room.
- An approval, plan or question now shows once. While it waits above the message box, the conversation keeps a one-line note in its place; "Show plan" or "Show here" opens it in full.
- An agent stopped by a usage limit says "Rate limited" in amber instead of a red "Error".
- Two new looks, Clean and Terminal, replace Classic and Minimal (Settings → General → Look). Clean reads like a chat app. Terminal reads like Claude Code in a terminal: monospace, with ● for each step and ⎿ for its result. Both use one sidebar with details on request. If you used Classic or Minimal, Kvistcode opens in Clean.
- Find in a conversation with Ctrl+F (⌘F on a Mac). Enter goes to the next match, Shift+Enter to the previous one.
- Alt+Shift+↑ and Alt+Shift+↓ jump to the previous or next message you sent.
- Hover a message you sent and click the pencil to edit it and send it again. Hover the latest answer to retry it.
- Smaller fixes: the Handoff dialog starts in its message box, a failed schedule no longer shows Run now and Edit twice, the Phone & remote safety notes are short points, and the sidebar's bottom icons no longer overlap the list.

## v0.5.2 — 2026-11-15

Answers to messages you send while an agent works stay in view.

- When you send a message while an agent is working, its answer no longer gets lost in the folded steps. Some agents answer only in their thinking; that answer now stays open in the conversation, on the computer and on the phone. Agents are also told to answer you in a message.

## v0.5.1 — 2026-11-13

Projects in Minimal, and Minimal in the same colours as Classic.

- Minimal now uses exactly the same colours as Classic in every theme. Gunmetal was a shade lighter in Minimal; it no longer is. The phone app is back to the same gunmetal colours too.
- Minimal's sidebar has an Activity / Projects switch at the top. Projects shows your projects in the sections you made, as in Classic, and you can drag projects into sections there. If you have sections, Minimal opens on Projects until you pick otherwise.

## v0.5.0 — 2026-11-13

A second look for Kvistcode, Minimal, and usage on the phone.

- Minimal, a calmer layout you can switch to in Settings, General, Layout. Classic, the layout you know, stays the default and looks exactly as before. Both have every feature and share your themes, shortcuts and settings.
  - One sidebar lists agents by what is happening: what needs you, then what is working. Finished and idle agents fold into "Settled" at the bottom. Choose "By project" in the list's options to see your projects and sections instead. Mission Control, Compare, Schedules, Usage, Accounts and Settings are icons at the foot of the sidebar.
  - The conversation sits on one raised sheet with "project / title" at the top and a Review button showing the lines the agent added and removed. Details (branch, pull request, plan, context and cost, files) open as a small card when you ask for them.
  - A finished turn folds its steps into one line, "Worked for 4m 02s", that opens to show them. The answer follows, then one card with the files it changed.
  - Ctrl+1 to 9, Alt+Up and Down and the voice assistant's numbers follow the list as you see it.
  - Switching screens fades in smoothly. The list stays fluid with many agents streaming at once.
- Phone app
  - A new Usage page shows each account's limits (5-hour, weekly and the rest) as the provider last reported them, what its agents have cost, and today against your daily limits. Open it with the gauge button at the top of the agent list.
  - The agent list follows the sections and project order you set up on the computer, and changes when you change them there.
  - The same deeper gunmetal look as Minimal on the computer.
  - Live account updates sent to the phone no longer include the account's e-mail address, its folder or a local server's address.
- The agent's right-click menu is grouped (rename; run and hand off; files and export; delete) and can open the agent's folder.
- "Toggle inspector" in the command palette now also works in a narrow window, where the panel opens over the conversation.

## v0.4.15 — 2026-11-11

Fixes from a full review of the app.

- Review and ship
  - The review sheet works for an agent started in a subfolder of its project. Reverting a file or a hunk, and leaving a secret file out of a commit, could fail or miss the file there.
  - A secret file you chose to leave out of a commit no longer blocks merging or opening a pull request. A new secret file the agent had already staged is now asked about too.
  - "Discard worktree" is now called "Delete agent and worktree", which is what it does.
  - Sending review comments waits for the comment you are still writing, and clearing all comments can be undone.
  - "Revert file" is no longer offered for binary files, where it could not work.
- Spending limits and helpers
  - Raising a spending limit from a paused agent starts from the limit as it is now, not as it was when the agent paused. A limit you removed in the meantime stays removed.
  - An agent paused at a spending limit is no longer moved to another account by automatic failover.
  - A helper that changed nothing can be deleted without a warning about unsaved work, and its worktree goes with it.
  - A helper waiting to merge into the main agent now merges when you stop the main agent, and after a restart of Kvistcode.
  - A message sent while Kvistcode was saving a checkpoint can no longer be sent twice.
- Plans and approvals
  - Mission Control shows the plan itself when an agent asks to approve one, with the same choices as the conversation. Tiles and rows offer "Review plan" instead of a one-click Allow.
  - Shutting down a working agent from the list asks first. So does keeping one answer in Compare while the others are still working.
- Search finds older messages that were skipped when the search index was first built. The index repairs itself the next time Kvistcode starts.
- Settings
  - A new per-project spending limit is saved once you enter a number, not as "no limit" the moment you add the row.
  - A voice model is selected only if its download finished.
  - The Usage page shows the daily bar when only a daily turn limit is set.
- Phone app
  - Pairing keeps the device signed in even if the first connection fails or the page reloads right after scanning.
  - Removing a queued message can be undone. Editing a failed message brings back its photos and keeps what you had typed.
  - The first message for a new agent is kept if you go back or the page reloads. Search keeps what you typed when you come back from a result.
  - "Continue" can't be sent twice by a double tap, and a swipe that springs back no longer swallows the next tap.
  - The QR scanner turns the camera off when you leave the app.
- Smaller fixes: pressing Escape or Enter in a dialog opened from another dialog no longer acts on the one behind it, "/" with Ctrl or Alt no longer jumps to the filter box, Ctrl+Shift+R never reloads the window, links to local servers no longer pick up a trailing backtick or asterisk, a wait of almost two days reads "2 d" instead of "1 d 24 h", and a tile in Mission Control or Compare no longer goes blank after many agents were opened.
- The voice assistant can start the same task on a second provider or account (it used to treat that as a repeat), and a stalled connection ends after 10 seconds instead of hanging.

## v0.4.14 — 2026-11-11

- Each Claude agent can choose its own helper model and effort from the new Helpers menu next to the model in the message box. Pick Sonnet, Haiku or the agent's own model, or leave it on Default to follow Settings. A change applies to the next helper the agent starts, even while it is working. Changing the helper settings now reaches running agents too.
- The phone app added to an iPhone's Home Screen can now pair by scanning the QR code from inside the app (Scan QR code). iPhone gives Home Screen apps their own storage, so they start signed out, and the Camera app always opened the code in Safari instead. Scanning needs a secure address, such as Tailscale's; on a plain local network address, paste the pairing link as before.
- Starting a new project now asks which models to use: the main agent's model and effort, and the model and effort for its helper agents, with "Use recommended" one click away. Codex, Grok and custom agents like Gemini CLI get their own tab to pick the model and effort they start with. You can turn the question off, and change the models any time in Settings, Models & spending, Choose models.
- Helper agents have an effort setting too ("Helper effort"). Like the helper model, it applies even when an agent asks for another effort. Helper cards show it on the computer and the phone.
- "Use recommended" and model changes can be undone: Revert in Settings (or Undo in the message) puts back what you had before.
- Accounts and the agent panel show Claude's separate weekly limit for Fable, next to the 5-hour and weekly limits. Waiting out a limit counts it only for agents running on Fable, and the voice assistant knows about it too.

## v0.4.13 — 2026-11-10

- The helper model setting now always applies. Claude agents could ask for a different model when starting a helper (often Opus for reviews), and that overrode "Helper agents use". Now a helper always runs on the model you chose, and its card shows that model. Running agents pick this up when they next start.
- A visual polish across the app.
  - Settings has the same header as the other pages, and in a narrow window its sections scroll with arrows instead of being cut off.
  - Mission Control's detail pane shows what the agent last said, its recent steps, where it is working and what it has spent. In a narrow window the "1 of 7" pager is now a stepper.
  - Every page's main button (New agent, Add account, New comparison, New schedule) has the same look, and header buttons are the same height.
  - Accounts keeps row actions in fixed places and lets the usage meters fill the row. Usage and Accounts no longer cut off text in a narrow window.
  - The Projects page, plan approval buttons, the review sheet, dialogs and the welcome screen look more consistent and finished.

## v0.4.12 — 2026-11-10

- Settings is reorganized and easier to find your way around. The sidebar is grouped (App, Agents, Workspace, Phone & voice), and a search box at the top finds any setting by name and jumps straight to it.
  - General now holds the look, the window and updates. Keyboard is a page of its own, with the global hotkey, one-letter keys and the shortcut list.
  - New agents holds how agents start, reply and get helpers. Models & spending puts the recommended models, Save tokens, rate limits and budgets on one page, and the helper model is no longer tucked under "More options".
  - Projects and Tools & instructions are one page with one project picker: Instructions, MCP, Skills, Permissions and Hooks. Templates have their own page.
  - Phone push (ntfy) moved next to pairing, on Phone & remote. The "Advanced" fold is gone; every setting is in plain view.
  - Old links, the command palette and the voice assistant still land in the right place.
- Sub-agent cards now show the model a helper really runs on. A general-purpose helper of a Claude agent showed "inherits Opus" even when helpers were set to Sonnet; it now shows "Sonnet, helper setting". A helper with its own definition (such as Explore or web-fetch) can pick its own model, so it no longer shows a guess; plans and forks still show the agent's model. The phone shows the same.

## v0.4.11 — 2026-11-10

- Move the agents you already have to the recommended setup. Settings, General, Models has a new "Agents you have now" row: one click switches every open Claude agent to Opus at medium effort, and puts helper agents on Sonnet unless you chose another helper model. Each agent keeps its conversation. If some have long conversations, it asks first and lets you skip those, because the new model has to read all of it again. An agent that is busy at the time gets the helper change when Kvistcode restarts.

## v0.4.10 — 2026-11-10

- Pick the kind of work. A new Claude agent now starts on a model and effort chosen from what it is for, next to the prompt: Everyday coding (Opus, medium effort), Routine tasks (Sonnet), Quick or bulk (Haiku) or Big refactor or research (Fable), or "My usual model" to change nothing. New installs start on Everyday coding; if you have already chosen a Claude model or effort yourself, you start on "My usual model" and nothing changes behind your back. Your last pick is remembered, and a model Claude Code does not offer is hidden. The New agent dialog and the phone have the same picker, and the command palette uses your last pick.
- The model and effort menus say what each choice is good for (where Claude gives no description) and when to move up: try one effort level higher before a bigger model; switch at a break.
- Changing the model on a long conversation (100k tokens or more) now asks first, because the new model has to read all of it again; you can compact first.
- One click for the recommended setup. Settings, General has a new Models group with "Use recommended": new Claude agents start on Opus at medium effort and their helpers run on Sonnet (a helper model you already chose is kept). Running agents are not changed, and the button reads "In use" once it is on.
- First-run setup now puts Claude's helper agents on Sonnet, so the agent's own model does the hard part. If yours still run on the main model, the Usage page offers "Use Sonnet for helpers" in one click, and its advice on pricey agents and high effort is reworded to match.

## v0.4.9 — 2026-11-09

- Long descriptions in the composer's menus (like a sub-agent's instructions in the Agent menu) are cut to two lines, so the menu no longer fills the screen; hover to read the rest. Same on the phone.
- Typing a whole command like `/compact` and pressing Enter now sends it; before, the first Enter only completed it. A command that needs something after it is still completed first.
- Pictures you attached but have not sent stay with that agent when you look at another agent and come back.
- A note written with "Deny with reason" is no longer lost if it cannot be sent; it lands in the message box.
- Clicking inside the Preview no longer makes Kvistcode think you looked away (which could raise alerts for the agent in front of you).
- In a narrow message box the status beside Stop shows whole or as a dot, never cut to "W…".
- Stopping an automatic compaction no longer risks a later message not being put back in the queue if the agent dies before reading it.
- Phone: a message sent into a running turn no longer resets the timer or hides running sub-agents; workflow runs are not counted as sub-agents; coming back after a long time away no longer leaves a hole in the conversation; loading older messages keeps your place; the "can't reach Kvistcode" screen no longer cancels its own retries on a slow link; and Undo cannot outlive the moment it still works.

## v0.4.8 — 2026-11-09

- Companion software: Settings, Providers now lists tools your agents and projects often need (git, GitHub CLI, Node.js, Python, ripgrep, jq, Docker and a few more), shows which are installed and which are missing, says in one sentence what each is for, and installs the missing ones with one click using your computer's own package manager. Kvistcode shows the exact command and asks first, and nothing installs by itself.
- First run is smoother. On the AI tools step you pick which agents to install (Claude, Codex, Grok) with a tick box each, and nothing installs until you press Install. Each tool shows when it is waiting, installing, ready or failed, with a plain reason and a Retry for just that one, and the full output is behind Show details. You can always move on with Continue (or Skip for now) and the rest keep installing; a tool only shows as Ready once its install really finished.
- Sign in right after installing. The next step offers the tools you just installed first, with a clear Sign in to Claude (or Codex, Grok) button. It skips tools you are already signed in to, and it never opens your browser until you press the button.
- A fresher look. The home page now greets you like the first-run screen, with a centred welcome, a soft glow and grid behind it, and the tagline in your theme's colour. Page headers (Mission Control, Usage, Schedules, Compare, Accounts) pick up a touch of your theme's colour too, and the Talk to Kvistcode card is quieter until you use it.
- A clearer message box. On/off settings such as Fast mode and Ultracode are now named switches that light up when on, instead of two unlabelled "Off" menus; "Default" says what it is the default of ("Agent: Default"); Image and Templates are icons (hover for their names); and the ⏎ send / ⇧⏎ newline hint only shows while you type. On the phone, an on/off setting chip switches with one tap.
- A sub-agent that was stopped no longer shows as still running in the strip above the message box, and the strip shows a short step instead of a whole multi-line command. The phone now agrees: it also counts a sub-agent as finished once it has reported back or been stopped.
- Compact automatically when the context is full. A new setting (Settings → General → Save tokens) compacts an agent between turns once its context reaches 60–90% full, for any agent that can compact, and leaves a note in the conversation. Off unless you turn it on.
- Faster start. The app loads about a third less code before its first screen; the conversation view and release notes load in the background right after.

## v0.4.7 — 2026-11-09

### New
- **Start a brand-new project from Kvistcode.** Choose New project… next to the folder picker (on the start screen, or New agent), type a name, and Kvistcode makes the folder for you, in `~/Projects` unless you pick another place. It also sets up git with a first commit by default, so several agents can work in it without overwriting each other. It never touches a folder that already has files in it.
- **Undo for reverting a change.** After you revert a file or a hunk an agent changed, a toast offers Undo for a few seconds.
- **Move between agents from the keyboard** with Alt+↑ and Alt+↓ (⌥ on a Mac), and open Review for the agent you are on with Ctrl+Shift+R (⌘⇧R). The welcome tour now shows how to start, approve and review an agent, and mentions the command palette.

### Changed
- **Kvistcode opens faster.** It no longer waits for the shell scan or every agent's version check before showing the window, and light themes no longer flash dark at launch.
- **Long replies and busy screens stay smoother.** Streaming text is saved less often, search indexing and the database no longer hold things up while agents stream, and background timers do less work.
- **Pictures are stored as files.** Screenshots and images in conversations load only when you scroll to them, so big conversations open and scroll faster. Existing conversations keep working as they are. Pictures are deleted with the agent that owns them.
- **A tidier look.** One set of text sizes and one style for small uppercase labels across the app, nothing smaller than 11 px, and better contrast on the red Delete buttons and the warning count.
- **Clearer wording.** The Settings page is called Providers everywhere, the first-run screens and error messages use plain words, and buttons that are off now say why.

### Fixed
- **Your first prompt is no longer lost** when you leave the start screen to add an account.
- **The sign-in message now has a button that goes to Accounts,** where you actually sign in.
- **The phone is smaller and quicker to load** with compression, and on a touch keyboard the return key now says it adds a new line instead of promising to send.

## v0.4.6 — 2026-11-04

### Fixed
- **Screenshots an agent sends show on your phone.** A reply with pictures is no longer folded behind “Show more”. Large pictures placed right in a message now show instead of a long run of text. A reply split by a sub-agent's work no longer breaks a picture or a word in two. Files Claude sends you, such as screenshots it took, now show as a reply with their pictures and note, on the phone and on the computer.

## v0.4.5 — 2026-11-03

### New
- **Start the voice assistant by saying “Hey Kvistcode”.** Turn on Wake phrase in Settings > Voice, and Kvistcode listens for the phrase, like “Hey Siri” on a phone. Saying it starts the assistant, or wakes it when it is paused. Anything you say right after the phrase is its first question, as in “Hey Kvistcode, what are my agents doing?” Listening happens on your computer with the small dictation speech model (a 75 MB download), and nothing is sent to OpenAI until the phrase is heard. You can change the phrase to any two to five words. Your system may show that the microphone is on while it listens.

### Changed
- **The project list is easier to read.** Each section you make is now a box with a clearer heading, so you can see which projects belong to it. A line runs down from each project folder past its agents, and it lights up next to the agent you have open. When you drag a project onto a section, the whole box lights up.

## v0.4.4 — 2026-11-03

### New
- **Arrange your projects, and group them into sections.** Drag a project in the sidebar to put it where you want it. To group projects under names like “Websites” or “Games”, choose New section in the list options menu (next to New), or right-click a project and pick Move to section. Sections fold, can be renamed (double-click or F2) and dragged like projects. A folded section still shows when something inside needs you. ⌘1–9 (Ctrl+1–9) follows your order. Choose Recent activity in the same menu to go back to the automatic order.

### Fixed
- **The message box's buttons stay inside it at any width.** When the window or a tile is narrow, the agent's settings (model, effort and the rest) move one at a time into the ⚙ menu, then Stop and Send become icons, so nothing spills past the edge or overlaps any more.

## v0.4.3 — 2026-11-03

### New
- **Back and Forward.** Arrows next to the search box step back and forward through the pages and agents you opened, like a browser. Alt+← and Alt+→ (⌘[ and ⌘] on a Mac) and the mouse's side buttons do the same. Hover an arrow to see where it goes.
- **A Support button in the title bar.** It gathers help in one place: report a problem (the version and system are filled in for you), see what's new, keyboard shortcuts, the tour, and ways to support Kvistcode.

### Improved
- **The sidebar names its buttons.** Projects, Mission, Compare, Schedules, Usage, Accounts and Settings now have a label under the icon, so nothing needs a guess or a hover. The title bar and the command palette say “Projects” too, matching the sidebar.
- **Long lists of changed files stay short.** The card at the end of a turn shows a few files and “+N more”, so a big change no longer fills the conversation. Click it to see them all; Review diff still has everything.
- **Agent titles fit in side-by-side tiles.** When several agents share the screen, each tile's title gets the room first; preview, side panel and helper buttons move into the tile's “…” menu, and a rate limit shows as a small icon that names the time it resumes.
- **Smoother with many agents.** Compare columns now redraw only for their own agent's output, and Kvistcode forgets the leftover state of deleted agents (previews, approvals, pull-request status and more) instead of keeping it until a restart.
- **Clear first steps on empty pages.** Every page with nothing in it yet says in one line what it is for and gives one button to start: New agent, New schedule, New comparison or Add account. On a first run the home screen names what is still missing (an account or a folder) with a button for it, instead of a Start button that does nothing, and setup warns when no account is signed in.
- **A calmer title bar.** The sub-agents chip no longer wraps onto two lines, and the account strip shows three faces plus a count.

### Fixed
- **“Commit without these files” really leaves them out.** A file the agent had already staged (for example an `.env`) was still committed; now it stays out.
- **Refresh projects carries on when one project can't be moved.** That one is listed as not found (use Locate… on it); the others are still refreshed.
- **A moved project doesn't repeat its spending-limit alert.** A limit that had already warned stays quiet after the folder moves.
- **“Workflow finished” alerts survive a failed last check.** If the final look at the run fails, Kvistcode tries again a few times before giving up.
- **Moved projects on Windows** are matched whatever the letter case or slash direction.
- **The phone stops its once-a-second timer while the page is hidden**, and unpairing also forgets the last project and groups it remembered.
- **The agent list and Mission Control read properly to screen readers.** Buttons on a row or tile are no longer inside the row's own button.
- **Smaller fixes:** cancelling a model download can't raise an unhandled error, a slow older pull-request check can't overwrite a newer one in the merge dialog, and a failed schedule switch only puts the switch back instead of an old copy of the schedule.

## v0.4.2 — 2026-11-02

A voice assistant you can reach from any app and that keeps you posted, notifications that say what finished and where, a reply language, a Refresh button for moved projects, and a full review round of fixes.

### New
- **A Refresh button in the project list.** If you rename or move a project's folder, press it and Kvistcode finds the new place (it asks the project's worktrees) or, when it can't, offers “Locate…” so you pick the folder yourself. Agents, schedules and git worktrees follow.
- **A reply language.** Settings → Behavior → Agent replies has a “Reply language”: pick Spanish, Japanese and so on and agents and the voice assistant answer in it (code and file names stay as they are). The default, “Match what I write”, changes nothing.
- **See what the voice assistant sees.** While it is on, its panel shows “Sees:” with the open agent and its folder (or the screen you are on, and how many agents are side by side), plus a button to send the screen to it again.
- **A hotkey to talk from anywhere.** Settings → Voice assistant can set a system-wide shortcut that starts or stops the assistant while you are in another app. On Wayland, bind `kvistcode --voice-assistant` to a key in your compositor instead (for example Hyprland: `bind = SUPER, V, exec, kvistcode --voice-assistant`).
- **The voice assistant keeps you posted.** While it is on, it quietly hears when an agent finishes, needs you, hits a rate limit or fails, and mentions it when that fits the moment. Ask “what did I miss?” and it catches you up, most urgent first.
- **Voice assistant: run actions without asking.** Settings → Voice assistant has an option to skip the Confirm card, so starting an agent, sending a message or renaming one happens as soon as you say it. It is off by default, and agents you start still ask before changing files or running commands.

### Improved
- **The same status words everywhere.** A finished agent reads “Ready to review” on its Mission Control card too (it said “Done” there), and a rate-limited card shows only “Rate limited” instead of “Error” next to it.
- **A tidier voice hotkey setting.** The shortcut, its clear button and “Record” sit on one line.

### Fixed
- **Notifications say what finished and where.** The title now names the project too (“Fix tests · shop-app”), and the “everything finished” alert says what the workflow was or quotes the agent's last message instead of a bare “Its workflow is done”. A turn that ends with work still running also says what the agent last said. No alert is sent for an agent that was deleted.
- **The voice assistant now sees an archived agent you have open**, which agents are shown side by side, and projects whose folder went missing (it can tell you to refresh or locate it instead of losing the project).
- **The assistant is told again about your screen if a report didn't arrive**, and no longer reports an open agent that was deleted.
- **No taskbar flash or dock bounce when notifications are off.** The flash now follows the same switches as desktop notifications.
- **Phone pairing: a full device list no longer uses up the code.** After you remove a device, the same QR code still works.
- **Phone: fixed “an Kvistcode pairing link”.**
- **A second click on Commit can't commit twice.** The button shows it is busy while Kvistcode checks for secret-looking files, not only after.
- **New agents start in the right folder after a project moves.** Refresh or Locate now updates the folder Kvistcode remembers for the next launch.
- **A moved project keeps its settings.** After Refresh or Locate, the project's spending limit, its own MCP servers, its place in the recent list and the skills you switched off follow it to the new folder (before, the limit silently stopped applying).
- **Diffs that agents read back stay exact.** Output from commands like `git stash show -p` and `git format-patch` is no longer tidied, which could drop blank or repeated lines from a patch.
- **Times are right the moment a view opens.** “2m ago” and countdowns no longer show an old time for up to 30 seconds after you come back to a view.

## v0.4.1 — 2026-11-02

Simpler Settings, header and rate-limit banner, a voice assistant that sees the open agent right away, six more themes, and a round of fixes.

### New
- **A calmer agent list.** Projects are now plain sections instead of boxes, agent rows are lighter, and the account name only shows where a provider has more than one account.
- **Six more themes.** Midnight, Forest, Dusk and Ember (dark) and Paper and Lilac (light) join Gunmetal, Carbon and Titanium in Settings → Appearance and the command palette.
- **Talk to Kvistcode is front and centre.** The voice assistant is now a labelled “Talk to Kvistcode” button in the title bar and a big card on the home screen, and the mic button in every composer is in the accent colour. If it isn't set up yet, pressing it takes you straight to the setting.
- **Change an agent's account from the agent itself.** The account the agent runs on now sits in its header: click it to pick another account of the same provider (for example Personal or Work) and the agent carries on there with its history. It waits for the current turn to finish first.

### Improved
- **Settings has 9 pages instead of 15.** Sounds and Notifications are one Alerts page, rarely used options sit under “Advanced”, and a new “Match system” theme follows your computer's light or dark mode.
- **Simpler rate-limit banner.** One plain headline with the time it resumes, one main button (Switch account or Resume), and the rest under More.
- **A calmer agent header.** “Review 3 files” is labelled, rarely used actions moved into the … menu, every icon has a tooltip, and the title no longer shrinks to one letter in narrow windows.
- **Usage page is tidier.** Provider, account and project breakdowns share one panel.
- **Phone setup is clearer.** “This computer” explains what to do next, and a plain-network connection warns that it is not encrypted.
- **One set of status words** (Needs you, Ready to review, Rate limited, Error) across Mission Control, the sidebar and the header; the agent composer uses “Ask before changes” / “Run without asking”.
- **The sidebar scrolls to the agent you open**, and shows “agent N” numbers while the voice assistant is on.
- **Review is simpler.** One main button (Commit & merge, or Merge) with the rest under More; actions that can't do anything are disabled, and merging asks first.
- **Mission Control: Allow / Deny always visible**, long diffs are collapsed, and rate-limited or failed agents have Switch account / Retry / Resume right on their card.
- **Plainer wording.** “Ask before changes” and “Run without asking” everywhere, simpler first-run and tour text, a hint that Ctrl+Enter starts an agent, and “Keep this & archive others” in Compare.
- **A tidier command palette** opens on what needs you, recent agents and top actions.
- **Accounts:** clear “Not signed in” state with a Sign in button, a fail-over setting at the top, and Undo after switching an agent's account.
- **Voice assistant:** the home card no longer shifts the screen, the panel has labelled Mute and End buttons, and billing is one line.
- **Quieter when hidden:** clocks and status polling pause while the window is in the background.

### Fixed
- Sub-agents that have already handed back their result no longer show as “working” while the main agent is still busy.
- The voice assistant now sees which agent is open as soon as you press Talk, instead of only after you click away and back.
- The “Turn finished · 4 agents may be running” pill is shorter and no longer runs under the header buttons.
- Test-connection errors for MCP servers no longer echo passwords or keys.
- A scheduled run no longer overwrites a schedule you edited while it ran, or brings back one you deleted.
- Codex turns without an id no longer lose track of the running turn; an oversized message from an agent now fails the waiting request with a clear error instead of hanging.
- The phone link limits connections per device even behind Tailscale, and closing the preview ends its live connections.
- “Everything finished” alerts say what the agent last reported instead of a bare “done”.
- The “3 sub-agents” label is no longer cut off.
- Long chats load earlier history when the screen isn't full, and a failed load shows a Retry.
- A message that fails to send comes back into the box without losing newer text.
- Safer saving of budgets, no half-written files, and the phone link refuses oversized or read-only requests.
- Switching an agent's account no longer interrupts a turn that started a moment earlier.

## v0.4.0 — 2026-11-02

The assistant now follows you around the app, understands “agent 2” and “project 3”, and lives in a panel you can move.

### New
- **Say a number.** The assistant numbers your agents (the same numbers as the ⌘1–9 shortcuts) and your projects, so “open agent 2”, “stop #3” or “start an agent in project 1” works without saying names.
- **It notices when you switch.** Move to another screen, agent, settings section, Mission Control tab, diff review or project and the assistant is quietly told, so you never have to explain where you are.
- **Go anywhere by voice.** It can open a project (its most urgent agent) and a comparison group, on top of every screen, settings section and Mission Control tab.
- **Move the assistant.** Drag the panel by its handle to put it anywhere; Kvistcode remembers the spot. Double-click the header to put it back, or use the arrow keys on the handle.
- **A better-looking assistant.** Conversation bubbles, clearer actions, and a Confirm card you can't miss.

### Fixed
- **Billing no longer shows a misleading number.** The assistant panel used to show the total the whole fleet counts toward the daily budget (subscription agents included, at API prices) as if it were spent on your key. API accounts now show what was used on that key, the daily budget is labelled as such, and the assistant panel shows its own OpenAI cost this month.

## v0.3.3 — 2026-11-01

Sub-agents show up reliably, long messages stop jumping around, and the voice assistant can do much more.

### New
- **The assistant knows where you are.** It can see which screen and agent are open and any text you have highlighted, so “stop this one” or “what does this say?” just works. Commands that name no agent act on the open one.
- **Say “commit and push” and the agent does it.** The assistant sends your request to the agent as a message. You see the exact wording on the confirmation card and press Confirm first.
- **More to ask for.** List your projects, check usage, search what was said earlier, rename an agent (with a confirmation), mark one done, and open Usage, Schedules, Accounts, Settings (any section), Compare or either Mission Control tab.
- **Mute.** Say “mute”, “pause listening” or “go to sleep”, or press the Mute button. Kvistcode stops listening completely until you press Unmute.
- **Billing at a glance.** Each account now says whether it runs on a subscription (with how much of each usage window is left and when it resets), API billing (with what is left of today's budget) or a local model. It shows in the inspector and in the assistant. Providers don't let an API key read a prepaid balance, so for API billing the figure is your daily budget.
- **A clearer Confirm.** When the assistant waits for your OK, the panel says so and shows large Cancel and Confirm buttons right under the header.

### Fixed
- Sub-agents started in the background were sometimes missing from the list and from the sub-agents count, including in older conversations.
- A long message no longer flips between a short and a long layout while an agent is working; once you open it with “Show more” it stays open.
- A long status label in the agent list no longer runs past the edge of its card.

## v0.3.2 — 2026-11-01

Agents resume on their own after a limit resets, Kvistcode helps your subscription last longer, local models work properly, and a full review of the app fixed a long list of bugs.

### New
- **Agents resume by themselves.** When a provider's rate limit stops an agent, Kvistcode continues it automatically once the limit resets, staggered so many agents don't start at once, with one summary notification. The banner, lists and Mission Control show “Resumes 6:00 PM” with a countdown and a Cancel link. Turn it off under Settings → Behavior → Rate limits. The phone shows when an agent will resume.
- **Save tokens.** Claude agents now summarize their conversation at 250k tokens by default (a long conversation is re-read at every step, which is where most usage goes; choose “Claude's default” in Settings → Behavior to turn it off). A new Save tokens panel on Usage shows what is using your tokens, with one-click fixes, and a Save tokens preset applies cheaper defaults. You can also choose the model for Claude's helper agents, cap how much command output an agent reads, tidy noisy build and test output, and turn off the hidden next-prompt prediction that cost a request per turn. Usage warns when many agents work at once on an account with little left, or when a big conversation has sat idle past the prompt cache.
- **Much better local models.** Local agents get a real context window instead of Ollama's 4k default (which silently cut prompts off), models without tool support are refused with alternatives named, and “Get a model” ranks downloads by what your computer can run, with a disk check. A new server panel shows version, loaded models, problems with fixes and a speed test. Local usage no longer counts against your cloud budgets. An optional setting uses a local model to condense handoff summaries.
- **Updating from Armada is clean.** On Windows the update replaces the old Armada install instead of leaving a second app, and old startup entries are removed on every system. The Linux .deb and .rpm replace the old package.
- **The phone app keeps up.** It shows “Workflow 3 of 5 running” instead of Idle or Done, search results open at the matching message, subscription costs are labelled as API-equivalent, and the confusing Resume queue button no longer appears beside a limit hold.

### Changed
- New tagline: “Every coding agent, one calm place.”
- The provider's limit is now called a “rate limit”, and yours stays a “budget limit”. Settings → Agents is now “Custom agents”.
- The “everything finished” alert for a Workflow now says which agent and which workflow finished and how it ended, instead of a generic line. It comes once per run, after the run has stayed finished for a minute, so a long quiet spell in the middle no longer triggers repeats.
- Hold panels name the limit that was hit (spending, token or turn), budget fields say which limit is empty, and Markdown marks no longer show in search snippets.
- Light theme: error, warning and success colors are easier to read on tinted backgrounds.
- Small copy fixes in Accounts, Onboarding, Usage, About and the Schedule dialog.

### Faster
- Jumping to a search result deep in a very long conversation does up to 6x less work.
- A hidden or tray-minimized window uses much less CPU while agents stream.

### Fixed
- A message sent just as an agent crashed could vanish; it now goes back into a paused queue with a note. This also holds under heavy load.
- A long pasted draft was cut at 20,000 characters when you switched agents, and the last keystrokes were lost on quit.
- “Send now” during a turn no longer resets the turn: running sub-agents and the timer stay.
- One rendering error could blank the whole window; now only the broken row says it couldn't be displayed.
- The agent header keeps its title at 200% zoom, and the title bar's update pill no longer wraps in narrow windows.
- Markdown reference links and footnotes work, Arabic and Hebrew read right to left, and Compare shows the full answer.
- Keyboard and screen-reader fixes: focus returns after closing the Review sheet and image viewer, Space opens an agent row, IME typing is respected, and fewer announcements.
- The window now fits small screens and high display scaling, and a login launch no longer counts as “looking at it”, which had muted phone pushes and sounds.
- Pasting file paths with a “%” before non-English characters no longer crashes (Linux), update checks time out instead of hanging, and old log files are pruned.
- Security: the Preview pane's page tools only respond to Kvistcode itself, `git push` refuses a repository remote name that looks like a command option, pairing a phone times out stalled requests, and secret scrubbing in shared text, exports and error notices covers more key formats and the Slack and Discord webhook links.

## v0.3.1 — 2026-11-01

The phone app catches up with the desktop, merging a pull request is safer, and Claude Code's Workflow runs finally show up.

### New
- **Workflow runs are visible.** When Claude Code launches a multi-agent Workflow, a card appears in the conversation and a live “Workflow · 5 agents working” row sits above the message box. Expand it to see each agent's latest action, step count and time. It settles to “Workflow finished” when they are done.
- **Turn limits.** Set a maximum number of turns per agent, per project or per day, which suits subscription accounts where dollar cost isn't known. It pauses at the end of a turn like the other limits, shows a “7 / 20 turns” meter, and the count survives restarts.
- **Switch skills off.** For Claude agents, turn individual skills on or off, in every project or just one. Your skill files are never changed. Other providers show “Managed by …”.
- **The phone app does more.** It shows agents held at a spending limit and lets you raise the limit, continue once or stop; shows pull request and CI status on the agent screen; searches conversations; and can change how agents report.
- **A short tour** on first launch of this version covers the agent grid, the pinned dock, search and spending limits. Skip it any time; Settings → About → Show the tour brings it back.
- **Issues and Open pull request** are now in the command palette.
- **Support links.** Settings → About has a Sponsor button and a link to kvistcode.com/support. Both are entirely optional.

### Changed
- **No more early “Done”.** When an agent's turn ends while its Workflow or background agents are still running, it now reads “Turn finished · Workflow 3 of 5 running”, counts as working, and shows “Everything finished” when the last one ends. The turn-end notification says work is still running, and a quiet second alert follows when it finishes if you are looking elsewhere. Background sub-agents are described as “may be running” because their end can't always be known. The phone app still says “Done”.
- Merging a pull request is pinned to the exact commit you reviewed. If the branch changes after you looked, nothing is merged and you are asked to review again.
- The merge dialog says “not known” when GitHub hasn't answered, instead of implying a pass, and GitHub errors read as sentences with a Copy details button.
- The Preview address bar and Back/Forward buttons now follow the page as you click links.
- Project instructions are edited in one place, Settings → Tools & instructions. The older editor under Projects now links there.
- The MCP and Skills tabs say when a change applies only to new agents.
- Small dependency updates.

### Fixed
- A message sent right after an agent's process died could vanish: it stayed in the conversation but was never sent or queued, and the agent could show an error while still looking busy. It now goes back into a paused queue with a note so nothing you typed is lost.
- The pull request chip no longer overflows in narrow panels.

## v0.3.0 — 2026-11-01

Armada is now **Kvistcode**. Your agents, settings and sign-ins carry over, and updates keep working. This release also adds pull-request merging and GitHub issues, search across every conversation, spending limits, alerts to Slack and Discord, and one place to manage your MCP servers, skills and project instructions.

### New
- **New name: Kvistcode.** Same app, new name and address (kvistcode.com). The command is now `kvistcode`, and new agent branches start with `kvistcode/`. Existing agents and their branches are untouched.
- **Merge a pull request from the PR panel.** Squash, merge or rebase, with a heads-up if checks are failing or review comments are still open. The panel also shows the base branch and whether GitHub considers it ready to merge, and can take a draft out of draft.
- **Open a PR your way.** Choose the base branch, open it as a draft, and start from a description that already has the size of the change and “Closes #N”.
- **Work from GitHub issues.** Browse a project's open issues and start an agent on one, in its own worktree with a branch named after the issue.
- **Search every conversation.** Press Ctrl/Cmd+Shift+F, or type `?` in the command palette. It finds messages, commands, file paths and summaries, including archived agents, and jumps to the exact spot.
- **Tools & instructions.** A new Settings page to edit `CLAUDE.md` and `AGENTS.md` (with a warning if the file changed on disk), manage MCP servers per project, and browse your skills and plugins.
- **Spending limits.** Set a limit per agent, per project or per day, in dollars or tokens. When one is reached the agent finishes its turn, then waits for you in Needs you: raise the limit, continue once, or stop. A meter shows in the agent header whenever a limit applies.
- **Alerts to Slack, Discord or any webhook**, next to ntfy, with a switch for each kind of event and a Send test button. The addresses are stored in your keychain.
- **Preview remembers its address** for each project, and gets Back and Forward buttons.

### Changed
- Reaching a spending limit no longer interrupts an agent mid-task. It stops at the end of its turn instead.

### Fixed
- A very long command in the sub-agent bar could stretch it wider than the message box.

## v0.2.0 — 2026-10-31

Run many agents on one project and watch them side by side, with a clearer view of what each one is doing and what needs you.

### New

- **Many agents, one project.** Start up to 8 on the same task: they open together as full conversations in a grid that fits the window, each in its own worktree so they can't overwrite each other. **Add agents** in an agent's header starts more in the same project, and the sidebar is now organised by project, with a grid button to show a project's agents together.
- **One Mission Control.** Needs you, Inbox and Mission Control are a single view with a **Needs you / All agents** switch, and one count everywhere: the rail, the tabs, the window title and the menu-bar tray.
- **Typing while an agent works behaves like Claude Code.** Press Enter and your message goes into the turn that's running: nothing is cancelled. Queue it for after the turn, start a helper, or deliberately **Stop & send** from the menu next to Send. If a message can't be delivered it goes back to your queue, never dropped. ↑ in an empty box takes your newest queued message back.
- **What needs you stays pinned** above the message box, wherever you've scrolled: approvals, questions with one-tap answers, blockers (usage limit, error, budget cap, merge conflict), live plan progress, and sub-agents with a timer.
- **Replies that read like a report.** Working notes between steps are quiet and the answer stands out; long replies and code fold behind “Show more”; tables line up; a sentence split across two messages joins back together. A new setting, **Settings → Behavior → How agents report** (Concise by default, Balanced, Detailed), asks agents to lead with the outcome and skip log dumps. It shapes how they write, not the work they do.
- **New notification sounds** in three packs: Soft (the new default), Glass, and Classic (the sounds you had).
- **The phone app catches up:** a project-grouped agent list, a Needs-you queue with big Approve and Deny buttons, the pinned dock, adding agents, and the same reply layout and typing behaviour.
- **A calmer interface.** A slimmer agent header, two-line sidebar rows (with a Compact option), a live “working / need you / spend” line on the home screen, soft edges on scrolling content, a title-bar search box that stays put, stronger light-theme contrast, and tidier setup, review, accounts and comparison screens.

### Faster

- With eight agents streaming, the frame rate on a deliberately slowed computer rose from about 49 to 58 fps: animations pause while the window is hidden, long replies are redrawn less often, and extra screens load one at a time after start-up.
- The first time you open the command palette or New agent is instant (it used to take about 0.8 s).

### Changed

- The separate project page from 0.1.11 is gone: clicking a project folds it, and agents open on the agent page.
- “Send now” on a queued message adds it to the running turn instead of stopping the agent. For an agent that can't take messages mid-turn it says **Run next** and the message goes first in line.
- The “Ask” choice for what Enter does while an agent works is now “Deliver to the running turn”; nobody is asked each time anymore. If you chose Queue or Helper before, that choice is kept.

### Fixed

- Stopping an agent and sending a message right away could let a stray line from the stopped reply appear in the new one.
- Answering a question or an approval a split second before the agent finished could be recorded as cancelled.
- A failed first start could make your next try fail too (“The agent process exited unexpectedly”), and a message sent while an approval was pending could reach the agent after your approval instead of before it.
- A sentence could break in two in the middle of a reply, with the second half brighter.
- Tooltips piling up when you Tab quickly, clipped focus rings, the Copy button printing over a message's last line, review buttons being live while the diff loaded, and the menu-bar “Needs you” count disagreeing with the app.

## v0.1.11 — 2026-10-30

### New

- **GitHub, built in.** A new **GitHub** button in the Review panel does what used to need a terminal. **Sign in** runs `gh auth login` in a window and then connects git to that sign-in, which is what pushes from Armada were missing (git can't ask for a password here). **Push** sends the agent's current branch to GitHub, never forced. **Create repository & push** turns the project into a new GitHub repository (setting up git and making a first commit if the folder has none, leaving out files that look like secrets such as `.env`), private by default. Pushes that fail for lack of credentials now say so and point to the button, instead of a bare git error.

- **Start up to 8 agents at once on the same task.** The home composer and the New agent dialog have an **Agents** stepper (1 to 8). With more than one, each agent runs in its own worktree and branch, so they can't overwrite each other, and Start becomes “Start 4”. They open together inside their project, in a grid that fits the window (4 as 2×2, 8 as 4×2; fewer columns in a narrow window, then tabs), numbered Claude #1, #2… If some fail to start, the prompt is kept and a retry starts only the ones that failed, in the same grid. It needs a git repository, and Armada tells you when the folder isn't one.

- **Projects tab.** The first tab is now **Projects**, and the sidebar is organised by project: each folder is a row with its agents under it, a count, a “N need you” badge and a **+**. Click a project to see all its agents together in the same grid, with a box underneath to start more of them (1 to 8 at a time) in that project; **+** takes you straight to that box. Click an agent's card (or **Tell it something**) to select it, and the box becomes that agent's own message box, so you can tell it something without leaving the grid; **New agents** switches back. **Open** goes to the agent's conversation, and the **project button at the top left** of it brings you back to the grid with that agent still selected. Projects that need you come first, and ⌘1–9 follow the new order.

### Fixed

- **Agents that were already running still said they can't show pictures.** Claude ignores new instructions when an existing conversation is resumed, so only brand-new agents knew. Existing agents now get a short note about it ahead of their next message, once.

## v0.1.10 — 2026-10-29

### New

- **Armada brings its own Claude Code, Codex and Grok.** It installs its own pinned copies in the background, uses them instead of whatever is on this computer, and keeps them up to date by itself (new releases come from the official npm registry, checked every few hours, and never wait for an Armada release). Signing in, checking an account and running agents no longer depend on your PATH, launcher scripts or installed versions. A new **Settings → Agent tools** page shows each tool's version, whether it is bundled or a system install, and has **Update**, **Check for updates**, **Roll back** to the version Armada was tested with, and an **Update automatically** switch. Every update is verified and rolled back if the tool no longer starts, and updates wait while an agent of that provider is mid-turn.

- **Agents know they can show pictures.** Armada now tells Claude and Codex that their replies can embed images (`![description](path)` for a file in the project or a temp file they mention, or a small inline `data:` picture), so they stop saying they can't. Inline `data:` pictures (png, jpeg, gif, webp) now display on the desktop and the phone.
- **Plan approval.** When Claude finishes planning and asks to start coding, the plan appears as a card you can read (rendered as markdown) with clear choices: approve and auto-accept edits, approve and review each edit, or keep planning, optionally with feedback. On the desktop and the phone. Keyboard shortcuts never pick an "always allow" choice for a plan.
- **Project settings.** Settings → Projects (or an agent's menu → Project settings) lets you edit a project's `CLAUDE.md` and `AGENTS.md`, manage its permission rules (always allow / ask / deny, shared or local), and see its hooks, custom commands and skills.
- **Budgets.** Set a daily cap and a per-agent cap (Settings → Budgets). Armada warns at 80% and again when a cap is hit, and can pause the agents that went over (their queued messages stay queued). The Usage view shows today's spend against the daily cap, and agents near their cap show a badge.

### Changed

- **A live line shows what the agent is doing.** Under the last message, one quiet line says what it is working on right now ("Running `npm test`", "Reading src/app.ts", "Editing 2 files", "Thinking…", "Writing…") with the elapsed time, like Claude on the web. While sub-agents run it reads "Waiting on N sub-agents"; open it to see each one's kind, description, model and effort (or what it inherits), time running and tool calls so far. The same chips show on sub-agent cards. On the phone and the desktop.
- **The conversation no longer jumps around.** What the agent says now always stays in view: before, a message you were reading could fold into a "used 1 tool" line when the next step started, and fold back out again later, and a lone tool call popped in and out while "Waiting on N sub-agents" was showing. Only runs of two or more tool calls and thoughts fold into one line now, and what is folded depends only on the conversation itself (not on what is on screen or what the agent is waiting for), so a row never changes under you. On the phone and the desktop.
- **Phone: tool calls are small.** Commands and edits start collapsed, even while running or after failing: a running command shows its newest output line in its row, a failed one an "exit N" badge, and tapping opens it. The opened command and its output have a height limit and scroll.
- Command output no longer shows the markdown fence (` ```console `) the Bash tool wraps it in, on the phone and the desktop.

### Fixed

- **Codex sign-in showed a blank window.** Armada ran a launcher script that re-checks for updates over the network before every start (a minute or more, then nothing). Programs are now looked up so such launcher scripts are skipped, which also speeds up GitHub (`gh`) features.

## v0.1.9 — 2026-10-29

### New

- **Agents can ask you questions.** When Claude asks you to choose (its multiple-choice questions, like in Claude Code), Codex asks for input, or an MCP server needs details, the question now appears as a card in the conversation: pick options (one or several), type your own answer under "Other", fill in text, yes/no or number fields, then Submit or Skip. On the desktop, number keys pick, arrows move and Enter submits. The agent waits for you like it does for an approval: it shows **Needs you**, lands in the Inbox, Triage and Mission Control, and notifies you. It works from the phone too. Before, Claude's question tool was switched off in Armada and Codex's questions were answered with nothing.

- **Pictures the agent sends now show.** When a model puts an image in its reply, Armada used to drop it silently. It now appears in the conversation, in order, and you can click it to enlarge (desktop and phone).

### Changed

- An agent waiting on you now shows **Needs you** (it may be an approval or a question).
- **Phone: closer to the desktop.**
  - Agent text renders like the desktop: nested and loose lists, task lists, tables, headings, hard line breaks, escapes, local images, diffs coloured, and basic syntax highlighting in code blocks.
  - Finished work folds into one line ("Read 5 files, edited 2, ran 4 commands") with the answer kept visible; tap to expand.
  - Sub-agent cards show their final report and keep showing background sub-agents as running.
  - Command output is cleaned of terminal codes, and calls that never finished show as paused instead of spinning.
  - The working indicator shows elapsed time and "Waiting on N sub-agents".
  - Tap a file in the Done card to open its diff.
  - Deny an approval with a reason, insert prompt templates in the composer, and see what happened after Commit & merge, with "Ask agent to resolve" on a conflict.
  - Rate-limited agents show a usage-limit indicator.

## v0.1.8 — 2026-10-29

### Changed

- **"Send now" no longer stops the agent.** For Claude and Codex agents, sending a queued message now adds it to the turn that's running, like typing into Claude Code while it works: the agent reads it at its next step and keeps going, and its sub-agents and background tools keep running. The message appears in the conversation where you sent it. To stop the turn and run the message instead, use the ⚡ **Stop & send** button next to it. Agents that can't take messages mid-turn show **Interrupt & send**.
- **`/rc` works.** Slash commands can be found by their initials, as in Claude Code: `/rc` finds and runs `/remote-control` (continue a Claude session from claude.ai/code or the Claude app). A queued slash command's **Run next** puts it first in line, since commands only work at the start of a turn.

### Fixed

- **Secrets stay out of commits and conversations.** The "looks like a secret" check for commits now works for agents running directly in your own folder (before, it silently never matched), including leaving files out. A secret you type into an agent's question (an API key or password) is no longer saved in the conversation.
- **Questions behave.** A question no longer stays "needs you" after the agent stops, exits, or withdraws it, and the phone no longer keeps showing one that is already answered. Arrow keys only move the cursor on a question (they used to answer it), Enter on a multi-question card moves to the next question instead of sending it half-answered, and keyboard shortcuts only act on the focused agent when two are shown side by side.
- **Pictures are capped** at 24 per turn (repeats skipped), and image paths that point at another computer (`\\server\share`) are refused.
- **Phone polish from a full review.** Opening an agent no longer lands mid-conversation, the live work group no longer opens and closes by itself, the queue is one tidy "2 queued" row with labelled actions, prompt templates can't insert unfilled `{{placeholders}}`, approvals always read Deny / Approve, a rate-limited agent shows "Usage limit" instead of an error, the sub-agent pulse no longer looks broken, and a few text-clipping and contrast problems are fixed. Markdown links can no longer slow the page on adversarial text.
- **Phone: committing can't sneak in secret files.** If a commit would add files that look like secrets (`.env`, keys), the phone asks first, like the desktop: leave them out, or include them anyway. The server enforces it too.
- **Sign-in and account status.** Claude sign-in, account status and the version check now use the Claude Code that ships inside Armada instead of whatever `claude` is on your PATH, and error messages say what actually went wrong ("didn't answer in 20 seconds") instead of always "not installed". If a sign-in window shows nothing for 6 seconds, it now prints the command it is running.
- **Phone: attaching photos works again.** The phone app's security policy blocked the step that reads a picked photo, so every attachment failed with "Couldn't read…".
- **Phone: Stop & send.** The phone's queue gets the same ⚡ Stop & send (with a confirmation) and "Run next" for commands as the desktop.
- **Phone: Commit and Commit & merge** no longer report a failure when commit hooks take more than 15 seconds.
- **Phone: approvals you swipe just before locking the phone** are still delivered.
- **Phone: a paired phone** that scanned a fresh code while the computer was asleep no longer ends up back on the pairing screen; and that screen no longer flickers while it retries.
- **Phone: the agent list refreshes** reliably after reconnecting, and Back works in one tap after opening Review from a sheet.
- **Phone: typing** no longer leaves an empty band above the iPhone keyboard, and sheets (like the commit message) stay above the keyboard.
- **Phone: large diffs** say when they're cut short, and are cut between files instead of mid-line.
- Retried requests from the phone (start an agent, send a message) are never cut off halfway when the phone gives up waiting.

## v0.1.7 — 2026-10-28

### New

- **Remote access over Tailscale.** Settings → Remote & mobile → Reachable from → **Tailscale**. Armada stays on this computer only, and Tailscale Serve shares it with your own devices at an HTTPS address, so your phone can reach it from anywhere with no ports opened on your network or firewall. If something's missing (Tailscale not installed or signed in, Serve permission, HTTPS certificates), Armada shows the one step to fix it.

### Fixed

- **Pairing your phone with a VPN on.** With a VPN connected (Proton VPN, WireGuard, …), the pairing QR code pointed at the VPN's address, so the phone sat on a blank page. Armada now listens on your Wi-Fi or Ethernet address, and Settings → Remote & mobile has a **Network** picker to choose another one.
- **Firewall hint.** On Linux, when ufw blocks Armada's port, Remote & mobile shows the one command that lets devices on your network in.

## v0.1.6 — 2026-10-28

### New

- **Helper agents.** Send a message while an agent is working and start a helper instead of queueing it (Ctrl/⌘+Enter, or choose when asked; Settings → Behavior sets the default). The helper works in parallel on a copy of the agent's current files, merges its changes back into the main agent, and receives the main agent's. Helpers tile beside the main agent with their own conversation and composer, show their sync state, and can ask the main agent to resolve a conflict.
- **Preview becomes a front-end loop.** The Preview pane can send a screenshot of the page (at the current device width) to the agent, collect the page's console errors, warnings and uncaught exceptions behind a badge with a "Send to agent" summary, and pick an element on the page to send its selector, text, size and an optional cropped image. It works through a small local proxy that only forwards to the dev server you chose (hot reload keeps working); turn it off under the pane's ⋯ menu if a page misbehaves behind it.
- **A calmer, easier-to-read conversation.** Replies sit in a centered reading column with clearer headings, lists, tables and quotes; each turn starts with the agent's name, and narration between tool calls is softer than the final answer. Tool activity is a quiet one-line trace, command output shows a compact tail with "Show all N lines", and the end of a turn is a slim "Done in 6m 42s · 3 files changed" footer with the metrics in a tooltip.
- **Composer choices are remembered.** The model, effort and other options you pick are kept per agent across restarts and used for new agents of the same provider. Permission mode stays a per-agent choice. Reset what's remembered in Settings.
- **Copy diagnostics for bug reports.** Settings → About (and the command palette) copies a report with versions, system info, a settings summary, detected tools and the recent log, or saves it to a file. Keys, tokens, emails, prompts and file paths under your home folder are removed.

### Fixed

- **Review opens fast and stays smooth on huge diffs, including Git LFS repos.** Reviewing thousands of changed files (or a diff near the 8 MB cap) no longer freezes the sheet: files load and highlight as you scroll, giant files start collapsed with a "Show diff" button, and binary/LFS assets are compact rows you can hide. If a repository uses Git LFS but Git LFS isn't installed, Review now says so, with the install command, and pauses Commit and Merge until it is.
- **The chat stays put.** A finished command no longer folds away while you can see it (it folds once it has scrolled out of view), command output boxes keep a fixed height while they stream, and the view stays pinned to the bottom when a sub-agent card grows.
- **"Jump to latest" goes away at the bottom.** Scrolling back down with the mouse wheel hides it again, it no longer appears when a conversation is too short to scroll, and scrolling inside command output or a code block no longer triggers it.
- **No more jumping "Used 1 other tool" row** while sub-agents run: a sub-agent's tool call no longer flashes in the chat for a couple of seconds before moving into its card.
- **Safer agent folders.** Creating an agent's or helper's worktree no longer runs the repository's git hooks; helper merges keep file permissions and clean up after an interrupted merge.
- **Smaller things.** Tile widths are remembered; Review's narrow-window file picker is searchable and handles thousands of files; Reset in Settings can also clear each agent's saved choices; code comments are easier to read in the light theme.

## v0.1.4 — 2026-10-28

### New

- **Preview is now a pane beside the chat.** Web previews open on the right of the conversation (resizable, with a maximize button and device sizes) instead of squeezed under it. A Preview button appears in the agent header once a dev server is up, and Preview is also in the command palette and on Ctrl/⌘+Shift+P. It now picks the server the agent mentioned last, and loads servers that listen only on IPv6.
- **Localhost links open in Preview.** Clicking a `localhost` / `127.0.0.1` link in an agent's message, tool output or terminal now opens it in that agent's in-app Preview instead of your browser. Ctrl/⌘-click, Shift-click or middle-click still opens the browser.
- **Voice is one click from the composer.** A mic button starts on-device dictation and a
  waveform button talks to Armada (GPT voice); if either isn't set up yet, it points you to the
  right Settings page.
- **Commit & merge says the merge is local** and offers a "Push to origin" button, with a
  copyable command.

### Fixed

- **Voice dictation starts.** Pressing the mic in 0.1.3 failed with "Couldn't start dictation:
  state not managed for field `core`". A new check keeps this kind of mistake from reaching a
  release again. Dictation also no longer leaves the microphone open when stopped mid-start, and
  ends itself at the recording limit.
- **"Waiting on N sub-agents" stays put** instead of jittering or disappearing while background
  sub-agents run, and their activity no longer reshuffles the conversation.
- **A tidier composer.** The status row says "Working…" or "Waiting for approval" without a
  double Esc hint crowding it out (press Esc twice still stops), dictation and voice are one
  compact control, and Send/Queue stay greyed out until there's something to send.
- **Agent view keeps room for the conversation.** The header is one fixed-height row, the queue
  folds to a one-line summary, the usage-limit card is a single card, and toasts, the voice panel
  and "Jump to latest" no longer cover the composer or text.
- **Voice assistant asks before acting.** Starting an agent or sending a message needs your
  on-screen Confirm (Enter) or Cancel (Esc), and assistant-started agents always ask before
  acting. The mic is muted while it talks unless you turn on the headphones setting, usage is
  saved as you go, and a temporary error no longer hides a session that is still running.
- **Safer by default.** The Run button on code blocks asks first for anything beyond plain build,
  test and read-only commands; GitHub CLI calls get the same git hardening as Armada's own git
  commands; more credentials are redacted (URL passwords, auth headers, JWTs, GitLab, npm, Stripe,
  Google and Hugging Face tokens); desktop Approve buttons only appear for short commands with no
  hidden characters; local model servers no longer follow redirects.
- **Secrets survive a locked keychain.** A locked or failing OS keychain no longer wipes saved MCP
  and agent secrets, and unresolved secrets are no longer passed to agents as `keychain:` text.
- **Checkpoints are more reliable.** No stale snapshot after a branch switch, reset or pull; more
  credential files are kept out of snapshots; deleting an agent with unsaved work keeps its
  checkpoints; Restore is disabled while the agent works.
- **Cancel means cancel.** Cancelling while the pre-message checkpoint runs now stops the turn
  instead of sending the message anyway.
- **Undo after deleting an agent** keeps its terminals and composer draft.
- **Accurate turn summaries.** The "files changed" card counts files changed by shell commands,
  and fast-exiting terminals show as exited.
- **Linux fixes.** Agents, tools and terminals no longer inherit the AppImage's library paths
  (fixes curl/git symbol errors); Armada starts without a tray library; on Wayland, Settings
  explains how to bind `armada --new-agent`, which now also works on a cold start.
- **The remote server recovers by itself** after a network drop. Launching at login no longer
  flashes the window, and quitting via log-off still shuts agents down cleanly.
- **Less battery use.** Preview detection pauses while the window is hidden or unfocused.
- **Phone.** Local-model agents can be started, pairing messages are accurate, "Try again" reuses
  the same code, expired share links say so, shared agents load full history, and a "Can't reach
  Armada" page shows if the app can't load.
- Makefile variable assignments no longer show up as run targets, and usage meters drop windows
  that already reset.

## v0.1.3 — 2026-10-28

### New

- **Talk to Armada with the voice assistant.** Press Ctrl/Cmd+Shift+A (or the new title bar button) and
  speak: ask what your agents are doing, start an agent in one of your projects, message or stop one,
  or jump to Mission Control, the inbox or an agent's diff. A small panel shows live captions, what it
  did (with an Open link for each action), the elapsed time and an estimated cost, and you can mute or
  end it any time. It can never approve or deny permissions, delete or archive agents, commit, push or
  change settings. It's off by default and needs an OpenAI API key account (add one in Accounts, then
  choose it in Settings > Voice assistant). Your voice and the agent information it reads are sent to
  OpenAI's Realtime API and billed to that account per minute; sessions end on their own after a
  maximum length or silence you choose.
- **Run models on your own computer.** A new "Local" provider runs agents on Ollama, LM Studio, or any
  OpenAI-compatible server (llama.cpp, vLLM, a GPU box on your network) instead of a cloud account. Add
  a server in Accounts and Armada detects Ollama and LM Studio for you, shows what's running and which
  models it has, and lets you pick one (and switch later) when you start an agent. With Ollama you can
  download a recommended coding model from inside the app. Local agents are free, need no sign-in, and
  nothing leaves your computer unless you point at another machine, which Armada warns about. Small
  models can struggle with tool use and long tasks. Needs the Codex CLI installed, and a server that
  supports the OpenAI Responses API.
- **Run commands from the chat.** Shell code blocks in an agent's replies now have a Run button
  (Ctrl/Cmd+Enter when the block is focused) that opens a new terminal in the agent's workspace
  panel and runs the commands there. Anything beyond plain common commands asks first, and "Paste
  without running" puts the commands in the terminal and leaves pressing Enter to you.
- **You can tell when an agent is done.** The thinking indicator now turns into a "Done" line with
  the turn's time (or "Stopped" / "Stopped with an error"), the status pill shows a green "Done"
  until your next message, the window title shows what the selected agent is doing, the taskbar
  highlights when an agent finishes or needs approval while you're away, and the message box
  invites a reply. A soft chime plays when the agent you're watching finishes a task longer than 30
  seconds (Settings, Notifications).
- **Checkpoints.** Every message you send saves a snapshot of the agent's files first. "Restore
  to here" on any of your messages puts the files back the way they were (with a preview of what
  changes), and "Restore and edit prompt" lets you try again differently. Restores can be undone.
  Works in any git project; your branch, commits and staged changes are never touched.
- **Workspace panel.** Real terminals in each agent's folder, one-click project scripts (npm,
  pnpm, yarn, bun, cargo, make, just, pytest, go), and "Send to agent" to paste output into the
  message box. Toggle with Ctrl/Cmd+`.
- **Live preview.** When an agent (or one of your terminals) starts a dev server, it appears in the
  workspace panel's Preview tab, next to the conversation. Switch device widths, reload, or open it
  in your browser. Only servers on your own computer are shown.
- **See every running sub-agent.** The title bar shows how many sub-agents are running across all
  agents, agent list rows show their own count, and the agent header lists each one with its task,
  current step and running time; click one to jump to it. Background sub-agents (started in
  parallel) now count as running until they finish, instead of disappearing right away.
- **You can see when the agent is thinking.** From the moment you send a message until the agent
  replies, an animated indicator with elapsed time shows it's working, including pauses between
  steps.
- **Pull request and CI status.** Each agent shows its PR, check results and review state. "Fix
  CI" sends the failing logs to the agent; "Address comments" sends reviewers' feedback. You see
  and can edit the message first.
- **Voice dictation.** Speak instead of typing: press the mic in the message box (or
  Ctrl/Cmd+Shift+D). Speech is transcribed on your computer with Whisper; audio never leaves it.
  The speech model downloads once, when you choose to (~142 MB by default).
- **Syntax highlighting** in code blocks, diffs and commands, matching each theme.
- **Plan and usage limits while you work.** The agent header shows your plan (e.g. "Claude Max 20x")
  and your 5-hour and weekly usage, colored as you near a limit. Click it for both meters and
  when each resets. Claude limits update as the agent works; Codex limits as before.
- **Quieter timeline.** A run of tool calls, thoughts and in-between messages folds into one line
  that shows the current step while the agent works, then a summary ("Read 4 files, edited 2
  files, ran 3 commands"). Press the arrow to see every step. Answers, approvals, plans and
  errors stay in view.
- **Interface scale.** Make the whole app bigger or smaller in Settings → Appearance (75–150%),
  or with Ctrl/Cmd `=` / `-` / `0`.

### Fixed

- **Faster while agents work.** Streaming replies no longer re-render the whole agent view, sending a
  message waits much less for its checkpoint on large projects (and never more than a few seconds), and
  very long code blocks stay smooth while they stream in.
- **UI polish.** The workspace panel never pushes the message box off screen, background sub-agents show
  as running, dictation types into the message box you're using, the pull request chip says "2 failing",
  shortcut hints match your platform, and lists line up their status icons and actions. Buttons that only
  had an icon now have labels for screen readers.
- **Safer git and pull-request prompts.** Armada's own git commands (commit, merge, push, delete) no longer
  run programs or hooks that a project's `.git/config` configures, such as filters, pagers, editors, SSH
  commands or a repository-local hooks folder (such as husky's; run those hooks from your terminal), and refuse to push when the project's config rewrites push
  addresses; your own global git settings (like Git LFS) keep working. Deleting an agent's worktree can no
  longer remove folders outside Armada's own worktrees folder. "Fix CI" and "Address comments" now label
  CI logs and review comments as text written by other people, show who wrote each one, leave out comments
  from people outside the project unless you choose to include them, and the preview says to review it
  before sending. Restored conversation history is quoted as history, not instructions. Committing from the
  review sheet asks first when new files look like secrets (`.env`, `*.pem`, `id_rsa`, ...) and can leave
  them out. New schedules start in Ask mode in their own worktree, and choosing Auto explains the risk.
  Codex agents that reattach to an earlier thread keep the same sandbox and approval settings.
- **Safer phone pairing and share links.** The pairing QR code no longer contains a permanent key: it holds a
  one-time code that works once and expires after 5 minutes, and each phone gets its own key. Settings, Remote
  lists your paired devices (name and last seen) with a Revoke button for each, plus "Unpair all". Phones that
  were already paired keep working as one "Previously paired phone" until you revoke it. Keys and share links are
  stored only as hashes. Share links now expire (1 hour, 24 hours or 7 days; 24 hours by default) and stop when
  the agent is archived or deleted. People with a share link see the conversation with secrets hidden and a short
  outline of the tools the agent ran, but no command output, file contents, diffs, approval requests or local
  paths. Remote access over the network now refuses public addresses (use Tailscale), limits connections per
  device, rejects requests from other websites, and says plainly that traffic on the local network is not
  encrypted. The phone app only follows pasted pairing links to private addresses without asking, and no longer
  re-displays its own credentials.
- **Safer Run button and links.**
  - Code blocks containing hidden or control characters (the kind that can make a command look different
    from what runs) show a warning with those characters made visible, and can't be run or pasted.
  - Run now asks first for anything except plain common commands (`ls`, `git status`, `npm test`,
    `cargo build`, ...); pipes, redirects, `$(...)`, `sudo`/`doas` and the like always show the full
    command for confirmation.
  - Long permission requests no longer offer Approve/Deny in a desktop notification (the text may be
    clipped); open them in Armada to review the whole command.
  - Links in terminal output only open http(s) and mail links in your browser, and a message link whose
    text names one site but goes to another asks before opening.
  - Local model servers: addresses with a username or password, and link-local or cloud-metadata
    addresses, are refused, downloads are limited to your own machine or network, and `127.evil.com` is
    no longer treated as this computer.
- **Agent CLIs install pinned, verified versions.** Armada now installs exact, tested versions of Claude Code, Codex and Grok (not "latest"), downloads a pinned Node.js whose checksum is built into the app, and only runs the install scripts those CLIs need.
- **Pasting images on Linux.** Screenshots and image files copied in a file manager now paste
  into the message box on Wayland (Hyprland, sway, GNOME, KDE), where they were silently dropped.
- **Privacy hardening.**
  - Phone pushes now say only which agent needs you and why. Showing the agent's own message text is opt-in
    (Settings → Phone push → Push detail), and secrets are scrubbed from it.
  - Secrets in MCP server and custom agent settings (environment values and headers) are kept in your OS
    keychain instead of Armada's database; existing ones move over automatically.
  - Checkpoints no longer snapshot untracked credential files (`.env`, `*.pem`, `*.key`, `id_rsa*`,
    `.npmrc` and similar), and restoring a checkpoint never touches them.
  - Agent output is no longer written to Armada's log files by default, log files are private to you, and
    each day's log is capped at 20 MB.
  - Pasting an image path as text only attaches files inside the agent's project, and linked or
    non-image files are refused.

## v0.1.2 — 2026-10-28

### Remote control from your phone

- Start Claude, Codex, Grok and custom ACP agents from the phone, with photos, per-provider
  mode/model/effort and account switching.
- Stop, resume and archive agents; edit the queue, send now or clear it; review the diff and
  Commit or Commit & merge.
- See screenshots, sub-agent cards and turn summaries.
- Faster, smaller phone app (80 KB), smoother on iOS, safer swipe approvals, better accessibility.
- Hardened server: authentication before anything is read, per-token stream limits, read-only
  share links with a field allowlist.

### Desktop

- Message queue, sub-agent cards, a "Done" review card and a Needs-you triage view (Ctrl/Cmd+J).
- Approve from the keyboard, including deny-with-reason.
- Prompt-first home screen with remembered defaults, and Auto/Ask per agent.
- Comment on diff lines, revert a file or a hunk.
- Paste and test MCP servers, find projects automatically, compact long conversations,
  shortcut cheat sheet.
- Faster with long conversations: batched events, paged and virtualized timeline, lazy diffs,
  smaller download.

### Fixes

- Stopping, sending and starting agents no longer race. The queue survives restarts, and hung or
  orphaned agent processes are always cleaned up; no agent outlives the app.
- A start cancelled by "send now" is no longer reported as a crash.
- Each account's environment is isolated, so API keys from your shell don't leak into the wrong
  account.
- Safer worktree deletion, recovery from a damaged database, and data files readable only by you.
- Sign-in cleanup works on macOS, and projects show their real folder names on case-insensitive
  disks.
- More robust notifications, sounds, terminal, signal handling, logs and update checks.

## v0.1.1 — 2026-10-28

- **Works in any window size.** Built for tiling window managers (Hyprland, i3, sway) that
  ignore minimum sizes: every screen adapts from 560 to 2560 px wide and down to 600 px tall.
- The agent list docks beside the conversation on wide windows and becomes a drawer on narrow
  ones (Ctrl/Cmd+B).
- Headers, the composer toolbar and the title bar fold into icons and menus instead of clipping.
  Settings uses a pill strip on narrow windows, and dialogs become sheets.

## v0.1.0 — 2026-10-28

First release: one desktop app to run Claude Code, OpenAI Codex, xAI Grok and any ACP agent side
by side, across several accounts.

- Agents in isolated git worktrees, with review, commit, merge and pull requests built in.
- Multiple accounts per provider, API keys in the OS keychain, and switching accounts when one
  hits its usage limit.
- MCP servers for every provider, schedules, templates, slash commands, image attachments and
  `@file` search.
- One-click setup that installs Node.js and the agent CLIs without admin rights.
- Tray, sounds, notifications you can approve from, quiet hours, ntfy push, a global hotkey and
  autostart.
- Mission Control, Inbox, Compare, Usage, Schedules and a command palette, in three themes.
- A phone companion for pairing, approvals and prompts.
- Signed automatic updates.
