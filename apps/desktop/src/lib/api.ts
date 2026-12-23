// Typed wrappers around the Rust commands in apps/desktop/src-tauri/src/commands.rs.
// Every backend call in the UI goes through here.
//
// Outside Tauri (plain `npm run dev` in a browser) every call is routed to an
// in-memory mock backend (./mock.ts) so the UI can be developed and reviewed
// without the Rust side. The mock is code-split and never loaded inside Tauri.
// Served by kvistcode-server (`npm run build:web`), the same calls go over HTTP
// (./server/transport.ts); see ./host.ts.

import { Channel, invoke as tauriInvoke } from "@tauri-apps/api/core";
import { listen as tauriListen, type EventCallback, type UnlistenFn } from "@tauri-apps/api/event";
import { host } from "./host";
import type { DeviceLevel } from "./server/auth";
import { onWindowEvent, serverEvents, serverInvoke, serverInvokeWithChannel } from "./server/transport";
import type {
  ExternalSession,
  ImportExternalRequest,
  CompanionInfo,
  ProjectRefresh,
  CheckpointList,
  ForkAgentRequest,
  QuestionAnswers,
  RestorePreview,
  RestoreResult,
  SideChatEntry,
  TurnDiff,
  Account,
  Agent,
  AgentDiff,
  AppState,
  Attachment,
  NewProject,
  KvistcodeEvent,
  AttentionReason,
  CreateAccountRequest,
  CommitSummary,
  PrPrompt,
  PrStatus,
  BoardCard,
  IssueList,
  IssueStart,
  MergeMethod,
  CreateAgentRequest,
  CustomAgent,
  RegistryAgent,
  LocalKind,
  LocalProbe,
  McpServer,
  PullProgress,
  Hardware,
  LocalHealth,
  LocalMcpStatus,
  LocalPrefs,
  SpeedResult,
  Provider,
  ProjectScript,
  ProviderInfo,
  RemoteStatus,
  Schedule,
  SearchResults,
  NavigateTarget,
  Settings,
  SavedSettings,
  BudgetChoice,
  BudgetStatus,
  UsageRow,
  StartPoints,
  OutputFilterStats,
  AlertKind,
  ShareLink,
  ShipResult,
  BaseBranchStatus,
  BaseDrift,
  GithubStatus,
  PublishResult,
  RepoInfo,
  TimelineItem,
  UpdateInfo,
  VoiceAssistantUsage,
  VoiceDownloadEvent,
  VoiceInputDevice,
  VoiceStatus,
  VoiceTranscript,
  WakeStatus,
  WorkflowProgress,
  BackgroundTasks,
  CleanResult,
  StorageReport,
  ResolvedWorktreeHooks,
  SandboxCapabilities,
  EditorInfo,
  WorkspaceFile,
  WorkspaceFileSave,
  AutoReviewConfig,
  Trigger,
  TriggersView,
  TriggerWebhookInfo,
  TriggerWebhookStatus,
} from "./types";
import type {
  InstructionDoc,
  InstructionFileName,
  PermissionRules,
  ProjectConfig,
  SettingsFile,
  SettingsScope,
} from "./projectConfig";
import type { InstructionSave, SkillDoc, SkillInfo, SkillScope, SkillToggles, SwitchScope } from "./toolkit";
import { onVoiceBus } from "./voiceBus";
import type { ScreenContext } from "./screenContext";
import type { VaAction, VaEvent, VaLogEntry } from "./voiceAssistant";

export const EVENT_CHANNEL = "kvistcode://event";

export interface ListItemsOptions {
  beforeSeq?: number;
  limit?: number;
}

/**
 * The browser mock ships only in dev, or in builds with VITE_KVISTCODE_MOCK=1 (for UI review);
 * otherwise this is statically false and the mock chunk is dropped from the bundle.
 */
const MOCK_ENABLED = import.meta.env.DEV || import.meta.env.VITE_KVISTCODE_MOCK === "1";

export const isTauri = () => typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

/** One backend call: Tauri IPC in the app, HTTP when served by kvistcode-server. Both reject with a message string. */
function invoke<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  return host === "server" ? serverInvoke<T>(command, args) : tauriInvoke<T>(command, args);
}

/** Tauri window events; served by kvistcode-server, the ones the server sends as `window_event` on its stream. */
function listen<T>(event: string, cb: EventCallback<T>): Promise<UnlistenFn> {
  if (host !== "server") return tauriListen<T>(event, cb);
  return Promise.resolve(onWindowEvent(event, (payload) => cb({ event, id: 0, payload: payload as T })));
}

