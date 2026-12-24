/**
 * In-memory implementation of the remote API for development and screenshots.
 * Same request/stream contract as the Rust server, including errors and the
 * owner/viewer split, so the real code paths are exercised.
 */
import { ApiError, type Backend, type HttpMethod, type RequestOptions, type StreamHandlers } from "@/lib/api";
import type { Agent, Attachment, PrSnapshot, AttentionReason, CreateAgentRequest, QuestionAnswers, RemoteEvent, ResponseStyle, SearchGroup, SearchHit, SearchResults, Session, TimelineItem } from "@/lib/types";
import { CHECKOUT_PNG, ORDERS_PNG } from "./images";
import { mockDiff } from "./diff";
import { mockFolders } from "./folders";
import { mockPr } from "./pr";
import { buildExtras } from "./scenarios";
import { streamChunk, stressAgent, stressTimeline } from "./stress";
import { accounts, accountsWithUsage, budgetStatus, buildAgents, buildTimelines, customAgents, nextSeq, projectLayout, projectLayoutAfter, projects, providerConfig, STREAM_SCRIPT, templates, usageHistory } from "./data";

export interface Scenario {
  scope: "owner" | "viewer";
  latency: number;
  /** Hang every state/items request (to show loading skeletons). */
  hang: boolean;
  empty: boolean;
  fail: Set<string>;
  stream: boolean;
  toast: AttentionReason | null;
  pair: "plain" | "revoked" | null;
  /** Stress test: items in agent s1's timeline (0 = off) and deltas per second. */
  stressItems: number;
  stressRate: number;
  /** `&wf=<seconds>`: agent a5 (idle) has a Workflow running behind its finished turn for this long (0 = none). */
  workflowSecs: number;
  /** Optional extra agents for newer features (see ./scenarios). */
  extras: Set<string>;
  /** `&old=1`: a computer from before sections and usage reached the phone (no layout, no usage, no /api/usage). */
  old: boolean;
  /** `&relayout=<seconds>`: the sections are renamed and reordered on the computer after this long (0 = never). */
  relayoutSecs: number;
  /** `&server=1`: act as the headless `kvistcode-server` (wide layout, its wording). */
  server: boolean;
  /** `&update=1` (with `&server=1`): a newer server version is out. */
  update?: boolean;
  /** `&full=1` (with `&server=1`): this browser was paired with full access (it can sign other devices out). */
  full?: boolean;
  /** `&live=1`: agent a5 works through an endless turn shaped like a real one (runs of commands, thoughts, short messages). */
  live?: boolean;
}

export function scenarioFromParams(p: URLSearchParams): Scenario {
  const toast = p.get("toast");
  const pair = p.get("pair");
  return {
    scope: p.get("scope") === "viewer" ? "viewer" : "owner",
    latency: Number(p.get("latency") ?? 160) || 0,
    hang: p.get("hang") === "1",
    empty: p.get("empty") === "1",
    fail: new Set((p.get("fail") ?? "").split(",").filter(Boolean)),
    stream: p.get("stream") !== "0",
    toast: toast === "permission" || toast === "done" || toast === "error" ? toast : null,
    pair: pair === "revoked" ? "revoked" : pair ? "plain" : null,
    stressItems: p.get("stress") === "1" ? Math.max(10, Number(p.get("items") ?? 3000) || 3000) : 0,
    stressRate: Math.max(1, Number(p.get("rate") ?? 60) || 60),
    workflowSecs: Math.max(0, Number(p.get("wf") ?? 0) || 0),
    extras: new Set(["quick", "plan", "group", "md", "dock", "hold", "pics"].filter((k) => p.get(k) === "1")),
    old: p.get("old") === "1",
    relayoutSecs: Math.max(0, Number(p.get("relayout") ?? 0) || 0),
    server: p.get("server") === "1",
    update: p.get("update") === "1",
    full: p.get("full") === "1",
    live: p.get("live") === "1",
  };
}

type Listener = (e: RemoteEvent) => void;

const VIEWER_AGENT = "a3";

/** The desktop commands the mock serves over `/api/invoke`, all at the phone level (the desktop app serves only these). */
const MOCK_COMMANDS = [
  "pr_status",
  "pr_fix_ci_prompt",
  "pr_review_prompt",
  "pr_mark_ready",
  "pr_merge",
  "create_pr",
  "push_agent_branch",
  "push_base_branch",
  "rename_agent",
  "create_share_link",
  "revoke_share_link",
  "cancel_limit_resume",
  "dismiss_auto_review_finding",
  "send_auto_review_findings",
  "remote_status",
];

/** The headless server's full-access commands the phone uses (`&server=1`). */
const MOCK_FULL_COMMANDS = ["remote_revoke_device"];

const MOCK_QR = mockQr();

/** A QR-looking picture for the mock's pairing link (not a real code). */
function mockQr(): string {
  const n = 25;
  const cells: string[] = [];
  for (let y = 0; y < n; y++)
    for (let x = 0; x < n; x++) {
      // The three corner squares, then a fixed scatter.
      const fx = x < 7 ? x : x - (n - 7);
      const fy = y < 7 ? y : y - (n - 7);
      const corner = (x < 7 || x >= n - 7) && (y < 7 || y >= n - 7) && !(x >= n - 7 && y >= n - 7);
      const dark = corner ? fx === 0 || fy === 0 || fx === 6 || fy === 6 || (fx >= 2 && fx <= 4 && fy >= 2 && fy <= 4) : (x * 7 + y * 13 + x * y) % 3 === 0;
      if (dark) cells.push(`M${x + 2} ${y + 2}h1v1h-1z`);
    }
  return `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${n + 4} ${n + 4}"><rect width="100%" height="100%" fill="#fff"/><path fill="#0B0D10" d="${cells.join("")}"/></svg>`;
}

/** Exactly the agent fields the real server keeps behind a share link (remote.rs VIEWER_FIELDS). */
const VIEWER_FIELDS = new Set([
  "id", "title", "provider", "customAgentId", "status", "running", "worktree", "createdAt", "updatedAt",
  "lastActivityAt", "costUsd", "tokensUsed", "contextUsed", "contextSize", "archived", "lastMessage",
  "pendingPermissions", "rateLimited", "limitResetsAt",
]);

function trimForViewer(agent: Agent): Agent {
  const copy: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(structuredClone(agent))) if (VIEWER_FIELDS.has(k)) copy[k] = v;
  return copy as unknown as Agent;
}

/** Pictures by the file name an item carries instead of the bytes (`pictures=files`, like the server). */
const storedPictures = new Map<string, Attachment>();

function picturesAsFiles(item: TimelineItem): TimelineItem {
  const store = (a: Attachment): Attachment => {
    if (!a.data) return a;
    const name = `${a.data.length.toString(16)}-${a.name}`;
    storedPictures.set(name, a);
    return { name: a.name, mimeType: a.mimeType, path: name } as Attachment;
  };
  if (item.kind === "user_message" && item.attachments) return { ...item, attachments: item.attachments.map(store) };
  if ((item.kind === "agent_message" || item.kind === "tool_call") && item.images) return { ...item, images: item.images.map(store) };
  return item;
}

