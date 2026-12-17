// Connects the Preview iframe to the preview agent that the local proxy injects into the page:
// starts/stops the per-agent proxy, performs the postMessage handshake, collects console problems and
// exposes screenshot / element-picker commands. Everything from the page is validated first
// (origin, source window, token, shape: see lib/previewBridge.ts) and treated as plain data.
import { useCallback, useEffect, useRef, useState } from "react";
import { api } from "@/lib/api";
import { host } from "@/lib/host";
import {
  addEntry,
  parseAgentMessage,
  type AgentEvent,
  type ConsoleEntry,
  type PickedElement,
  type ShotResult,
} from "@/lib/previewBridge";
import { devUrlFromPage } from "@/lib/previewNav";
import { errorMessage } from "@/lib/utils";

/** How long after the page loads the agent may take to say hello before the tools count as unavailable. */
const AGENT_WAIT_MS = 5000;
const SHOT_TIMEOUT_MS = 30_000;

export type PageTools =
  | "off" // tools switched off, or a target the proxy can't front (https): the page loads directly
  | "starting"
  | "waiting" // the page is loading
  | "ready"
  | "unavailable"; // the page didn't run the agent (strict CSP, non-HTML...)

// Starts and stops for one agent must not overtake each other (Tauri runs async commands concurrently).
const chains = new Map<string, Promise<unknown>>();
function enqueue<T>(agentId: string, job: () => Promise<T>): Promise<T> {
  const next = (chains.get(agentId) ?? Promise.resolve()).catch(() => undefined).then(job);
  chains.set(agentId, next);
  return next;
}

export interface Session {
  key: string;
  /** What `event.origin` must equal: the proxy URL's origin, or "null" for a sandboxed preview. */
  origin: string;
  /** Where the dev server's `/` is: the proxy's origin, or the server's origin plus `/preview/<secret>`. */
  base: string;
  /** The `targetOrigin` messages to the page are posted with ("*" for a sandboxed preview: see `parentMessage`). */
  target: string;
  token: string;
  simulated: boolean;
}

/**
 * The session for a started proxy. The desktop app's proxy listens on its own loopback port (`url`
 * is absolute). Served by kvistcode-server (`mounted`), the page is at `/preview/<secret>/` on the
 * server's own origin, sandboxed into an opaque origin: its messages come from "null", and only "*"
 * reaches it (the iframe is sandboxed too, so nothing in it ever has the app's origin). "*" reaches
 * whatever else the frame may have been sent to as well, so those messages never carry the token.
 */
export function previewSession(
  info: { url: string; token: string; simulated?: boolean },
  key: string,
  mounted: boolean,
  here: string = typeof location === "undefined" ? "http://localhost/" : location.href,
): Session {
  const u = new URL(info.url, here);
  const simulated = !!info.simulated;
  if (mounted) {
    const base = `${u.origin}${u.pathname.replace(/\/+$/, "")}`;
    return { key, origin: "null", base, target: "*", token: info.token, simulated };
  }
  return { key, origin: u.origin, base: u.origin, target: u.origin, token: info.token, simulated };
}

/**
 * A message to the page. Posted with "*" (a sandboxed preview on kvistcode-server), it would reach any
 * page the frame has been sent to, so it carries no token: the agent there knows the app by its origin
 * (see preview-agent/agent.js), and only the agent's own messages carry the token, posted to the app's
 * origin alone. The desktop app posts to the proxy's exact origin, with the token the agent checks.
 */
export function parentMessage(s: Session, msg: Record<string, unknown>): Record<string, unknown> {
  return s.target === "*"
    ? { kvistcode: "preview-parent", ...msg }
    : { kvistcode: "preview-parent", token: s.token, ...msg };
}

/** Served by kvistcode-server: the browser's own localhost isn't the server's, so pages always go through the proxy. */
const MOUNTED = host === "server";

/** How often a pane in view asks the server for its preview again (it forgets one after 30 idle minutes). */
export const KEEPALIVE_MS = 10 * 60 * 1000;

/**
 * Calls `refresh` at most every KEEPALIVE_MS, only while the window is shown and focused, and right
 * away when it comes back after that long. Returns the stop function.
 */
export function keepAlive(
  refresh: () => void,
  doc: Pick<Document, "hidden" | "hasFocus" | "addEventListener" | "removeEventListener"> = document,
  win: Pick<Window, "addEventListener" | "removeEventListener"> = window,
): () => void {
  let last = Date.now();
  const tick = () => {
    if (doc.hidden || !doc.hasFocus() || Date.now() - last < KEEPALIVE_MS) return;
    last = Date.now();
    refresh();
  };
  const timer = setInterval(tick, KEEPALIVE_MS / 2);
  win.addEventListener("focus", tick);
  doc.addEventListener("visibilitychange", tick);
  return () => {
    clearInterval(timer);
    win.removeEventListener("focus", tick);
    doc.removeEventListener("visibilitychange", tick);
  };
}