const tauriApi = {
  // state
  getState: () => invoke<AppState>("get_state"),
  /**
   * Timeline items, oldest first. With `limit`, returns the newest `limit` items (tail-first);
   * with `beforeSeq`, only items with seq < beforeSeq (page up).
   */
  listItems: (agentId: string, opts?: ListItemsOptions) =>
    invoke<TimelineItem[]>("list_items", { agentId, beforeSeq: opts?.beforeSeq ?? null, limit: opts?.limit ?? null }),
  /** How a Claude "Workflow" run is going; the backend finds its transcript folder from the tool call. */
  workflowProgress: (agentId: string, toolCallId: string) =>
    invoke<WorkflowProgress>("workflow_progress", { agentId, toolCallId }),
  /** Background commands, helpers and monitors still running after its turn ended (counts only). */
  backgroundTasks: (agentId: string) => invoke<BackgroundTasks>("background_tasks", { agentId }),
  /** Full-text search over every conversation (archived ones too), grouped by agent. */
  searchConversations: (query: string) => invoke<SearchResults>("search_conversations", { query }),

  // agents
  createAgent: (req: CreateAgentRequest) => invoke<Agent>("create_agent", { req }),
  /**
   * Sends a message. `deliver`: while the agent works, hand it to the running turn (it reads it at its
   * next step, nothing is stopped) instead of queueing it; the backend queues it anyway when it can't.
   */
  sendPrompt: (agentId: string, text: string, attachments?: Attachment[], deliver?: boolean) =>
    invoke<void>("send_prompt", { agentId, text, attachments: attachments ?? [], deliver: deliver ?? false }),
  /** Loads an image file an agent referenced (relative to its cwd; images ≤10 MB in the agent's folders or temp dir). */
  readImage: (agentId: string, path: string) => invoke<Attachment>("read_image", { agentId, path }),
  /** Loads a picture stored for a timeline item, by the file name in its `path`. */
  readPicture: (path: string) => invoke<Attachment>("read_picture", { path }),
  /** Where new projects go by default (`~/Projects`); empty when unknown. */
  defaultProjectsFolder: () => invoke<string>("default_projects_folder"),
  /** Makes `<parent>/<name>` (and a git repo with a first commit when `git`); never touches a folder that has files in it. */
  createProject: (parent: string, name: string, git: boolean) =>
    invoke<NewProject>("create_project", { parent, name, git }),
  /** Images on the system clipboard, read natively (fallback when a paste event carries no image file; Linux only). */
  readClipboardImages: (agentId?: string) =>
    invoke<{ attachments: Attachment[]; problems: string[] }>("read_clipboard_images", { agentId: agentId ?? null }),
  /** Fuzzy file search in the agent's cwd: top 50 relative paths. */
  listFiles: (agentId: string, query: string) => invoke<string[]>("list_files", { agentId, query }),
  // project settings: instruction files, permission rules, hooks, commands and skills of a project
  projectConfig: (project: string) => invoke<ProjectConfig>("project_config", { project }),
  /** Replaces the allow/ask/deny lists in settings.json or settings.local.json, keeping all other keys. */
  projectSaveRules: (project: string, scope: SettingsScope, rules: PermissionRules) =>
    invoke<SettingsFile>("project_save_rules", { project, scope, rules }),
  // tools & instructions: safe instruction-file saves and the skills Claude Code loads
  /** Reads CLAUDE.md / AGENTS.md fresh from disk (to reload after an outside edit). */
  instructionsRead: (project: string, file: InstructionFileName) =>
    invoke<InstructionDoc>("instructions_read", { project, file }),
  /**
   * Saves unless the file changed on disk since `expectedStamp` (the stamp loaded; null = it didn't exist) and
   * `force` is off: then nothing is written and `saved` is false with the file as it is now.
   */
  instructionsSave: (
    project: string,
    file: InstructionFileName,
    content: string,
    expectedStamp: string | null,
    force: boolean,
  ) => invoke<InstructionSave>("instructions_save", { project, file, content, expectedStamp, force }),
  /** Your skills, the project's (when given) and installed plugins'. */
  skillsList: (project: string | null) => invoke<SkillInfo[]>("skills_list", { project }),
  /** A skill's SKILL.md by the id skillsList returned. */
  skillsRead: (project: string | null, id: string) => invoke<SkillDoc>("skills_read", { project, id }),
  /** Creates SKILL.md from a template for you ("user") or the project ("project"); never replaces a skill. */
  skillsCreate: (project: string | null, scope: Exclude<SkillScope, "plugin">, name: string, description: string) =>
    invoke<SkillInfo>("skills_create", { project, scope, name, description }),
  /** Skills Kvistcode hides from Claude agents (by folder name): everywhere, and in `project`. */
  skillsToggles: (project: string | null) => invoke<SkillToggles>("skills_toggles", { project }),
  /**
   * Switches a skill on or off for "global" (all projects, your own skills) or "project". Only Kvistcode's own
   * list changes, never a skill file; Claude agents pick it up when they next start.
   */
  skillsSetEnabled: (project: string | null, scope: SwitchScope, id: string, enabled: boolean) =>
    invoke<SkillToggles>("skills_set_enabled", { project, scope, id, enabled }),
  /** Starts a helper agent beside a busy one: runs now, in parallel, on a copy of the main agent's files. */
  spawnHelper: (parentId: string, prompt: string, attachments?: Attachment[]) =>
    invoke<Agent>("spawn_helper", { parentId, prompt, attachments: attachments ?? [] }),
  /** Merges the helper and its main agent now (when both are idle enough to do so). */
  syncHelper: (helperId: string) => invoke<Agent>("sync_helper", { helperId }),
  /** After a merge conflict: asks the main agent to resolve it. */
  askMainToMerge: (helperId: string) => invoke<void>("ask_main_to_merge", { helperId }),
  cancelTurn: (agentId: string) => invoke<void>("cancel_turn", { agentId }),
  respondPermission: (agentId: string, requestId: string, optionId: string) =>
    invoke<void>("respond_permission", { agentId, requestId, optionId }),
  resumeAgent: (agentId: string, autoContinue: boolean) => invoke<void>("resume_agent", { agentId, autoContinue }),
  stopAgent: (agentId: string) => invoke<void>("stop_agent", { agentId }),
  /** "Don't auto-resume this one": the agent keeps waiting at its usage limit for you. */
  cancelLimitResume: (agentId: string) => invoke<Agent>("cancel_limit_resume", { agentId }),
  /**
   * With removeWorktree and no force, fails with "Unsaved work: …" when the worktree has
   * uncommitted changes or unmerged commits; retry with force to discard them.
   */
  deleteAgent: (agentId: string, removeWorktree: boolean, force?: boolean) =>
    invoke<void>("delete_agent", { agentId, removeWorktree, force: force ?? false }),
  renameAgent: (agentId: string, title: string) => invoke<void>("rename_agent", { agentId, title }),
  archiveAgent: (agentId: string, archived: boolean) => invoke<void>("archive_agent", { agentId, archived }),
  /** Re-points projects whose folder moved; `missing` are the ones it couldn't find. */
  refreshProjects: () => invoke<ProjectRefresh>("refresh_projects"),
  /** Moves a project to the folder you picked. Resolves to how many agents moved. */
  relocateProject: (from: string, to: string) => invoke<number>("relocate_project", { from, to }),
  markRead: (agentId: string) => invoke<void>("mark_read", { agentId }),
  /** Triage "Done": records acknowledgedAt and clears unread; new activity brings it back. */
  acknowledgeAgent: (agentId: string) => invoke<void>("acknowledge_agent", { agentId }),
  /** Composer choices remembered per provider identity, applied to new agents. */
  configDefaults: () => invoke<Record<string, Record<string, string>>>("config_defaults"),
  /**
   * Forgets remembered composer choices (one provider identity, or all). `clearAgents` also clears each
   * agent's own saved choices.
   */
  clearConfigDefaults: (key?: string, clearAgents?: boolean) =>
    invoke<Record<string, Record<string, string>>>("clear_config_defaults", { key, clearAgents }),
  /** Sets choices (model, effort, …) new agents of one provider identity start with; an empty value forgets one. Never permissions. */
  setConfigDefaults: (key: string, values: Record<string, string>) =>
    invoke<Record<string, Record<string, string>>>("set_config_defaults", { key, values }),
  setAgentConfig: (agentId: string, optionId: string, value: string) =>
    invoke<void>("set_agent_config", { agentId, optionId, value }),
  /**
   * The model (`same`, `sonnet`, `haiku`) and effort (`auto`, `low` … `max`) a Claude agent's helpers run on;
   * null follows the settings. A running agent's next helper gets it.
   */
  setAgentSubagents: (agentId: string, model: string | null, effort: string | null) =>
    invoke<Agent>("set_agent_subagents", { agentId, model, effort }),
  /** Hand the agent's work to another provider/account with an instruction. */
  handoffAgent: (
    agentId: string,
    provider: Provider,
    accountId: string,
    instruction: string,
    customAgentId?: string | null,
  ) =>
    invoke<Agent>("handoff_agent", {
      agentId,
      provider,
      accountId,
      instruction,
      customAgentId: customAgentId ?? null,
    }),
  /** Branch a new parallel agent on its own worktree from a checkpoint (or current state when null). */
  forkAgent: (agentId: string, checkpointId: string | null, req: ForkAgentRequest) =>
    invoke<Agent>("fork_agent", {
      agentId,
      checkpointId: checkpointId ?? null,
      req,
    }),
  /** Ask a quick read-only side question (`/btw`) against the agent's workspace without interrupting its turn. */
  askSideQuestion: (agentId: string, question: string) =>
    invoke<SideChatEntry>("ask_side_question", { agentId, question }),
  /** Move the agent (and its session) to another account of the same provider. */
  switchAccount: (agentId: string, accountId: string) => invoke<Agent>("switch_account", { agentId, accountId }),
  /**
   * Shows a native save dialog (Markdown or JSON) and writes the transcript; returns the saved path, or null if cancelled.
   * Served by kvistcode-server the browser downloads it instead: Markdown, or JSON with `format: "json"`.
   */
  exportAgent: (agentId: string, format?: "json") =>
    invoke<string | null>("export_agent", { agentId, format }),
  /** A plain-text diagnostics report for bug reports (secrets, emails and tokens removed; home shown as ~). */
  diagnostics: () => invoke<string>("diagnostics"),
  /** Writes the diagnostics report to the Downloads folder, reveals it and returns its path. */
  saveDiagnostics: () => invoke<string>("save_diagnostics"),
  /** Settings → Storage: worktree sizes, their build output, Kvistcode's own data and the disk. */
  storageReport: () => invoke<StorageReport>("storage_report"),
  /** Removes build folders from these agents' worktrees (every idle agent's when omitted). */
  cleanBuildFiles: (agentIds?: string[]) => invoke<CleanResult>("clean_build_files", { agentIds: agentIds ?? null }),
  /** Removes the temp files of every agent that isn't running. */
  clearTempFiles: () => invoke<CleanResult>("clear_temp_files"),
  /** Deletes a worktree folder no agent uses. Bytes freed. */
  removeLeftoverWorktree: (path: string) => invoke<number>("remove_leftover_worktree", { path }),
  /** Removes a queued prompt; returns its text and images (null if it already ran). */
  removeQueued: (agentId: string, queuedId: string) =>
    invoke<{ text: string; attachments: Attachment[] } | null>("remove_queued", { agentId, queuedId }),
  /** Unpauses the queue and runs its head if the agent is idle. */
  resumeQueue: (agentId: string) => invoke<void>("resume_queue", { agentId }),
  /** Sends again a message the stopped turn never read (its notice's Resend); false if it already was. */
  resendMessage: (agentId: string, itemId: string) => invoke<boolean>("resend_message", { agentId, itemId }),
  /** Removes every queued message; returns how many were removed. */
  clearQueue: (agentId: string) => invoke<number>("clear_queue", { agentId }),
  /** Interrupts the running turn and runs this queued prompt next. */
  /** Answer a question item; `answers: null` skips it (the agent is told you didn't answer). */
  answerQuestion: (agentId: string, requestId: string, answers: QuestionAnswers | null) =>
    invoke<void>("answer_question", { agentId, requestId, answers }),
  /** Into the running turn when the agent can take it; `interrupt` stops the turn and runs it next. */
  sendQueuedNow: (agentId: string, queuedId: string, interrupt = false) =>
    invoke<void>("send_queued_now", { agentId, queuedId, interrupt }),
  /** Tell the backend what the user is looking at (for smart-mute). */
  setFocus: (agentId: string | null) => invoke<void>("set_focus", { agentId }),
  /** Soft "the agent you're watching finished a long task" chime (backend applies sound settings). */
  chimeWatched: () => invoke<void>("chime_watched"),
  /** Quiet "everything finished" alert: an agent's last background work (a workflow) ended after its turn did. */
  backgroundFinished: (agentId: string, agents: number | null, detail: string | null = null) =>
    invoke<void>("background_finished", { agentId, agents, detail }),
  /** Window title for taskbars / WM bars / alt-tab. */
  setWindowTitle: (title: string) => invoke<void>("set_window_title", { title }),
  /** How many agents need you (the rail badge's number) for the tray's tooltip and menu. */
  setNeedsYouCount: (count: number) => invoke<void>("set_needs_you_count", { count }),

  // review / git
  getDiff: (agentId: string) => invoke<AgentDiff>("get_diff", { agentId }),

  // project board (Backlog cards)
  boardCards: (projectPath: string) => invoke<BoardCard[]>("board_cards", { projectPath }),
  addBoardCard: (projectPath: string, title: string, notes: string) =>
    invoke<BoardCard>("add_board_card", { projectPath, title, notes }),
  updateBoardCard: (id: string, title: string, notes: string) =>
    invoke<void>("update_board_card", { id, title, notes }),
  deleteBoardCard: (id: string) => invoke<void>("delete_board_card", { id }),

  // checkpoints (rewind)
  listCheckpoints: (agentId: string) => invoke<CheckpointList>("list_checkpoints", { agentId }),
  /** What restoring would change: files that differ between now and the checkpoint. */
  previewCheckpoint: (agentId: string, checkpointId: string) =>
    invoke<RestorePreview>("preview_checkpoint", { agentId, checkpointId }),
  /** Unified diff for a single turn (`checkpointId` to the next turn checkpoint, or current files). */
  turnDiff: (agentId: string, checkpointId: string) =>
    invoke<TurnDiff>("turn_diff", { agentId, checkpointId }),
  /** Saves the current state, then restores the checkpoint. Restoring `safetyId` undoes it. */
  restoreCheckpoint: (agentId: string, checkpointId: string) =>
    invoke<RestoreResult>("restore_checkpoint", { agentId, checkpointId }),
  commitAgent: (agentId: string, message: string, exclude?: string[]) =>
    invoke<CommitSummary>("commit_agent", { agentId, message, exclude }),
  /** New files a commit would add whose names look like secrets (.env, *.pem, ...). */
  secretLookingFiles: (agentId: string) => invoke<string[]>("secret_looking_files", { agentId }),
  mergeAgent: (agentId: string) => invoke<string>("merge_agent", { agentId }),
  /**
   * Reverse-applies a slice of the agent's diff patch: a file's whole section, or its header
   * (from `diff --git` to the first `@@`) plus one hunk. All or nothing.
   */
  revertPatch: (agentId: string, patch: string) => invoke<void>("revert_patch", { agentId, patch }),
  /** Undo of a revert: applies the same patch slice forward again. */
  applyPatch: (agentId: string, patch: string) => invoke<void>("apply_patch", { agentId, patch }),
  /** Commits anything uncommitted (message defaults to the title), then merges into the base branch. */
  shipAgent: (agentId: string, message: string, exclude?: string[]) =>
    invoke<ShipResult>("ship_agent", { agentId, message, exclude }),
  baseBranchStatus: (agentId: string) => invoke<BaseBranchStatus>("base_branch_status", { agentId }),
  /**
   * How far the base branch has moved on and whether the branch still merges cleanly (a dry run).
   * Call it when the diff or PR status refreshes while the window has focus, never on a timer.
   * null for agents without their own branch.
   */
  baseDrift: (agentId: string) => invoke<BaseDrift | null>("base_drift", { agentId }),
  /** Of `agentIds`, the worktree agents with uncommitted or unmerged work (git can't tell: counted in). */
  agentsWithUnmergedWork: (agentIds: string[]) => invoke<string[]>("agents_with_unmerged_work", { agentIds }),
  /** "Update branch": merges the latest base into the agent's branch. null: it has uncommitted work. */
  updateFromBase: (agentId: string) => invoke<string | null>("update_from_base", { agentId }),
  pushBaseBranch: (agentId: string) => invoke<BaseBranchStatus>("push_base_branch", { agentId }),
  /** `base` defaults to the branch the agent started from; `draft` opens it as a draft. */
  createPr: (agentId: string, title: string, body: string, base?: string, draft?: boolean) =>
    invoke<string>("create_pr", { agentId, title, body, base, draft }),
  /** Branches the agent's pull request could target (its own base first). */
  prBaseBranches: (agentId: string) => invoke<string[]>("pr_base_branches", { agentId }),
  /** Merges the agent's pull request on GitHub. `sha` is the head commit that was reviewed: if the branch has moved, nothing is merged. Resolves to a one-line summary. */
  prMerge: (agentId: string, method: MergeMethod, sha: string) => invoke<string>("pr_merge", { agentId, method, sha }),
  /** Takes the agent's draft pull request out of draft. */
  prMarkReady: (agentId: string) => invoke<void>("pr_mark_ready", { agentId }),
  /** Open issues of the project's GitHub repository. `search` (GitHub syntax) matters when the list was cut short. */
  githubIssues: (path: string, search?: string) => invoke<IssueList>("github_issues", { path, search }),
  /** The agent title and prompt for starting an agent on one issue (the issue is fenced as untrusted data). */
  githubIssueStart: (path: string, number: number) => invoke<IssueStart>("github_issue_start", { path, number }),
  // GitHub
  githubStatus: () => invoke<GithubStatus>("github_status"),
  /** Starts `gh auth login` in a terminal (git is connected to the sign-in when it succeeds). */
  githubLogin: () => invoke<{ terminalId: string; reused: boolean; command: string }>("github_login"),
  /** `gh auth setup-git`: lets git push over HTTPS with the GitHub sign-in. */
  githubSetupGit: () => invoke<GithubStatus>("github_setup_git"),
  githubRepoInfo: (path: string) => invoke<RepoInfo>("github_repo_info", { path }),
  /** Makes the project a git repo if needed, creates the GitHub repository and pushes to it. */
  githubPublish: (agentId: string, name: string, isPrivate: boolean, description: string) =>
    invoke<PublishResult>("github_publish", { agentId, name, private: isPrivate, description }),
  /** Pushes the agent's current branch (never forced). Resolves to a one-line summary. */
  pushAgentBranch: (agentId: string) => invoke<string>("push_agent_branch", { agentId }),
  /** PR + CI status of the agent's branch (cached; never rejects for gh/auth/network problems). */
  prStatus: (agentId: string, force = false) => invoke<PrStatus>("pr_status", { agentId, force }),
  /** Editable "Fix CI" prompt: failing checks plus trimmed failing-job logs. Rejects when nothing is failing. */
  prFixCiPrompt: (agentId: string) => invoke<PrPrompt>("pr_fix_ci_prompt", { agentId }),
  /**
   * Editable prompt with the PR's review feedback. Rejects when there's nothing to address.
   * Comments from people outside the project are left out (and counted in `omitted`) unless `includeOutside`.
   */
  prReviewPrompt: (agentId: string, includeOutside = false) =>
    invoke<PrPrompt>("pr_review_prompt", { agentId, includeOutside }),
  discardWorktree: (agentId: string) => invoke<void>("discard_worktree", { agentId }),

  // accounts
  createAccount: (req: CreateAccountRequest) => invoke<Account>("create_account", { req }),
  /** Replaces an API-key account's key (running agents keep the old key until they restart). */
  updateAccountKey: (accountId: string, apiKey: string) => invoke<Account>("update_account_key", { accountId, apiKey }),
  updateAccount: (accountId: string, name: string, color: string) =>
    invoke<Account>("update_account", { accountId, name, color }),
  deleteAccount: (accountId: string) => invoke<void>("delete_account", { accountId }),
  checkAccount: (accountId: string) => invoke<Account>("check_account", { accountId }),
  /**
   * Starts the provider's own login flow in a PTY; returns a terminal id. Served by
   * kvistcode-server, a sign-in for the page to walk through instead (`browser`; ./server/signin.ts).
   */
  loginAccount: (accountId: string) =>
    invoke<{ terminalId: string; reused: boolean; command: string; browser?: boolean }>("login_account", {
      accountId,
    }),

  // local model servers
  /** Probes the default Ollama and LM Studio addresses. */
  detectLocalServers: () => invoke<LocalProbe[]>("detect_local_servers"),
  /** Probes one server address (`apiKey` is its optional bearer token). */
  probeLocalServer: (kind: LocalKind, baseUrl: string, apiKey?: string | null) =>
    invoke<LocalProbe>("probe_local_server", { kind, baseUrl, apiKey: apiKey ?? null }),
  /** Live model list of an existing local account's server. */
  probeLocalAccount: (accountId: string) => invoke<LocalProbe>("probe_local_account", { accountId }),
  /** Downloads a model into Ollama; resolves when done, rejects on failure or cancel. */
  pullLocalModel: (baseUrl: string, model: string, pullId: string, onProgress: (p: PullProgress) => void) => {
    // A Channel is Tauri IPC; served by kvistcode-server, progress comes over the event stream.
    if (host === "server")
      return serverInvokeWithChannel<void, PullProgress>(
        "pull_local_model",
        { baseUrl, model, pullId },
        "onProgress",
        onProgress,
      );
    const channel = new Channel<PullProgress>();
    channel.onmessage = onProgress;
    return invoke<void>("pull_local_model", { baseUrl, model, pullId, onProgress: channel });
  },
  cancelLocalPull: (pullId: string) => invoke<void>("cancel_local_pull", { pullId }),
  /** RAM, GPU and free disk space on this computer. */
  localHardware: () => invoke<Hardware>("local_hardware"),
  /** Version, loaded models, and problems with fixes, for a local account's server. */
  localHealth: (accountId: string) => invoke<LocalHealth>("local_health_account", { accountId }),
  /** Generates a few tokens to measure speed. */
  localSpeedTest: (accountId: string, model: string) => invoke<SpeedResult>("local_speed_test", { accountId, model }),
  /** Frees a loaded model's memory. */
  localUnloadModel: (accountId: string, model: string) => invoke<void>("local_unload_model", { accountId, model }),
  /** Deletes an Ollama model from disk. */
  localDeleteModel: (accountId: string, model: string) => invoke<void>("local_delete_model", { accountId, model }),
  getLocalPrefs: () => invoke<LocalPrefs>("get_local_prefs"),
  setLocalPrefs: (prefs: LocalPrefs) => invoke<void>("set_local_prefs", { prefs }),

  // providers
  detectProviders: () => invoke<ProviderInfo[]>("detect_providers"),
  /** Runs the install command in a PTY; returns a terminal id. */
  installProvider: (provider: Provider) => invoke<string>("install_provider", { provider }),
  /** Checks the npm registry for newer agent tools now; returns the refreshed providers. */
  checkToolUpdates: () => invoke<ProviderInfo[]>("check_tool_updates"),
  /** Installs the newest release (or, with `rollback`, the tested version) in a PTY; returns a terminal id. */
  updateTool: (provider: Provider, rollback?: boolean) => invoke<string>("update_tool", { provider, rollback }),
  /** Installs every missing CLI/adapter (private Node.js if needed); returns a terminal id. */
  installMissing: () => invoke<string>("install_missing"),
  /** Installs just the chosen providers one after the other (Node.js set up once); returns a terminal id. */
  installProviders: (providers: Provider[]) => invoke<string>("install_providers", { providers }),

  // companion software (git, ripgrep…)
  /** The fixed list of tools agents commonly need, with which are installed. Works offline. */
  listCompanions: () => invoke<CompanionInfo[]>("list_companions"),
  /**
   * Runs one listed tool's install with the computer's package manager in a PTY; returns a terminal id.
   * `command` is the one the confirm window showed: nothing runs if the install would now be a different one.
   */
  installCompanion: (id: string, command: string) => invoke<string>("install_companion", { id, command }),

  // terminals (login / install)
  terminalWrite: (terminalId: string, data: string) => invoke<void>("terminal_write", { terminalId, data }),
  terminalResize: (terminalId: string, cols: number, rows: number) =>
    invoke<void>("terminal_resize", { terminalId, cols, rows }),
  terminalKill: (terminalId: string) => invoke<void>("terminal_kill", { terminalId }),
  // workspace panel: a shell (or a detected project script) in the agent's own folder
  workspaceTerminalOpen: (agentId: string, scriptId?: string) =>
    invoke<string>("workspace_terminal_open", { agentId, scriptId: scriptId ?? null }),
  workspaceScripts: (agentId: string) => invoke<ProjectScript[]>("workspace_scripts", { agentId }),
  /** "Open in terminal": the agent's session in its provider's CLI, as the agent's account. Returns the terminal id. */
  agentResumeTerminal: (agentId: string) => invoke<string>("agent_resume_terminal", { agentId }),
  /** Claude Code / Codex sessions started in a terminal in this project (read from ~/.claude, ~/.codex). */
  listExternalSessions: (provider: Provider, projectPath: string) =>
    invoke<ExternalSession[]>("list_external_sessions", { provider, projectPath }),
  /** Starts an agent that continues one of them. */
  importExternalSession: (req: ImportExternalRequest) => invoke<Agent>("import_external_session", { req }),
  /** Subset of `ports` accepting TCP connections on loopback (Preview tab). */
  probePorts: (ports: number[]) => invoke<number[]>("probe_ports", { ports }),
  /** Like probePorts, but says which loopback families (127.0.0.1 / [::1]) accept on each live port. */
  probeLoopback: (ports: number[]) => invoke<PortFamilies[]>("probe_loopback", { ports }),
  /**
   * Starts (or reuses) the agent's local Preview proxy in front of a loopback dev server. The proxy adds
   * the page tools (screenshots, console, element picker); `url` is what the iframe loads.
   */
  previewProxyStart: (agentId: string, target: string) =>
    invoke<PreviewProxyInfo>("preview_proxy_start", { agentId, target }),
  /** Stops the agent's Preview proxy; with `token`, only if it is still that session. */
  previewProxyStop: (agentId: string, token?: string) =>
    invoke<void>("preview_proxy_stop", { agentId, token: token ?? null }),

  // settings & attention
  /** Apply the "Save tokens" preset (shorter conversations, concise replies, medium effort). */
  applyTokenSaver: () => invoke<Settings>("apply_token_saver"),
  /** What tidying shell output has saved so far (characters before and after). */
  outputFilterStats: () => invoke<OutputFilterStats>("output_filter_stats"),
  /**
   * Saves the settings. `baseRev` is the revision the copy was made from: the backend keeps
   * anything changed since that the copy didn't change itself.
   */
  updateSettings: (settings: Settings, baseRev?: number) =>
    invoke<SavedSettings>("update_settings", { settings, baseRev: baseRev ?? null }),
  /** Today's spend (since local midnight) against the daily budget limits. */
  budgetStatus: () => invoke<BudgetStatus>("budget_status"),
  /** Spend per day from the usage ledger for the last `days` days (today is 1); omit or 0 for all of it. */
  usageHistory: (days?: number) => invoke<UsageRow[]>("usage_history", { days: days ?? null }),
  /**
   * Answers an agent held at a spending limit (raise the limit that was hit, continue one turn, or stop).
   * Returns the settings, since a raised project or daily limit is stored there.
   */
  budgetResolve: (agentId: string, choice: BudgetChoice) => invoke<Settings>("budget_resolve", { agentId, choice }),
  setInterfaceZoom: (percent: number) => invoke<void>("set_interface_zoom", { percent }),
  /** Where a cold start asked to go (`kvistcode --new-agent`), once; null when nothing is pending. */
  takePendingNavigation: () => invoke<NavigateTarget | null>("take_pending_navigation"),
  /** Whether a cold start asked for the voice assistant (`kvistcode --voice-assistant`), once. */
  takePendingVoiceAssistant: () => invoke<boolean>("take_pending_voice_assistant"),
  previewSound: (reason: AttentionReason) => invoke<void>("preview_sound", { reason }),
  /** Shows a test notification; also sends a phone push to `ntfyUrl` (or the saved one) when set. */
  testNotification: (ntfyUrl?: string | null) => invoke<void>("test_notification", { ntfyUrl: ntfyUrl ?? null }),
  /** Posts a test message to a Slack, Discord or webhook target: `url` (not saved yet) or the saved `targetId`. */
  testAlertTarget: (kind: AlertKind, opts: { url?: string | null; targetId?: string | null }) =>
    invoke<void>("test_alert_target", { kind, url: opts.url ?? null, targetId: opts.targetId ?? null }),
  openPath: (path: string) => invoke<void>("open_path", { path }),

  // schedules
  listSchedules: () => invoke<Schedule[]>("list_schedules"),
  /** Validates and saves; returns the saved schedule (with id). */
  saveSchedule: (schedule: Schedule) => invoke<Schedule>("save_schedule", { schedule }),
  deleteSchedule: (scheduleId: string) => invoke<void>("delete_schedule", { scheduleId }),
  runSchedule: (scheduleId: string) => invoke<Agent>("run_schedule", { scheduleId }),

  // inbound event triggers
  listTriggers: () => invoke<TriggersView>("list_triggers"),
  /** Validates and saves; returns the saved trigger (with id and webhook token). */
  saveTrigger: (trigger: Trigger) => invoke<Trigger>("save_trigger", { trigger }),
  deleteTrigger: (triggerId: string) => invoke<void>("delete_trigger", { triggerId }),
  /** Starts an agent now with a made-up event. */
  testTrigger: (triggerId: string) => invoke<Agent>("test_trigger", { triggerId }),
  /** Turns the loopback webhook listener on or off (and picks its port). */
  setTriggerWebhook: (enabled: boolean, port: number | null) =>
    invoke<TriggerWebhookStatus>("set_trigger_webhook", { enabled, port }),
  /** The URL and secret to paste into the sending service. */
  triggerWebhookInfo: (triggerId: string) => invoke<TriggerWebhookInfo>("trigger_webhook_info", { triggerId }),
  /** New URL token and secret; the old ones stop working. */
  regenerateTriggerWebhook: (triggerId: string) => invoke<Trigger>("regenerate_trigger_webhook", { triggerId }),

  // custom agents
  /** Spawns the agent and runs the ACP handshake; resolves to e.g. "Gemini CLI 0.52.0 (ACP v1)". */
  testCustomAgent: (agent: CustomAgent) => invoke<string>("test_custom_agent", { agent }),
  /** The agents in the official ACP Registry, fetched now (rejects with a short reason when offline). */
  acpRegistryList: () => invoke<RegistryAgent[]>("acp_registry_list"),
  /** Sets up one registry agent (Node.js or a checksum-verified download); resolves to the agent to save. */
  acpRegistryPrepare: (id: string, version: string) => invoke<CustomAgent>("acp_registry_prepare", { id, version }),
  /** Starts the MCP server and lists its tools; resolves to e.g. "filesystem 1.2.0 · 12 tools". */
  testMcpServer: (server: McpServer) => invoke<string>("test_mcp_server", { server }),
  /** Git repositories under the home folder, newest first. */
  discoverProjects: () => invoke<string[]>("discover_projects"),
  /** True when the folder is inside a git work tree with at least one commit (~ is expanded). */
  isGitRepo: (path: string) => invoke<boolean>("is_git_repo", { path }),
  /** The branches a new worktree agent in `path` can start from; null when it isn't a git repository. */
  projectBranches: (path: string) => invoke<StartPoints | null>("project_branches", { path }),

  // worktree hooks
  /** Effective worktree hooks (user Settings + detected repo config) for a project. */
  getWorktreeHooks: (projectPath: string) => invoke<ResolvedWorktreeHooks>("get_worktree_hooks", { projectPath }),
  /** Trusts a repo's worktree script hash for a project, or revokes trust when null. */
  setWorktreeHooksTrust: (projectPath: string, scriptHash: string | null) =>
    invoke<ResolvedWorktreeHooks>("set_worktree_hooks_trust", { projectPath, scriptHash }),
  /** Approves repo-defined worktree commands for a waiting agent and starts setup. */
  approveWorktreeHooks: (agentId: string, trustAlways: boolean) =>
    invoke<Agent>("approve_worktree_hooks", { agentId, trustAlways }),
  /** Retries a failed worktree setup command. */
  retryWorktreeSetup: (agentId: string) => invoke<Agent>("retry_worktree_setup", { agentId }),
  /** Skips worktree setup commands and lets the agent start. */
  skipWorktreeHooks: (agentId: string) => invoke<Agent>("skip_worktree_hooks", { agentId }),

  // editors & lightweight workspace files
  detectEditors: () => invoke<EditorInfo[]>("detect_editors"),
  /** Detects available OS/container sandbox runtimes (Bubblewrap on Linux, Docker cross-platform). */
  detectSandboxBackends: () => invoke<SandboxCapabilities>("detect_sandbox_backends"),
  openInEditor: (path: string, opts?: { editorId?: string | null; line?: number | null; column?: number | null }) =>
    invoke<EditorInfo>("open_in_editor", {
      editorId: opts?.editorId ?? null,
      path,
      line: opts?.line ?? null,
      column: opts?.column ?? null,
    }),
  listWorkspaceFiles: (agentId: string) => invoke<string[]>("list_workspace_files", { agentId }),
  readWorkspaceFile: (agentId: string, path: string) => invoke<WorkspaceFile>("read_workspace_file", { agentId, path }),
  saveWorkspaceFile: (agentId: string, path: string, content: string, expectedStamp?: string | null) =>
    invoke<WorkspaceFileSave>("save_workspace_file", {
      agentId,
      path,
      content,
      expectedStamp: expectedStamp ?? null,
    }),

  // automatic cross-provider review
  /** Sets or clears a per-agent auto-review override. */
  setAgentAutoReview: (agentId: string, config: AutoReviewConfig | null) =>
    invoke<Agent>("set_agent_auto_review", { agentId, config }),
  /** Manually triggers (or re-runs) a cross-provider review for an agent. */
  runAutoReview: (agentId: string) => invoke<Agent>("run_auto_review", { agentId }),
  /** Dismisses one finding from an agent's auto-review state. */
  dismissAutoReviewFinding: (agentId: string, findingId: string) =>
    invoke<Agent>("dismiss_auto_review_finding", { agentId, findingId }),
  /** Sends chosen auto-review findings (or all when empty) back to the agent to fix. */
  sendAutoReviewFindings: (agentId: string, findingIds: string[]) =>
    invoke<Agent>("send_auto_review_findings", { agentId, findingIds }),

  // remote control / share links
  remoteStatus: () => invoke<RemoteStatus>("remote_status"),
  remoteRotateToken: () => invoke<RemoteStatus>("remote_rotate_token"),
  remoteRevokeDevice: (id: string) => invoke<RemoteStatus>("remote_revoke_device", { id }),
  remoteRenameDevice: (id: string, name: string) => invoke<RemoteStatus>("remote_rename_device", { id, name }),
  /** Full or phone access. A browser can't change its own. */
  remoteSetDeviceLevel: (id: string, level: DeviceLevel) =>
    invoke<RemoteStatus>("remote_set_device_level", { id, level }),
  /** `hours`: 1, 24 or 168 (7 days). */
  createShareLink: (agentId: string, hours?: number) => invoke<ShareLink>("create_share_link", { agentId, hours }),
  revokeShareLink: (id: string) => invoke<void>("revoke_share_link", { id }),

  // local MCP server
  localMcpStatus: () => invoke<LocalMcpStatus>("local_mcp_status"),
  localMcpRotateToken: () => invoke<LocalMcpStatus>("local_mcp_rotate_token"),

  // updates
  checkForUpdate: () => invoke<UpdateInfo | null>("check_for_update"),
  /** Downloads, installs and restarts the app; progress via update_progress events. */
  installUpdate: () => invoke<void>("install_update"),

  // voice dictation (local speech-to-text; audio never leaves the device)
  voiceStatus: () => invoke<VoiceStatus>("voice_status"),
  voiceListDevices: () => invoke<VoiceInputDevice[]>("voice_list_devices"),
  /** Downloads a model (SHA-256 verified); progress via voice-download events. Resolves when done. */
  voiceDownloadModel: (id: string) => invoke<void>("voice_download_model", { id }),
  voiceCancelDownload: () => invoke<void>("voice_cancel_download"),
  voiceDeleteModel: (id: string) => invoke<void>("voice_delete_model", { id }),
  /** Opens the microphone; level meter via voice-level events. */
  voiceStart: () => invoke<void>("voice_start"),
  /** Stops recording and transcribes. */
  voiceStop: () => invoke<VoiceTranscript>("voice_stop"),
  voiceCancel: () => invoke<void>("voice_cancel"),

  // voice assistant (OpenAI Realtime or GPT-Live; audio is sent to OpenAI; the key never leaves the backend)
  /** `request`: what the user asked in the same breath as the wake phrase; the assistant answers it first. */
  vaStart: (request?: string | null) => invoke<void>("va_start", { request: request ?? null }),
  vaStop: () => invoke<void>("va_stop"),
  vaSetMuted: (muted: boolean) => invoke<void>("va_set_muted", { muted }),
  vaSetScreen: (screen: ScreenContext) => invoke<void>("va_set_screen", { screen }),
  vaConfirm: (id: string, accept: boolean) => invoke<void>("va_confirm", { id, accept }),
  /** Something typed, answered like speech. False: no session is running (start one with it). */
  vaSay: (text: string) => invoke<boolean>("va_say", { text }),
  /** Go on past the maximum session length. */
  vaExtend: () => invoke<void>("va_extend"),
  /** Takes back an action that says it `canUndo`; rejects with the reason when it is too late. */
  vaUndo: (id: string) => invoke<VaAction>("va_undo", { id }),
  /** The conversation so far, oldest first (kept only while Kvistcode runs). */
  vaLog: () => invoke<VaLogEntry[]>("va_log"),
  /** What a window needs to show the running session, as the events it would have had; empty without one. */
  vaSnapshot: () => invoke<VaEvent[]>("va_snapshot"),
  vaActive: () => invoke<boolean>("va_active"),
  vaUsage: () => invoke<VoiceAssistantUsage>("va_usage"),
  /** The voices a model can speak with. */
  vaVoices: (model: string) => invoke<string[]>("va_voices", { model }),
  /** What the wake phrase listener is doing; changes arrive as va-wake-status events. */
  vaWakeStatus: () => invoke<WakeStatus>("va_wake_status"),
};