/** Viewer's version of an item (remote/view.rs project_item); null = hidden from viewers. */
function projectItem(item: TimelineItem): TimelineItem | null {
  const i = structuredClone(item);
  switch (i.kind) {
    case "user_message":
      return { ...i, attachments: [] };
    case "agent_message":
      // Viewers get the words, not pictures; a reply that is only a picture is hidden (remote/view.rs).
      return i.text === "" && i.images?.length ? null : { ...i, images: [] };
    case "tool_call":
      return { ...i, locations: [], diffs: [], output: "", command: null, images: [], subagent: undefined };
    case "turn_summary":
      return { ...i, files: [] };
    default:
      return i.kind === "question" ? i : null; // thought, permission, plan, notice
  }
}

export class MockBackend implements Backend {
  readonly kind = "mock" as const;
  private readonly s: Scenario;
  private agents = new Map<string, Agent>();
  private items = new Map<string, TimelineItem[]>();
  private listeners = new Set<Listener>();
  private streamStep = 0;
  /** `&fail=secretscheck`: the first secret-files look-ahead already failed. */
  private secretCheckFailed = false;
  private streamItemId: string | null = null;
  private createSeq = 0;
  private readonly createdAt = Date.now();
  private responseStyle: ResponseStyle = "concise";
  private dailyCap: number | null = 15;
  /** PR state changed from the phone (marked ready, merged), over what `mockPr` says. */
  private prState = new Map<string, "open" | "merged">();
  /** The headless server's updater (`&server=1`; `&update=1` has one waiting). */
  private upd = { current: "0.9.0", latest: null as string | null, checkedAt: null as number | null, since: 0, phase: "idle" as "idle" | "checking" | "installing" };
  private layout = projectLayout;
  /** Paired devices (`remote_status`); `me` is this browser. */
  private devices = [
    { id: "me", name: "iPhone", createdAt: Date.now() - 40 * 86_400_000, lastSeen: Date.now(), level: "phone" as "phone" | "full" },
    { id: "d2", name: "Work laptop · Firefox", createdAt: Date.now() - 12 * 86_400_000, lastSeen: Date.now() - 3 * 3_600_000, level: "full" as "phone" | "full" },
    { id: "d3", name: "iPad", createdAt: Date.now() - 90 * 86_400_000, lastSeen: Date.now() - 9 * 86_400_000, level: "phone" as "phone" | "full" },
  ];

  constructor(scenario: Scenario) {
    this.s = scenario;
    if (scenario.update) {
      this.upd.latest = "0.9.1";
      this.upd.checkedAt = Date.now();
    }
    const now = Date.now();
    if (!scenario.empty) {
      for (const a of buildAgents(now)) this.agents.set(a.id, a);
      for (const [id, list] of Object.entries(buildTimelines(now))) this.items.set(id, list);
      if (scenario.extras.size) {
        const extra = buildExtras(now, scenario.extras);
        for (const a of extra.agents) this.agents.set(a.id, a);
        for (const [id, list] of Object.entries(extra.timelines)) this.items.set(id, list);
      }
    }
    const a3 = this.items.get("a3");
    this.streamItemId = a3?.[a3.length - 1]?.id ?? null;
    if (scenario.stream && !scenario.empty) setInterval(() => this.tick(), 140);
    if (scenario.stressItems) this.startStress(scenario.stressItems, scenario.stressRate);
    if (scenario.live && !scenario.empty) this.startLive("a5");
    if (scenario.relayoutSecs && !scenario.old) {
      setTimeout(() => {
        this.layout = projectLayoutAfter;
        // Owner-only, like the server (a share link is never told about the layout).
        if (this.s.scope === "owner") this.emit({ type: "project_layout", projectLayout: this.layout });
      }, scenario.relayoutSecs * 1000);
    }
  }

  /** A turn shaped like a real one (mostly commands, each running for a moment, now and then a thought or a short
   *  message), for checking how the conversation moves while an agent works. Never ends. */
  private startLive(agentId: string) {
    if (!this.agents.has(agentId)) return;
    this.update(agentId, { status: "working", running: true });
    let n = 0;
    const commands = ["git status --short", "cargo test -p kvistcode-remote preview", "grep -rn \"LiveStatus\" src", "npx tsc --noEmit", "sed -n 1,80p src/lib/scroll.ts"];
    const step = () => {
      n++;
      if (n % 9 === 0) {
        const msg = this.newItem<"agent_message">(agentId, { kind: "agent_message", text: "" });
        this.push(msg);
        const words = "The status line moves when the run above it folds; checking the scroll follow next.".split(" ");
        words.forEach((w, i) => setTimeout(() => this.appendText(msg, `${i ? " " : ""}${w}`), 60 * (i + 1)));
        setTimeout(() => this.push(structuredClone(msg)), 60 * (words.length + 1));
        setTimeout(step, 60 * (words.length + 2) + 300);
        return;
      }
      if (n % 5 === 0) {
        this.push(this.newItem<"thought">(agentId, { kind: "thought", text: "Looking at what changes height near the bottom." }));
        setTimeout(step, 400);
        return;
      }
      const command = commands[n % commands.length];
      const call = this.newItem<"tool_call">(agentId, {
        kind: "tool_call",
        toolCallId: `tc-live-${n}`,
        title: `Run ${command}`,
        toolKind: "execute",
        status: "in_progress",
        locations: [],
        diffs: [],
        output: "",
        command,
      });
      this.push(call);
      const lines = Array.from({ length: 1 + (n % 7) }, (_, i) => `line ${i + 1} of the output of ${command}`).join("\n");
      setTimeout(() => {
        this.push({ ...(call as Extract<TimelineItem, { kind: "tool_call" }>), status: "completed", output: lines });
        setTimeout(step, 150 + (n % 3) * 200);
      }, 300 + (n % 4) * 400);
    };
    setTimeout(step, 1500);
  }

  /** Huge timeline + fast deltas on agent s1 (and status churn on others). */
  private startStress(count: number, rate: number) {
    const base = this.agents.get("a3") ?? [...this.agents.values()][0];
    if (!base) return;
    this.agents.set("s1", stressAgent(base));
    const list = stressTimeline(count);
    this.items.set("s1", list);
    let cur = list[list.length - 1];
    let n = 0;
    setInterval(() => {
      if (cur.kind !== "agent_message") return;
      this.appendText(cur, streamChunk(n++));
      if (cur.text.length > 1_200) {
        this.push(structuredClone(cur));
        // Stress items have their own seq range; continue it so new items append.
        const next: TimelineItem = { id: `s1-x${cur.seq + 1}`, agentId: "s1", seq: cur.seq + 1, ts: Date.now(), kind: "agent_message", text: "" };
        this.push(next);
        cur = next;
      }
      // Some unrelated churn: another agent's activity every ~second.
      if (n % rate === 0) this.update("a4", { lastActivityAt: Date.now(), tokensUsed: (this.agents.get("a4")?.tokensUsed ?? 0) + 100 });
    }, 1000 / rate);
  }