/**
 * Why the page can't be shown, or null. Only served by kvistcode-server, where a page can only be
 * shown through the server's preview proxy: an address it can't front (https), or a proxy that didn't
 * start (`startError`, for the current `targetKey`). The desktop app loads the page directly then.
 */
export function previewBlocked(
  mounted: boolean,
  url: string | null,
  targetKey: string,
  startError: { key: string; message: string } | null,
): string | null {
  if (!mounted || !url) return null;
  if (!targetKey) return "In a browser, only http:// addresses on the computer running Kvistcode can be previewed.";
  if (startError?.key === targetKey) return startError.message;
  return null;
}

export interface PageHandlers {
  picked: (info: PickedElement) => void;
  pickShot: (selector: string, result: ShotResult) => void;
  /** The page moved (link, pushState, hash...): its address as the dev server's own loopback URL. */
  navigated: (devUrl: string) => void;
}

const SAMPLE: Omit<ConsoleEntry, "at">[] = [
  { key: "error|exception|s1", level: "error", kind: "exception", message: "TypeError: Cannot read properties of undefined (reading 'map')", stack: "at TaskList (src/TaskList.tsx:24:18)\nat renderWithHooks (react-dom.js:15486:18)", count: 3 },
  { key: "warn|console|s2", level: "warn", kind: "console", message: "Warning: Each child in a list should have a unique \"key\" prop.", stack: "", count: 1 },
  { key: "error|resource|s3", level: "error", kind: "resource", message: "Failed to load <img> /assets/hero.png", stack: "", count: 1 },
];