export type KvistcodeApi = typeof tauriApi;

type AnyAsyncFn = (...args: unknown[]) => Promise<unknown>;

let mockModule: Promise<typeof import("./mock")> | null = null;
const loadMock = (): Promise<typeof import("./mock")> =>
  MOCK_ENABLED
    ? (mockModule ??= import("./mock"))
    : Promise.reject(new Error("Kvistcode's core isn't available here. Open the Kvistcode desktop app."));

/** Same surface as `tauriApi`, each call forwarded to the lazily loaded mock backend. */
function createMockProxy(): KvistcodeApi {
  const out: Record<string, AnyAsyncFn> = {};
  for (const key of Object.keys(tauriApi) as (keyof KvistcodeApi)[]) {
    out[key] = (...args: unknown[]) => loadMock().then((m) => (m.mockApi[key] as unknown as AnyAsyncFn)(...args));
  }
  return out as unknown as KvistcodeApi;
}

export interface PreviewProxyInfo {
  url: string;
  token: string;
  /** Browser mock: no proxy runs, the page loads directly (page tools only work if the page includes the agent). */
  simulated?: boolean;
}

export interface PortFamilies {
  port: number;
  v4: boolean;
  v6: boolean;
}

export const api: KvistcodeApi = host === "mock" ? createMockProxy() : tauriApi;

