import { useEffect, useState, useSyncExternalStore } from "react";
import { connectionState, onConnection, reconnectNow, type Connection } from "@/lib/server/transport";

/** How long the stream may be down before the banner shows (a server's heartbeat hiccup isn't news). */
const GRACE_MS = 2500;

function useConnection(): Connection {
  return useSyncExternalStore(onConnection, connectionState);
}

/**
 * A strip above the app while the browser can't reach kvistcode-server (it keeps retrying; the
 * view catches up by itself once it is back), or while the server restarts into an update.
 */
export function ConnectionBanner() {
  const connection = useConnection();
  const [shown, setShown] = useState(false);

  useEffect(() => {
    if (connection === "online") {
      setShown(false);
      return;
    }
    if (connection === "restarting") {
      setShown(true);
      return;
    }
    const t = setTimeout(() => setShown(true), GRACE_MS);
    return () => clearTimeout(t);
  }, [connection]);

  if (!shown || connection === "online") return null;
  return (
    <div
      role="status"
      className="flex h-[30px] shrink-0 items-center justify-center gap-3 border-b border-line bg-raised px-3 text-caption text-fg"
    >
      {connection === "restarting" ? (
        <span>The server is restarting into the update. This page reloads by itself.</span>
      ) : (
        <>
          <span className="h-2 w-2 shrink-0 rounded-full bg-warn" aria-hidden />
          <span>Can't reach the Kvistcode server. Trying again…</span>
          <button type="button" onClick={reconnectNow} className="text-accent hover:underline">
            Retry now
          </button>
        </>
      )}
    </div>
  );
}