  // -- transport ------------------------------------------------------------

  /** Idempotency-Key → first result (like the server: retries get the same answer). */
  private idempotent = new Map<string, Promise<unknown>>();

  async request(method: HttpMethod, path: string, body?: unknown, opts: RequestOptions = {}): Promise<unknown> {
    const hangs = this.s.hang && method === "GET" && path !== "/api/session";
    const key = opts.idempotencyKey ? `${path}\u0000${opts.idempotencyKey}` : null;
    if (key && this.idempotent.has(key)) return this.idempotent.get(key);
    const run = (async () => {
      // Simulated upload progress for bodies with photos.
      if (opts.onProgress) for (let i = 1; i <= 5; i++) (await delay(this.s.latency / 2), opts.onProgress(i / 5));
      await delay(hangs ? 1e9 : this.s.latency * (0.6 + Math.random() * 0.8));
      return this.route(method, path, body);
    })();
    if (key) this.idempotent.set(key, run);
    return run;
  }

  async stream({ signal, onOpen, onMessage, onActivity }: StreamHandlers): Promise<void> {
    await delay(this.s.latency);
    if (this.s.fail.has("stream")) throw new ApiError(0, null);
    if (this.s.fail.has("stream-429")) throw new ApiError(429, "Too many open connections for this device or link.");
    if (signal.aborted) return;
    onOpen();
    const listener: Listener = (e) => {
      onActivity();
      onMessage(JSON.stringify(e));
    };
    this.listeners.add(listener);
    const heartbeat = setInterval(onActivity, 10_000);
    if (this.s.toast) setTimeout(() => this.attention(this.s.toast === "permission" ? "a2" : "a5", this.s.toast!), 300);
    await new Promise<void>((resolve) => {
      signal.addEventListener("abort", () => resolve(), { once: true });
    });
    clearInterval(heartbeat);
    this.listeners.delete(listener);
  }

  private emit(e: RemoteEvent) {
    if (this.s.scope === "viewer") {
      const id = e.type === "agent_updated" ? e.agent.id : e.type === "item_upserted" ? e.item.agentId : "agentId" in e ? e.agentId : null;
      if (id !== VIEWER_AGENT) return;
    }
    if (this.s.scope === "viewer") {
      if (e.type === "text_delta") return; // never forwarded; the full item follows
      if (e.type === "item_upserted") {
        const item = projectItem(e.item);
        if (!item) return;
        e = { ...e, item };
      }
    }
    for (const l of this.listeners) l(e);
  }

  // -- routes ---------------------------------------------------------------

