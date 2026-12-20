import { useCallback, useEffect, useState } from "react";
import { useNow } from "@/hooks/useNow";
import { useVisibleInterval } from "@/hooks/useVisibleInterval";
import { isServerHost } from "@/lib/host";
import { serverStatus, type ServerStatus } from "@/lib/server/status";
import { serverStatusRows } from "@/lib/server/statusRows";
import { cn } from "@/lib/utils";
import { SettingGroup } from "./SettingRow";

/**
 * Settings → About on kvistcode-server: the server at a glance (what `kvistcode-server --status`
 * prints). Not shown in the desktop app, nor when the server doesn't answer.
 */
export function ServerCard({ className }: { className?: string }) {
  const [status, setStatus] = useState<ServerStatus | null>(null);
  const now = useNow();
  // A failed first load hides the card (the desktop app, an older server); a failed refresh keeps what it showed.
  const load = useCallback(() => {
    serverStatus().then(setStatus, () => {});
  }, []);
  useEffect(() => {
    if (isServerHost()) load();
  }, [load]);
  useVisibleInterval(load, 30_000, !!status);
  if (!status) return null;

  return (
    <SettingGroup title="Server" description={`kvistcode-server ${status.version}`} className={className}>
      <dl className="grid grid-cols-[minmax(120px,max-content)_1fr] gap-x-6 gap-y-2 px-4 py-3.5 text-caption">
        {serverStatusRows(status, now).map((r) => (
          <div key={r.label} className="contents">
            <dt className="text-steel">{r.label}</dt>
            <dd className={cn("min-w-0 break-words", r.note ? "text-warn" : "text-muted")}>{r.value}</dd>
          </div>
        ))}
      </dl>
    </SettingGroup>
  );
}
