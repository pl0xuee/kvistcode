// Browser notifications for the desktop UI served by kvistcode-server: the page shows them itself
// (Notification API). Browsers allow them only on https or localhost, and only after the user
// says yes (Settings → Notifications → "Allow notifications").

export type BrowserNotifyState =
  /** Allowed: alerts show as notifications. */
  | "granted"
  /** Not asked yet. */
  | "default"
  /** Turned down; only the browser's site settings can change that. */
  | "denied"
  /** Plain http to another computer: browsers allow notifications on https or localhost only. */
  | "insecure"
  /** This browser has no notifications. */
  | "unsupported";

export function browserNotifyState(): BrowserNotifyState {
  if (typeof window === "undefined" || !("Notification" in window)) return "unsupported";
  if (!window.isSecureContext) return "insecure";
  return Notification.permission;
}

const listeners = new Set<() => void>();

export function onBrowserNotifyState(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

function changed() {
  for (const cb of [...listeners]) cb();
}

let watching = false;

/** Follows changes made in the browser's own site settings, where it can tell. */
function watchPermission() {
  if (watching || typeof navigator === "undefined" || !navigator.permissions?.query) return;
  watching = true;
  navigator.permissions
    .query({ name: "notifications" as PermissionName })
    .then((status) => status.addEventListener("change", changed))
    .catch(() => {});
}

/** Asks the browser for permission (must run from a click). Resolves with the new state. */
export async function askBrowserNotify(): Promise<BrowserNotifyState> {
  const state = browserNotifyState();
  if (state !== "default") return state;
  watchPermission();
  try {
    await Notification.requestPermission();
  } catch {
    // Older Safari: callback form only. The state below says what happened.
  }
  changed();
  return browserNotifyState();
}

const open = new Map<string, Notification>();

export interface BrowserToast {
  title: string;
  body: string;
  /** Replaces an earlier notification with the same tag (one per agent and reason). */
  tag?: string;
  /** A permission request: closed once it is answered. */
  requestId?: string | null;
  onClick?: () => void;
}

/** Shows a notification if the browser allows it; false when it can't. */
export function showBrowserNotification(t: BrowserToast): boolean {
  if (browserNotifyState() !== "granted") return false;
  watchPermission();
  let n: Notification;
  try {
    n = new Notification(t.title, {
      body: t.body,
      tag: t.tag,
      icon: `${import.meta.env.BASE_URL}kvistcode.svg`,
    });
  } catch {
    // Android Chrome: page notifications need a service worker. Sounds still play.
    return false;
  }
  const requestId = t.requestId ?? null;
  if (requestId) open.set(requestId, n);
  n.onclick = () => {
    window.focus();
    n.close();
    t.onClick?.();
  };
  n.onclose = () => {
    if (requestId && open.get(requestId) === n) open.delete(requestId);
  };
  return true;
}

/** Takes the notification for an answered permission request off the screen. */
export function closeBrowserNotification(requestId: string) {
  const n = open.get(requestId);
  if (!n) return;
  open.delete(requestId);
  n.close();
}