  private async route(method: string, path: string, body: unknown): Promise<unknown> {
    if (path === "/api/session/unpair" && method === "POST") {
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      if (this.s.fail.has("unpair")) throw new ApiError(0, null);
      return { ok: true };
    }
    if (path === "/api/session") {
      if (this.s.fail.has("session-401")) throw new ApiError(401, "invalid token");
      if (this.s.fail.has("session-429")) throw new ApiError(429, "too many attempts");
      if (this.s.fail.has("session-down")) throw new ApiError(0, null);
      if (this.s.fail.has("session-503")) throw new ApiError(503, "Remote access was turned off.");
      if (this.s.fail.has("session-421")) throw new ApiError(421, "Unexpected host.");
      const session: Session = {
        scope: this.s.scope,
        agentId: this.s.scope === "viewer" ? VIEWER_AGENT : null,
        version: "0.1.0-dev",
        ...(this.s.server ? { headless: true } : {}),
        ...(this.s.old ? {} : { level: this.s.scope === "owner" ? this.level() : null, machine: this.s.scope === "owner" ? "studio" : null }),
      };
      return session;
    }
    if (path === "/api/state") {
      if (this.s.fail.has("state")) throw new ApiError(503, "core not ready");
      const agents = [...this.agents.values()].filter((a) => this.s.scope === "owner" || a.id === VIEWER_AGENT);
      return {
        agents: this.s.scope === "viewer" ? agents.map(trimForViewer) : structuredClone(agents),
        accounts: this.s.scope !== "owner" ? [] : this.s.old ? accounts.map(({ plan: _plan, ...a }) => a) : accountsWithUsage(Date.now()),
        customAgents: this.s.scope === "owner" ? customAgents : customAgents.filter((c) => agents.some((a) => a.customAgentId === c.id)),
        projects: this.s.scope === "owner" ? projects : [],
        templates: this.s.scope === "owner" ? templates : [],
        defaultWorktree: this.s.scope === "owner",
        defaultPermissionMode: "ask",
        ...(this.s.scope === "owner" ? { responseStyle: this.responseStyle } : {}),
        // Like the server: the sidebar's layout and today's totals, for the owner only.
        ...(this.s.old ? {} : { projectLayout: this.s.scope === "owner" ? this.layout : null, budget: this.s.scope === "owner" ? budgetStatus(agents, this.dailyCap) : null }),
      };
    }
    if (path.split("?")[0] === "/api/usage" && !this.s.old) {
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      if (this.s.fail.has("usage")) throw new ApiError(500, "usage failed (simulated)");
      const agents = [...this.agents.values()];
      // Like the server: 30 days unless asked, 0 for all of it.
      const days = Number(new URLSearchParams(path.split("?")[1] ?? "").get("days") ?? 30);
      return { accounts: accountsWithUsage(Date.now()), budget: budgetStatus(agents, this.dailyCap), at: Date.now(), history: usageHistory(agents, days) };
    }
    if (path.startsWith("/api/pictures/")) {
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      if (this.s.fail.has("pictures")) throw new ApiError(500, "picture failed (simulated)");
      const picture = storedPictures.get(decodeURIComponent(path.slice("/api/pictures/".length)));
      if (!picture) throw new ApiError(404, "That picture is no longer stored.");
      await delay(300);
      return picture;
    }
    if (path === "/api/permissions") {
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      const out: TimelineItem[] = [];
      for (const [id, list] of this.items) {
        if ((this.agents.get(id)?.pendingPermissions ?? 0) <= 0) continue;
        for (const i of list) if ((i.kind === "permission" || i.kind === "question") && i.resolution === null) out.push(structuredClone(i));
      }
      return out;
    }
    if (path === "/api/background") {
      // Like the server: counts only, for agents whose turn ended (here a5, for `&wf=<seconds>`).
      const a5 = this.agents.get("a5");
      const running = this.s.workflowSecs > 0 && Date.now() < this.createdAt + this.s.workflowSecs * 1000 && a5?.status === "idle";
      return { agents: running && this.s.scope === "owner" ? { a5: { workflows: 1, working: 3, total: 5 } } : {} };
    }
    if (path.startsWith("/api/search")) {
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      if (this.s.fail.has("search")) throw new ApiError(500, "search failed (simulated)");
      return this.search(new URLSearchParams(path.split("?")[1] ?? "").get("q") ?? "");
    }
    if (path.startsWith("/api/server-update")) {
      if (!this.s.server) throw new ApiError(404, "Updates are handled by the desktop app.");
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      if (path === "/api/server-update/check") {
        this.upd.phase = "checking";
        this.upd.since = Date.now();
      } else if (method === "POST") {
        if (this.s.fail.has("server-update")) throw new ApiError(409, "Kvistcode can't update itself because this user can't change /usr/local/bin.");
        if (!this.upd.latest) throw new ApiError(409, "Already up to date.");
        this.upd.phase = "installing";
        this.upd.since = Date.now();
      }
      return this.serverUpdate();
    }
    if (path === "/api/invoke" || path.startsWith("/api/invoke/")) {
      // Like the server: the desktop app serves only the phone app's commands, at the phone level.
      if (this.s.old) throw new ApiError(404, "Not found");
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      const full = this.s.server ? MOCK_FULL_COMMANDS : [];
      if (method === "GET")
        return { level: this.level(), commands: Object.fromEntries([...MOCK_COMMANDS.map((c) => [c, "phone"]), ...full.map((c) => [c, "full"])]) };
      const command = decodeURIComponent(path.slice("/api/invoke/".length));
      if (!MOCK_COMMANDS.includes(command) && !full.includes(command)) throw new ApiError(404, "Not found");
      if (full.includes(command) && this.level() !== "full") throw new ApiError(403, "This needs a browser paired with full access.");
      if (this.s.fail.has(command)) throw new ApiError(500, `${command} failed (simulated)`);
      return this.invoke(command, (body ?? {}) as Record<string, unknown>);
    }
    const check = /^\/api\/accounts\/([^/]+)\/check$/.exec(path);
    if (check && method === "POST" && !this.s.old) {
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      if (this.s.fail.has("account-check")) throw new ApiError(500, "check failed (simulated)");
      // Like the server, it takes a moment (it runs the provider's tool); the answer doesn't change here.
      await delay(600);
      const acc = accountsWithUsage(Date.now()).find((a) => a.id === decodeURIComponent(check[1]));
      if (!acc) throw new ApiError(404, "Account not found");
      return acc;
    }
    if (path === "/api/folders" || path.startsWith("/api/folders?")) {
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      if (this.s.old || this.s.fail.has("folders")) throw new ApiError(404, "Not found");
      return mockFolders(method, path.split("?")[1] ?? "", body);
    }
    if (path === "/api/daily-budget" && method === "POST") {
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      if (this.s.fail.has("daily-budget")) throw new ApiError(500, "save failed (simulated)");
      const usd = (body as { usd: unknown }).usd;
      if (usd !== null && (typeof usd !== "number" || !Number.isFinite(usd) || usd <= 0)) throw new ApiError(400, "The daily budget must be more than $0 (or empty for no cap)");
      this.dailyCap = usd as number | null;
      return undefined;
    }
    if (path === "/api/response-style" && method === "POST") {
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      if (this.s.fail.has("response-style")) throw new ApiError(500, "save failed (simulated)");
      this.responseStyle = (body as { style: ResponseStyle }).style;
      return;
    }
    if (path === "/api/agents" && method === "POST") {
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      if (this.s.fail.has("create")) throw new ApiError(400, `Folder not found: ${(body as CreateAgentRequest)?.projectPath ?? ""}`);
      return this.create(body as CreateAgentRequest);
    }
    const del = /^\/api\/agents\/([^/?]+)(?:\?(.*))?$/.exec(path);
    if (del && method === "DELETE") {
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      const agent = this.agents.get(decodeURIComponent(del[1]));
      if (!agent) throw new ApiError(404, "Agent not found");
      if (this.s.fail.has("delete")) throw new ApiError(500, "delete failed (simulated)");
      // &fail=unsaved: worktree agents hold unsaved work until deleted with force.
      if (this.s.fail.has("unsaved") && agent.worktree && new URLSearchParams(del[2] ?? "").get("force") !== "true")
        throw new ApiError(409, "Unsaved work: 2 uncommitted changes in the worktree. Delete anyway to discard them.");
      this.agents.delete(agent.id);
      this.items.delete(agent.id);
      this.emit({ type: "agent_removed", agentId: agent.id });
      return;
    }
    const whole = /^\/api\/agents\/([^/]+)\/queue(\/resume)?$/.exec(path);
    if (whole) {
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      const agent = this.agents.get(decodeURIComponent(whole[1]));
      if (!agent) throw new ApiError(404, "agent not found");
      if (whole[2] && method === "POST") {
        this.update(agent.id, { queuePaused: false });
        if (agent.status === "idle" || agent.status === "stopped") this.runNextQueued(agent.id);
        return;
      }
      if (method === "DELETE") {
        const removed = (agent.queue ?? []).length;
        this.update(agent.id, { queue: [], queuedPrompts: 0 });
        return { removed };
      }
      throw new ApiError(405, "method not allowed");
    }
    const [queuePath, queueQuery = ""] = path.split("?");
    const q = /^\/api\/agents\/([^/]+)\/queue\/([^/]+)(\/send)?$/.exec(queuePath);
    if (q) {
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      const agent = this.agents.get(decodeURIComponent(q[1]));
      if (!agent) throw new ApiError(404, "agent not found");
      const interrupt = new URLSearchParams(queueQuery).get("interrupt") === "true";
      return this.queueAction(agent, decodeURIComponent(q[2]), method === "POST" && !!q[3], interrupt);
    }
    const [pathOnly, query = ""] = path.split("?");
    const m = /^\/api\/agents\/([^/]+)\/(items|prompt|permission|question|cancel|resume|stop|config|account|archive|read|acknowledge|budget|pr|diff|commit|ship|image|secret-files)$/.exec(pathOnly);
    if (!m) throw new ApiError(404, "not found");
    const id = decodeURIComponent(m[1]);
    const action = m[2];
    const agent = this.agents.get(id);
    if (!agent || (this.s.scope === "viewer" && id !== VIEWER_AGENT)) throw new ApiError(404, "agent not found");

    if (action === "items" && method === "GET") {
      if (this.s.fail.has("items")) throw new ApiError(500, "database is locked");
      // Paging like the server: the last `limit` items with seq < beforeSeq.
      const q = new URLSearchParams(query);
      const limit = Math.min(1000, Number(q.get("limit")) || 0);
      const before = q.has("beforeSeq") ? Number(q.get("beforeSeq")) : Infinity;
      let list = (this.items.get(id) ?? []).filter((i) => i.seq < before);
      if (this.s.scope === "viewer") list = list.map(projectItem).filter((i): i is TimelineItem => i !== null);
      if (limit) list = list.slice(-limit);
      if (q.get("pictures") === "files") list = list.map(picturesAsFiles);
      return structuredClone(list);
    }
    if (action === "pr" && method === "GET") {
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      if (this.s.fail.has("pr")) throw new ApiError(500, "gh failed (simulated)");
      return this.pr(id);
    }
    if (action === "secret-files" && method === "GET") {
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      // &fail=secretscheck: the first look-ahead times out; the commit's own 422 must still bring the list up.
      if (this.s.fail.has("secretscheck") && !this.secretCheckFailed) {
        this.secretCheckFailed = true;
        throw new ApiError(408, null);
      }
      // &fail=secrets: the commit would add secret-looking files.
      return this.s.fail.has("secrets") || this.s.fail.has("secretscheck") ? [".env.production", "deploy/server.key"] : [];
    }
    if (action === "diff" && method === "GET") {
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      return mockDiff(agent);
    }
    if (action === "image" && method === "GET") {
      if (this.s.scope !== "owner") throw new ApiError(403, "This is a read-only link.");
      const p = new URLSearchParams(query).get("path") ?? "";
      if (!/\.(png|jpe?g)$/i.test(p)) throw new ApiError(400, "Not an image");
      await delay(300);
      return { name: p.split("/").pop(), mimeType: "image/png", data: /checkout/i.test(p) ? CHECKOUT_PNG : ORDERS_PNG };
    }
    if (method !== "POST") throw new ApiError(405, "method not allowed");
    if (this.s.scope !== "owner") throw new ApiError(403, "read-only link");
    if (this.s.fail.has(action)) throw new ApiError(500, `${action} failed (simulated)`);

    switch (action) {
      case "prompt": {
        const b = body as { text?: unknown; attachments?: Attachment[] };
        return this.prompt(agent, String(b?.text ?? ""), b?.attachments ?? []);
      }
      case "stop":
        this.update(agent.id, { status: "stopped", running: false, queuePaused: (agent.queue ?? []).length > 0 });
        return;
      case "config": {
        const { optionId, value } = body as { optionId: string; value: string };
        const opts = agent.configOptions ?? [];
        const opt = opts.find((o) => o.id === optionId);
        if (!opt || !opt.options.some((c) => c.value === value)) throw new ApiError(400, "Unknown option");
        this.update(agent.id, { configOptions: opts.map((o) => (o.id === optionId ? { ...o, currentValue: value } : o)) });
        return;
      }
      case "account": {
        const { accountId } = body as { accountId: string };
        const acc = accounts.find((a) => a.id === accountId);
        if (!acc || acc.provider !== agent.provider) throw new ApiError(400, "That account is for a different provider");
        this.update(agent.id, { accountId, rateLimited: false, status: agent.status === "error" ? "idle" : agent.status });
        this.push(this.newItem<"notice">(agent.id, { kind: "notice", level: "info", text: `Switched to ${acc.name}` }));
        return structuredClone(this.agents.get(agent.id));
      }
      case "commit":
      case "ship": {
        if (agent.status === "working" || agent.status === "needs_permission" || agent.status === "starting") {
          throw new ApiError(400, "The agent is still working; stop it or wait before committing.");
        }
        const message = String((body as { message?: unknown })?.message ?? "");
        const opts = body as { exclude?: string[]; allowSecrets?: boolean };
        if ((this.s.fail.has("secrets") || this.s.fail.has("secretscheck")) && !opts?.allowSecrets && !(opts?.exclude ?? []).includes(".env.production")) {
          throw new ApiError(422, "These files look like secrets: .env.production, deploy/server.key. Leave them out of the commit, or confirm to include them.");
        }
        if (action === "commit") {
          // &fail=partial: files skipped (nested repo) and left behind, as the desktop reports them.
          if (this.s.fail.has("partial")) {
            return {
              result: {
                hash: "a1b2c3d",
                files: ["e2e/checkout.spec.ts", "playwright.config.ts"],
                leftUncommitted: 3,
                skipped: ["vendor/ui-kit", "vendor/ui-kit/dist/index.js"],
                message: "Committed 2 files (a1b2c3d); 3 other changed files were left uncommitted; skipped 2 files inside a submodule or nested repository",
              },
            };
          }
          return { result: { hash: "a1b2c3d", files: ["e2e/checkout.spec.ts", "playwright.config.ts"], leftUncommitted: 0, skipped: [], message: `Committed 2 files (a1b2c3d): ${message}` } };
        }
        if (!agent.worktree) throw new ApiError(400, "Only agents running in their own worktree branch can be merged");
        if (this.s.fail.has("merge")) return { committed: "a1b2c3d", merged: null, error: `Committed a1b2c3d on ${agent.branch}, but the merge failed: conflicts in src/billing/plans.ts` };
        return {
          committed: "a1b2c3d",
          merged: `Merged ${agent.branch} into ${agent.baseBranch ?? "main"}: 2 files changed`,
          error: null,
          baseStatus: { branch: agent.baseBranch ?? "main", upstream: this.s.fail.has("noupstream") ? null : `origin/${agent.baseBranch ?? "main"}`, ahead: 2, behind: 1 },
        };
      }
      case "archive":
        this.update(agent.id, { archived: !!(body as { archived?: boolean })?.archived });
        return;
      case "read":
        this.update(agent.id, { unread: false });
        return;
      case "acknowledge":
        this.update(agent.id, { unread: false, acknowledgedAt: Date.now() });
        return;
      case "budget": {
        const hold = agent.budgetHold;
        if (!hold) return;
        const choice = body as { action: string; by?: number };
        if (choice.action === "raise") {
          if (!(Number(choice.by) > 0)) throw new ApiError(400, "Enter an amount above zero");
          if (hold.cap + Number(choice.by) <= hold.spent) throw new ApiError(400, "That is still under what was spent. Raise it by more.");
          this.update(agent.id, { budgetHold: null, queuePaused: false });
        } else if (choice.action === "continue_once") {
          this.update(agent.id, { budgetHold: null, queuePaused: false });
        } else if (choice.action === "stop") {
          this.update(agent.id, { budgetHold: null, queue: [], queuedPrompts: 0, queuePaused: false, acknowledgedAt: Date.now() });
        } else {
          throw new ApiError(400, "Unknown action");
        }
        return;
      }
      case "permission":
        return this.permission(agent, body as { requestId: string; optionId: string });
      case "question":
        return this.question(agent, body as { requestId: string; answers: QuestionAnswers | null });
      case "cancel":
        return this.cancel(agent);
      case "resume":
        return this.resume(agent);
    }
    throw new ApiError(404, "not found");
  }