export function onKvistcodeEvent(cb: (e: KvistcodeEvent) => void): Promise<UnlistenFn> {
  // The core batches events: a payload is an array per dispatcher cycle (a single object is accepted too).
  const deliver = (payload: KvistcodeEvent | KvistcodeEvent[]) => {
    if (Array.isArray(payload)) for (const e of payload) cb(e);
    else cb(payload);
  };
  if (host === "server") {
    try {
      return Promise.resolve(serverEvents((e) => deliver(e as KvistcodeEvent)));
    } catch (e) {
      return Promise.reject(e);
    }
  }
  if (host === "mock") return loadMock().then((m) => m.subscribeMock(deliver));
  return tauriListen<KvistcodeEvent | KvistcodeEvent[]>(EVENT_CHANNEL, (e) => deliver(e.payload));
}

/** Voice events: microphone level while recording, model download progress, the length limit. */
export function onVoiceLevel(cb: (e: { level: number; elapsedMs: number }) => void): Promise<UnlistenFn> {
  if (!isTauri()) return Promise.resolve(onVoiceBus("voice-level", cb));
  return listen<{ level: number; elapsedMs: number }>("voice-level", (e) => cb(e.payload));
}

export function onVaEvent(cb: (e: VaEvent) => void): Promise<UnlistenFn> {
  if (!isTauri()) return Promise.resolve(onVoiceBus("va-event", cb));
  return listen<VaEvent>("va-event", (e) => cb(e.payload));
}