export function usePreviewPage(opts: {
  agentId: string;
  /** The real dev-server URL (loopback), or null. */
  url: string | null;
  enabled: boolean;
  /** Changes whenever the iframe is re-created (reload, new URL). */
  frameKey: string;
  handlers: PageHandlers;
}) {
  const { agentId, url, enabled, frameKey } = opts;
  const [session, setSession] = useState<Session | null>(null);
  const [starting, setStarting] = useState(false);
  const [startError, setStartError] = useState<{ key: string; message: string } | null>(null);
  const [agent, setAgent] = useState<"waiting" | "ready" | "unavailable">("waiting");
  const [entries, setEntries] = useState<ConsoleEntry[]>([]);
  const [inspecting, setInspecting] = useState(false);
  const [history, setHistory] = useState({ canBack: false, canForward: false });
  const iframeRef = useRef<HTMLIFrameElement | null>(null);
  const handlers = useRef(opts.handlers);
  handlers.current = opts.handlers;
  const sessionRef = useRef<Session | null>(null);
  sessionRef.current = session;
  const pending = useRef(new Map<string, (r: ShotResult) => void>());
  const loadTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);

  // The proxy fronts one dev server (origin). Changing only the path reuses it.
  let targetKey = "";
  try {
    if (url && (enabled || MOUNTED)) {
      const u = new URL(url);
      if (u.protocol === "http:") targetKey = u.origin;
    }
  } catch {
    /* invalid URL: no proxy */
  }

  useEffect(() => {
    if (!targetKey) {
      setSession(null);
      setStarting(false);
      return;
    }
    let cancelled = false;
    let token: string | undefined;
    let stopKeeping: (() => void) | undefined;
    setStarting(true);
    void enqueue(agentId, () => api.previewProxyStart(agentId, targetKey))
      .then((info) => {
        token = info.token;
        if (cancelled) return;
        setSession(previewSession(info, targetKey, MOUNTED));
        setStartError(null);
        setStarting(false);
        // The server forgets a preview nobody used for a while: asking again keeps it, or starts
        // a new one (a new address, so the page reloads) if it already ran out.
        if (MOUNTED) {
          stopKeeping = keepAlive(() => {
            void enqueue(agentId, () => api.previewProxyStart(agentId, targetKey))
              .then((next) => {
                if (cancelled || next.token === token) return;
                token = next.token;
                setSession(previewSession(next, targetKey, true));
              })
              .catch(() => undefined);
          });
        }
      })
      .catch((e: unknown) => {
        // No proxy (e.g. the port can't be opened): on the desktop the page still previews, without
        // the tools. Served by kvistcode-server there is no page without it, so the pane says why.
        if (!cancelled) {
          setSession(null);
          setStartError({ key: targetKey, message: errorMessage(e) });
          setStarting(false);
        }
      });
    return () => {
      cancelled = true;
      stopKeeping?.();
      setSession(null);
      void enqueue(agentId, async () => {
        // `token` is only known once the start finished; stop whatever session this effect created.
        await api.previewProxyStop(agentId, token).catch(() => undefined);
      });
    };
  }, [agentId, targetKey]);

  /** What the iframe should load: the real URL's path on the proxy origin (or the URL itself without tools). */
  let frameSrc: string | null = MOUNTED ? null : url;
  if (url && session && targetKey === session.key) {
    try {
      const u = new URL(url);
      frameSrc = `${session.base}${u.pathname}${u.search}${u.hash}`;
    } catch {
      frameSrc = url;
    }
  }
  const frameReady = !!url && (!targetKey || !starting);
  const blocked = previewBlocked(MOUNTED, url, targetKey, startError);
  const tools: PageTools = !targetKey
    ? "off"
    : starting
      ? "starting"
      : !session
        ? "off"
        : agent === "ready"
          ? "ready"
          : agent === "unavailable"
            ? "unavailable"
            : "waiting";

  const send = useCallback((msg: Record<string, unknown>) => {
    const s = sessionRef.current;
    const win = iframeRef.current?.contentWindow;
    if (!s || !win) return false;
    win.postMessage(parentMessage(s, msg), s.target);
    return true;
  }, []);

  // New iframe: the agent hasn't spoken yet.
  useEffect(() => {
    setAgent("waiting");
    setInspecting(false);
    setHistory({ canBack: false, canForward: false });
    clearTimeout(loadTimer.current);
    return () => clearTimeout(loadTimer.current);
  }, [frameKey, session?.token]);

  /** Call from the iframe's onLoad. */
  const onFrameLoad = useCallback(() => {
    send({ cmd: "ping" });
    clearTimeout(loadTimer.current);
    loadTimer.current = setTimeout(() => setAgent((a) => (a === "waiting" ? "unavailable" : a)), AGENT_WAIT_MS);
  }, [send]);

  useEffect(() => {
    if (!session) return;
    const onMessage = (e: MessageEvent) => {
      if (e.origin !== session.origin || !iframeRef.current || e.source !== iframeRef.current.contentWindow) return;
      const ev: AgentEvent | null = parseAgentMessage(e.data, session.token);
      if (!ev) return;
      switch (ev.type) {
        case "hello":
          // A new document: start the link (with the token only to the proxy's exact origin, see
          // `parentMessage`), forget the old page's problems.
          (e.source as Window).postMessage(parentMessage(session, { cmd: "init" }), session.target);
          setEntries([]);
          setInspecting(false);
          break;
        case "ready":
          clearTimeout(loadTimer.current);
          setAgent("ready");
          break;
        case "nav": {
          // Only the path, query and hash are taken from the page; the origin is always the dev server's.
          const devUrl = devUrlFromPage(ev.url, session.base, session.key);
          if (devUrl) handlers.current.navigated(devUrl);
          setHistory((h) => (h.canBack === ev.canBack && h.canForward === ev.canForward ? h : { canBack: ev.canBack, canForward: ev.canForward }));
          break;
        }
        case "console":
          setEntries((cur) => addEntry(cur, ev.entry));
          break;
        case "shot": {
          const done = pending.current.get(ev.id);
          pending.current.delete(ev.id);
          done?.(ev.result);
          break;
        }
        case "picked":
          handlers.current.picked(ev.info);
          break;
        case "pick-shot":
          handlers.current.pickShot(ev.selector, ev.result);
          break;
        case "inspect-state":
          setInspecting(ev.on);
          break;
      }
    };
    window.addEventListener("message", onMessage);
    const waiting = pending.current;
    return () => {
      window.removeEventListener("message", onMessage);
      for (const done of waiting.values()) done({ ok: false, error: "The preview was closed" });
      waiting.clear();
    };
  }, [session]);

  // In the browser mock there is no proxy to inject the agent: show sample problems so the panel can be tried.
  useEffect(() => {
    if (session?.simulated && agent === "unavailable") setEntries((cur) => (cur.length ? cur : SAMPLE.reduce((l, s) => addEntry(l, s), [] as ConsoleEntry[])));
  }, [session, agent]);

  const screenshot = useCallback((): Promise<ShotResult> => {
    const id = Math.random().toString(36).slice(2);
    return new Promise<ShotResult>((resolve) => {
      const timer = setTimeout(() => {
        pending.current.delete(id);
        resolve({ ok: false, error: "The page took too long to capture" });
      }, SHOT_TIMEOUT_MS);
      pending.current.set(id, (r) => {
        clearTimeout(timer);
        resolve(r);
      });
      if (!send({ cmd: "screenshot", id })) {
        clearTimeout(timer);
        pending.current.delete(id);
        resolve({ ok: false, error: "The page isn't ready" });
      }
    });
  }, [send]);

  const inspect = useCallback(
    (on: boolean, shot: boolean) => {
      if (send({ cmd: "inspect", on, shot })) setInspecting(on);
    },
    [send],
  );

  const clear = useCallback(() => setEntries([]), []);

  /** Back / forward inside the page (its own session history). */
  const navigate = useCallback((dir: "back" | "forward") => send({ cmd: "history", dir }), [send]);

  return { iframeRef, frameSrc, proxyBase: session?.base ?? "", frameReady, blocked, tools, simulated: !!session?.simulated, entries, clear, inspecting, inspect, screenshot, navigate, onFrameLoad, canBack: history.canBack, canForward: history.canForward };
}