  private pr(id: string): PrSnapshot {
    const snap = mockPr(id);
    const state = this.prState.get(id);
    if (!snap.pr || !state) return snap;
    return { ...snap, pr: { ...snap.pr, state } };
  }

  /** This browser's access, as the server reports it. */
  private level(): "phone" | "full" {
    return this.s.server && this.s.full ? "full" : "phone";
  }

  /** `remote_status` as a browser of this level gets it: the pairing link only with full access. */
  private deviceStatus() {
    const full = this.level() === "full";
    const me = this.devices.find((d) => d.id === "me");
    if (me) me.level = this.level();
    return {
      devices: structuredClone(this.devices),
      currentDeviceId: "me",
      pairingUrl: full ? `${location.origin}/#pair=mock-pairing-code` : null,
      qrSvg: full ? MOCK_QR : null,
      pairingExpiresAt: full ? Date.now() + 5 * 60_000 : null,
    };
  }

  /** `POST /api/invoke/{command}` for the commands the phone uses (see MOCK_COMMANDS). */
  private async invoke(command: string, args: Record<string, unknown>): Promise<unknown> {
    if (command === "revoke_share_link") return null;
    if (command === "remote_status") return this.deviceStatus();
    if (command === "remote_revoke_device") {
      await delay(300);
      this.devices = this.devices.filter((d) => d.id !== String(args.id));
      return this.deviceStatus();
    }
    const agent = this.agents.get(String(args.agentId ?? ""));
    if (!agent) throw new ApiError(404, "Agent not found");
    const slow = () => delay(500 + Math.random() * 400);
    switch (command) {
      case "pr_status": {
        const snap = this.pr(agent.id);
        return snap.pr ? { ...snap, pr: { ...snap.pr, headSha: "9f3c2ab51e0d", base: agent.baseBranch ?? "main", checks: [] } } : snap;
      }
      case "pr_fix_ci_prompt":
        await slow();
        return { text: "CI is failing on this branch's pull request. Fix it.\n\n## e2e (chromium)\n\nError: expect(received).toBe(expected)\n  at checkout.spec.ts:42", omitted: 0 };
      case "pr_review_prompt":
        await slow();
        return { text: "Address these review comments on the pull request:\n\n- src/auth/session.ts:88: the retry should back off, not loop.", omitted: 0 };
      case "pr_mark_ready":
        await slow();
        this.prState.set(agent.id, "open");
        return null;
      case "pr_merge":
        await slow();
        if (!args.sha) throw new ApiError(400, "Invalid arguments: missing field `sha`");
        this.prState.set(agent.id, "merged");
        return `Merged #${this.pr(agent.id).pr?.number ?? ""} into ${agent.baseBranch ?? "main"} (${String(args.method)}).`;
      case "create_pr":
        await slow();
        return `https://github.com/acme/acme-api/pull/1301`;
      case "push_agent_branch":
        await slow();
        return `Pushed ${agent.branch ?? "the branch"} to origin.`;
      case "push_base_branch":
        await slow();
        return { branch: agent.baseBranch ?? "main", upstream: `origin/${agent.baseBranch ?? "main"}`, ahead: 0, behind: 0 };
      case "rename_agent": {
        const title = String(args.title ?? "").trim();
        if (!title) throw new ApiError(400, "The name can't be empty");
        this.update(agent.id, { title });
        return null;
      }
      case "create_share_link": {
        const hours = Number(args.hours ?? 24);
        const now = Date.now();
        return { id: `s${now}`, agentId: agent.id, agentTitle: agent.title, url: `${location.origin}/#share=mock-${agent.id}`, createdAt: now, expiresAt: now + hours * 3_600_000 };
      }
      case "cancel_limit_resume":
        this.update(agent.id, { limitResetsAt: null, limitResume: agent.limitResume ? { ...agent.limitResume, state: "cancelled" } : null });
        this.push(this.newItem<"notice">(agent.id, { kind: "notice", level: "info", text: "Automatic resume cancelled for this agent. Continue it yourself when the limit is lifted." }));
        return structuredClone(this.agents.get(agent.id));
      case "dismiss_auto_review_finding":
      case "send_auto_review_findings": {
        const state = agent.autoReviewState;
        if (!state) throw new ApiError(400, "This agent has no review findings to send");
        const ids = command === "dismiss_auto_review_finding" ? [String(args.findingId)] : ((args.findingIds as string[] | undefined) ?? []);
        const chosen = ids.length ? state.findings.filter((f) => ids.includes(f.id)) : state.findings;
        if (command === "send_auto_review_findings") {
          if (!chosen.length) throw new ApiError(400, "No matching review findings to send");
          this.prompt(agent, `Fix these review findings:\n\n${chosen.map((f) => `- ${f.title}`).join("\n")}`);
        }
        const findings = state.findings.filter((f) => !chosen.includes(f));
        // As the core: once none is left the review counts as passed.
        const passed = state.status === "findings" && findings.length === 0;
        const summary = command === "dismiss_auto_review_finding" ? "All findings dismissed." : "Findings sent to the agent.";
        this.update(agent.id, {
          autoReviewState: { ...state, findings, autoFixSent: command === "send_auto_review_findings" || state.autoFixSent, ...(passed ? { status: "passed" as const, summary } : {}) },
        });
        return structuredClone(this.agents.get(agent.id));
      }
    }
    throw new ApiError(404, "Not found");
  }