/** The system-wide voice assistant hotkey was pressed (the shell asks the window to start or stop it). */
export function onVaHotkey(cb: () => void): Promise<UnlistenFn> {
  if (!isTauri()) return Promise.resolve(onVoiceBus("va-hotkey", cb));
  return listen("va-hotkey", () => cb());
}

/** The wake phrase was heard and no session was running: start one, with what was said after it. */
export function onVaWake(cb: (e: { request: string | null }) => void): Promise<UnlistenFn> {
  if (!isTauri()) return Promise.resolve(onVoiceBus("va-wake", cb));
  return listen<{ request: string | null }>("va-wake", (e) => cb(e.payload));
}

/** The wake phrase listener started, stopped or changed what it is doing. */
export function onVaWakeStatus(cb: (e: WakeStatus) => void): Promise<UnlistenFn> {
  if (!isTauri()) return Promise.resolve(onVoiceBus("va-wake-status", cb));
  return listen<WakeStatus>("va-wake-status", (e) => cb(e.payload));
}

/** A shortcut was saved but can't work as a global one here (Wayland); the text says what to do. */
export function onHotkeyWarning(cb: (message: string) => void): Promise<UnlistenFn> {
  if (!isTauri()) return Promise.resolve(onVoiceBus("hotkey-warning", cb));
  return listen<string>("hotkey-warning", (e) => cb(e.payload));
}

export function onVoiceLimit(cb: () => void): Promise<UnlistenFn> {
  if (!isTauri()) return Promise.resolve(onVoiceBus("voice-limit", cb));
  return listen("voice-limit", () => cb());
}

/** The microphone failed mid-dictation (unplugged): the recording is over; the text says why. */
export function onVoiceError(cb: (message: string) => void): Promise<UnlistenFn> {
  if (!isTauri()) return Promise.resolve(onVoiceBus("voice-error", cb));
  return listen<string>("voice-error", (e) => cb(e.payload));
}

export function onVoiceDownload(cb: (e: VoiceDownloadEvent) => void): Promise<UnlistenFn> {
  if (!isTauri()) return Promise.resolve(onVoiceBus("voice-download", cb));
  return listen<VoiceDownloadEvent>("voice-download", (e) => cb(e.payload));
}
