// Settings → "Send test": a browser notification here, and the phone push test (ntfy) on the
// server, which sends it (a typed address needs a browser paired with full access).

import { browserNotifyState, showBrowserNotification, type BrowserNotifyState } from "../notifications";
import { browserCommand, callServer } from "../transport";

/** Why this page can't show notifications, in a sentence; null when it can. */
export function notifyProblem(state: BrowserNotifyState): string | null {
  switch (state) {
    case "granted":
      return null;
    case "default":
      return "This browser hasn't allowed notifications yet. Use Allow notifications in Settings → Notifications.";
    case "denied":
      return "Notifications are blocked for this page. Allow them in your browser's site settings.";
    case "insecure":
      return "Browsers show notifications only on https or localhost. Open Kvistcode over https to get them.";
    case "unsupported":
      return "This browser can't show notifications.";
  }
}

browserCommand("test_notification", async (args) => {
  const ntfyUrl = typeof args.ntfyUrl === "string" ? args.ntfyUrl : null;
  const shown = showBrowserNotification({
    title: "Kvistcode",
    body: "Notifications are working. You'll hear from your fleet here.",
    tag: "kvistcode-test",
  });
  await callServer("test_notification", { ntfyUrl });
  // From the phone push row the push is what counts; from "Send test", the notification.
  if (!shown && !ntfyUrl) throw notifyProblem(browserNotifyState()) ?? "Couldn't show a notification.";
});