  /** Matches in the timelines, grouped by agent like the core's `search_grouped` (words wrapped in \u0001 / \u0002). */
  /** What the server's updater reports, moving along with time like the real one. */
  private serverUpdate() {
    const u = this.upd;
    const t = Date.now() - u.since;
    let phase: string = "idle";
    if (u.phase === "checking") {
      if (t < 800) phase = "checking";
      else {
        u.phase = "idle";
        u.checkedAt = Date.now();
      }
    } else if (u.phase === "installing") {
      if (t < 1500) phase = "downloading";
      else if (t < 3000) phase = "restarting";
      else {
        u.phase = "idle";
        u.current = u.latest ?? u.current;
        u.latest = null;
      }
    }
    return {
      current: u.current,
      latest: u.latest ? { version: u.latest, notes: "- Faster startup.\n- Fixes a crash when pairing.", url: "https://github.com/pl0xuee/kvistcode/releases/latest" } : null,
      installed: phase === "restarting" ? u.latest : null,
      checkedAt: u.checkedAt,
      phase,
      waitingOn: 0,
      error: null,
      canInstall: !this.s.fail.has("server-update"),
      reason: this.s.fail.has("server-update") ? "Kvistcode can't update itself because this user can't change /usr/local/bin. Reinstall with the one-line installer, which puts it in ~/.local/bin; updates then install by themselves." : null,
      auto: true,
    };
  }

  private search(query: string): SearchResults {
    const words = query.toLowerCase().split(/\s+/).filter(Boolean);
    const groups: SearchGroup[] = [];
    for (const [agentId, list] of this.items) {
      const hits: SearchHit[] = [];
      let total = 0;
      for (const it of list) {
        const text = it.kind === "user_message" || it.kind === "agent_message" ? it.text : "";
        if (!text || !words.every((w) => text.toLowerCase().includes(w))) continue;
        total++;
        if (hits.length >= 3) continue;
        const marked = words.reduce((t, w) => t.replace(new RegExp(w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "ig"), (m) => `\u0001${m}\u0002`), text);
        hits.push({ agentId, itemId: it.id, kind: it.kind, snippet: marked.slice(0, 160), ts: it.ts, seq: it.seq });
      }
      if (total) groups.push({ agentId, hits, total });
    }
    groups.sort((a, b) => b.total - a.total);
    return { groups, indexing: false, truncated: false };
  }

