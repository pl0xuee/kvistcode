import { useServerUpdate } from "@/lib/server/browser/updates";
import { Button } from "../ui/button";
import { SettingRow } from "./SettingRow";
import { useGuardedInstall } from "./useGuardedInstall";

/** Settings → Updates in the desktop UI served by kvistcode-server: the server's own automatic updates. */
export function ServerAutoUpdateRow() {
  const u = useServerUpdate();
  const guarded = useGuardedInstall();
  if (!u) return null;
  let state: string;
  if (u.phase === "waiting") {
    state = `${u.installed ?? "The update"} is installed. The server restarts when ${u.waitingOn === 1 ? "1 agent finishes" : `${u.waitingOn} agents finish`}.`;
  } else if (u.phase === "downloading") state = "Downloading the update…";
  else if (u.auto) state = "Updates install by themselves when no agent is working.";
  else state = "Automatic updates are off (the server runs with --no-auto-update).";
  return (
    <SettingRow title="Automatic updates" description={u.error && u.phase === "idle" ? u.error : state}>
      {guarded.dialog}
      {u.phase === "waiting" && u.waitingOn > 0 && (
        <Button size="sm" variant="secondary" onClick={guarded.request}>
          Restart now
        </Button>
      )}
      <span className="text-caption text-muted">{u.auto ? "On" : "Off"}</span>
    </SettingRow>
  );
}
