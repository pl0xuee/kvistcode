import { BellRing } from "lucide-react";
import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { notifyProblem } from "@/lib/server/browser/notify";
import { askBrowserNotify, browserNotifyState, onBrowserNotifyState } from "@/lib/server/notifications";
import { SettingRow } from "./SettingRow";

/**
 * Settings → Notifications in the desktop UI served by kvistcode-server: whether this browser lets
 * the page show notifications, and the button that asks it.
 */
export function BrowserNotifyRow() {
  const [state, setState] = useState(browserNotifyState);
  useEffect(() => {
    const sync = () => setState(browserNotifyState());
    const off = onBrowserNotifyState(sync);
    // Changed in the browser's site settings while away from this tab.
    document.addEventListener("visibilitychange", sync);
    return () => {
      off();
      document.removeEventListener("visibilitychange", sync);
    };
  }, []);

  const description =
    state === "granted" ? "This browser shows Kvistcode's notifications while this tab is open." : notifyProblem(state);
  return (
    <SettingRow title="This browser" description={description} className="py-3 pl-8">
      {state === "granted" ? (
        <span className="text-caption text-ok">Allowed</span>
      ) : state === "default" ? (
        <Button size="sm" variant="secondary" onClick={() => void askBrowserNotify().then(setState)}>
          <BellRing /> Allow notifications
        </Button>
      ) : (
        <span className="text-caption text-muted">{state === "denied" ? "Blocked" : "Unavailable"}</span>
      )}
    </SettingRow>
  );
}