  private update(id: string, patch: Partial<Agent>) {
    const a = this.agents.get(id);
    if (!a) return;
    const next = { ...a, ...patch, updatedAt: Date.now(), lastActivityAt: Date.now() };
    this.agents.set(id, next);
    this.emit({ type: "agent_updated", agent: this.s.scope === "viewer" ? trimForViewer(next) : structuredClone(next) });
  }

  private push(item: TimelineItem) {
    const list = this.items.get(item.agentId) ?? [];
    const idx = list.findIndex((i) => i.id === item.id);
    if (idx >= 0) list[idx] = item;
    else list.push(item);
    this.items.set(item.agentId, list);
    this.emit({ type: "item_upserted", item: structuredClone(picturesAsFiles(item)) });
  }

  private newItem<K extends TimelineItem["kind"]>(agentId: string, fields: Omit<Extract<TimelineItem, { kind: K }>, "id" | "agentId" | "seq" | "ts">) {
    const seq = nextSeq();
    return { id: `${agentId}-n${seq}`, agentId, seq, ts: Date.now(), ...fields } as unknown as TimelineItem;
  }

  private attention(agentId: string, reason: AttentionReason) {
    const a = this.agents.get(agentId);
    if (!a) return;
    const copy = {
      permission: { title: `${a.title} needs approval`, body: "Edit src/billing/CheckoutButton.tsx" },
      done: { title: `${a.title} finished`, body: a.lastMessage ?? "Ready for your next prompt." },
      error: { title: `${a.title} failed`, body: "Usage limit reached for this account." },
    }[reason];
    this.emit({ type: "attention", agentId, reason, ...copy, requestId: reason === "permission" ? "req-a2-edit" : null });
  }

  private prompt(agent: Agent, text: string, attachments: Attachment[] = []) {
    if (!text.trim() && !attachments.length) throw new ApiError(400, "empty prompt");
    if (attachments.length > 4) throw new ApiError(400, "Attach at most 4 images");
    if (agent.status === "working" || agent.status === "starting" || agent.status === "needs_permission") {
      // Like the real server: an agent that takes messages mid-turn gets it in the running turn at once
      // (shown in the timeline, marked mid-turn); otherwise (or for a command, or a paused queue) it is
      // queued and runs after the current turn.
      if (agent.steerable && !agent.queuePaused && !text.trimStart().startsWith("/")) {
        this.push(this.newItem<"user_message">(agent.id, { kind: "user_message", text, midTurn: true, ...(attachments.length ? { attachments } : {}) }));
        return;
      }
      const queue = [...(agent.queue ?? []), { id: `q${Date.now()}`, text, attachments: attachments.length }];
      this.update(agent.id, { queue, queuedPrompts: queue.length, queuePaused: false });
      return;
    }
    this.push(this.newItem<"user_message">(agent.id, attachments.length ? { kind: "user_message", text, attachments } : { kind: "user_message", text }));
    this.update(agent.id, { status: "working", running: true, rateLimited: false });
    const reply = this.newItem<"agent_message">(agent.id, { kind: "agent_message", text: "" });
    const words = "On it. I'll look at the relevant files first and report back with a plan before changing anything.".split(" ");
    setTimeout(() => {
      this.push(reply);
      words.forEach((w, i) =>
        setTimeout(() => {
          this.appendText(reply, `${i ? " " : ""}${w}`);
          if (i === words.length - 1) {
            this.push(structuredClone(reply)); // every stream ends with a full upsert
            this.update(agent.id, { status: "idle", lastMessage: (reply as { text: string }).text });
            this.attention(agent.id, "done");
            this.runNextQueued(agent.id);
          }
        }, 90 * (i + 1)),
      );
    }, 700);
  }

  private create(req: CreateAgentRequest): Agent {
    const acc = accounts.find((a) => a.id === req.accountId);
    if (!acc || acc.provider !== req.provider) throw new ApiError(400, "That account is for a different provider");
    if (req.provider === "custom" && !customAgents.some((c) => c.id === req.customAgentId && c.enabled !== false)) {
      throw new ApiError(400, "Choose an enabled custom agent");
    }
    const now = Date.now();
    const id = `n${now}-${++this.createSeq}`;
    const title = req.title?.trim() || (req.prompt ? req.prompt.split(/\s+/).slice(0, 6).join(" ") : "New agent");
    const created: Agent = {
      ...structuredClone(this.agents.get("a5") ?? [...this.agents.values()][0]),
      id,
      title,
      provider: req.provider,
      accountId: req.accountId,
      customAgentId: req.customAgentId ?? null,
      projectPath: req.projectPath,
      cwd: req.projectPath,
      worktree: !!req.worktree,
      groupId: req.groupId ?? null,
      branch: req.worktree ? `kvistcode/${id}` : null,
      status: "starting",
      running: true,
      archived: false,
      unread: false,
      createdAt: now,
      updatedAt: now,
      lastActivityAt: now,
      costUsd: 0,
      tokensUsed: 0,
      lastMessage: null,
      pendingPermissions: 0,
      queue: [],
      queuedPrompts: 0,
      queuePaused: false,
      rateLimited: false,
      configOptions: providerConfig(req.provider),
    };
    this.agents.set(id, created);
    this.items.set(id, []);
    this.emit({ type: "agent_updated", agent: structuredClone(created) });
    setTimeout(() => {
      this.update(id, { status: "idle" });
      if (req.prompt || req.attachments?.length) this.prompt(this.agents.get(id)!, req.prompt ?? "", req.attachments ?? []);
    }, 900);
    return structuredClone(created);
  }

  /** After a turn ends, the oldest queued message runs (unless the queue is paused). */
  private runNextQueued(agentId: string) {
    const a = this.agents.get(agentId);
    if (!a || a.queuePaused || !a.queue?.length) return;
    const [next, ...rest] = a.queue;
    this.update(agentId, { queue: rest, queuedPrompts: rest.length });
    setTimeout(() => this.prompt(this.agents.get(agentId)!, next.text), 400);
  }

  private queueAction(agent: Agent, qid: string, sendNow: boolean, interrupt = false) {
    const queue = agent.queue ?? [];
    const entry = queue.find((x) => x.id === qid);
    if (!entry) throw new ApiError(404, "That message is no longer queued");
    const rest = queue.filter((x) => x.id !== qid);
    const busy = agent.status === "working" || agent.status === "starting" || agent.status === "needs_permission";
    if (sendNow && !interrupt && busy) {
      if (!agent.steerable || entry.text.trimStart().startsWith("/")) {
        // Can't be delivered mid-turn (a command, or an agent that can't take messages meanwhile):
        // first in line, runs when the turn ends. Nothing is stopped.
        const front = [entry, ...rest];
        this.update(agent.id, { queue: front, queuedPrompts: front.length, queuePaused: false });
        return undefined;
      }
      // Into the running turn, like the real server: it shows where it was sent.
      this.update(agent.id, { queue: rest, queuedPrompts: rest.length });
      this.push(this.newItem<"user_message">(agent.id, { kind: "user_message", text: entry.text }));
      return undefined;
    }
    this.update(agent.id, { queue: rest, queuedPrompts: rest.length });
    if (!sendNow) {
      // The real server returns the photos too; the mock has a sample for entries that had some.
      const photos = entry.attachments ? [{ name: "sketch.png", mimeType: "image/png", data: CHECKOUT_PNG }] : [];
      return { text: entry.text, attachments: photos };
    }
    // Interrupt the current turn and run it now.
    this.push(this.newItem<"notice">(agent.id, { kind: "notice", level: "info", text: "Turn interrupted to run your message" }));
    this.update(agent.id, { status: "idle", queuePaused: false });
    this.prompt(this.agents.get(agent.id)!, entry.text);
    return undefined;
  }

  private appendText(item: TimelineItem, delta: string) {
    if (item.kind !== "agent_message" && item.kind !== "thought") return;
    const offset = item.text.length;
    item.text += delta;
    this.emit({ type: "text_delta", agentId: item.agentId, itemId: item.id, field: "text", delta, offset });
  }

  private permission(agent: Agent, { requestId, optionId }: { requestId: string; optionId: string }) {
    const list = this.items.get(agent.id) ?? [];
    const item = list.find((i) => i.kind === "permission" && i.requestId === requestId);
    if (!item || item.kind !== "permission" || item.resolution !== null) throw new ApiError(404, "no such pending request");
    const option = item.options.find((o) => o.id === optionId);
    if (!option) throw new ApiError(400, "unknown option");
    this.push({ ...item, resolution: optionId });
    const pending = Math.max(0, agent.pendingPermissions - 1);
    const allowed = option.kind.startsWith("allow");
    this.update(agent.id, { pendingPermissions: pending, status: pending ? "needs_permission" : "working" });
    if (pending) return;
    setTimeout(() => {
      if (allowed && item.toolKind === "execute") {
        const call = this.newItem<"tool_call">(agent.id, {
          kind: "tool_call",
          toolCallId: `tc-${requestId}`,
          title: item.title,
          toolKind: "execute",
          status: "in_progress",
          locations: [],
          diffs: [],
          output: "",
          command: item.command,
        });
        this.push(call);
        setTimeout(() => this.push({ ...(call as Extract<TimelineItem, { kind: "tool_call" }>), status: "completed", output: " PASS  tests/auth/refresh.test.ts\n  ✓ shares one refresh between concurrent callers (12 ms)\n\nTests: 1 passed, 1 total" }), 1200);
      }
      setTimeout(() => {
        const text = allowed ? "Done. The change is applied and the checks pass." : "Understood, I won't do that. Let me know how you'd like to proceed.";
        this.push(this.newItem<"agent_message">(agent.id, { kind: "agent_message", text }));
        this.update(agent.id, { status: "idle", lastMessage: text });
        this.attention(agent.id, "done");
      }, 2000);
    }, 400);
  }

  private question(agent: Agent, { requestId, answers }: { requestId: string; answers: QuestionAnswers | null }) {
    const list = this.items.get(agent.id) ?? [];
    const item = list.find((i) => i.kind === "question" && i.requestId === requestId);
    if (!item || item.kind !== "question" || item.resolution !== null) throw new ApiError(404, "no such pending request");
    this.push(answers ? { ...item, resolution: "answered", answers } : { ...item, resolution: "skipped", answers: null });
    const pending = Math.max(0, agent.pendingPermissions - 1);
    this.update(agent.id, { pendingPermissions: pending, status: pending ? "needs_permission" : "working" });
    if (pending) return;
    setTimeout(() => {
      const text = answers ? "Thanks, that's what I needed. Scaffolding it now." : "No problem, I'll go with sensible defaults.";
      this.push(this.newItem<"agent_message">(agent.id, { kind: "agent_message", text }));
      this.update(agent.id, { status: "idle", lastMessage: text });
      this.attention(agent.id, "done");
    }, 1500);
  }

  private cancel(agent: Agent) {
    for (const i of this.items.get(agent.id) ?? []) {
      if ((i.kind === "permission" || i.kind === "question") && i.resolution === null) this.push({ ...i, resolution: "cancelled" });
    }
    this.push(this.newItem<"notice">(agent.id, { kind: "notice", level: "info", text: "Turn cancelled" }));
    this.update(agent.id, { status: "idle", pendingPermissions: 0, queuePaused: (agent.queue ?? []).length > 0 });
  }

  private resume(agent: Agent) {
    if (agent.status !== "interrupted" && agent.status !== "stopped") throw new ApiError(409, "agent is not resumable");
    this.update(agent.id, { status: "starting", running: true });
    setTimeout(() => {
      this.push(this.newItem<"notice">(agent.id, { kind: "notice", level: "info", text: "Session resumed" }));
      this.update(agent.id, { status: "idle" });
    }, 900);
  }

  // -- simulation -----------------------------------------------------------

  /** Keeps agent a3 visibly streaming: words, then a tool call, then a new message. */
  private tick() {
    const a3 = this.agents.get("a3");
    if (!a3 || a3.status !== "working") return;
    const list = this.items.get("a3") ?? [];
    const msg = list.find((i) => i.id === this.streamItemId);
    const script = STREAM_SCRIPT.join("");
    if (msg && msg.kind === "agent_message" && msg.text.length < script.length && script.startsWith(msg.text)) {
      const rest = script.slice(msg.text.length);
      const chunk = /^\s*\S+\s?/.exec(rest)?.[0] ?? rest;
      this.appendText(msg, chunk);
      return;
    }
    this.streamStep++;
    if (this.streamStep % 30 === 1) {
      const call = this.newItem<"tool_call">("a3", {
        kind: "tool_call",
        toolCallId: `tc-sim-${this.streamStep}`,
        title: "Run npx tsc --noEmit",
        toolKind: "execute",
        status: "in_progress",
        locations: [],
        diffs: [],
        output: "",
        command: "npx tsc --noEmit",
      });
      this.push(call);
      setTimeout(() => this.push({ ...(call as Extract<TimelineItem, { kind: "tool_call" }>), status: "completed", output: "No errors." }), 1500);
    }
    if (this.streamStep % 30 === 15) {
      const next = this.newItem<"agent_message">("a3", { kind: "agent_message", text: "" });
      const done = list.find((i) => i.id === this.streamItemId);
      if (done) this.push(structuredClone(done)); // finished streaming: full upsert
      this.push(next);
      this.streamItemId = next.id;
      this.update("a3", { lastMessage: "Migrating the remaining pages to useApi." });
    }
  }
}

function delay(ms: number) {
  return new Promise<void>((r) => setTimeout(r, ms));
}
