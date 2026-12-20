import { useEffect, useRef, useState } from "react";
import { copyText } from "@/lib/clipboard";
import { cn } from "@/lib/cn";
import { SHARE_HOURS, createShareLink, renameAgent, revokeShareLink, useCan, type ShareLink } from "@/lib/commands";
import { pushToast } from "@/lib/controller";
import { useStore } from "@/lib/store";
import type { Agent } from "@/lib/types";
import { Sheet } from "./Sheet";
import { Button } from "./ui";
import { hw } from "@/lib/host";
import { clockLabel } from "@/lib/resumes";

/** The longest name the field takes (the desktop trims longer ones in its lists anyway). */
const MAX_TITLE = 120;

/** "Rename…": the agent's name, selected, ready to type over. */
export function RenameSheet({ agent, open, onClose }: { agent: Agent; open: boolean; onClose: () => void }) {
  const busy = useStore((s) => !!s.busy[`rename:${agent.id}`]);
  const [title, setTitle] = useState(agent.title);
  const field = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (!open) return;
    setTitle(agent.title);
    // Once the sheet has settled, so iOS raises the keyboard.
    const t = setTimeout(() => {
      field.current?.focus({ preventScroll: true });
      field.current?.select();
    }, 150);
    return () => clearTimeout(t);
    // Only when it opens: a title arriving while you type mustn't replace what you typed.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);
  const next = title.trim();
  const ready = !!next && next !== agent.title;
  return (
    <Sheet open={open} onClose={onClose} title="Rename agent">
      <form
        className="space-y-3"
        onSubmit={async (e) => {
          e.preventDefault();
          if (ready && (await renameAgent(agent.id, next))) onClose();
        }}
      >
        <label htmlFor="rename-agent" className="sr-only">
          Name
        </label>
        <input
          id="rename-agent"
          ref={field}
          value={title}
          maxLength={MAX_TITLE}
          onChange={(e) => setTitle(e.currentTarget.value)}
          autoComplete="off"
          enterKeyHint="done"
          className="block h-12 w-full rounded-xl border border-line-strong bg-card px-3.5 text-[16px] text-fg outline-none focus:border-accent/60"
        />
        <div className="grid grid-cols-2 gap-2 pt-1">
          <Button variant="secondary" size="lg" onClick={onClose}>
            Cancel
          </Button>
          <Button type="submit" variant="primary" size="lg" disabled={!ready} loading={busy}>
            Rename
          </Button>
        </div>
      </form>
    </Sheet>
  );
}

const canShareNatively = () => typeof navigator !== "undefined" && typeof navigator.share === "function";

/**
 * "Share live view…": a read-only link that shows this agent's conversation as it happens. Pick how long it
 * works, create it, then share or copy it. The link is only ever shown here, right after it's made.
 */
export function ShareSheet({ agent, open, onClose }: { agent: Agent; open: boolean; onClose: () => void }) {
  const creating = useStore((s) => !!s.busy[`share:${agent.id}`]);
  const canRevoke = useCan("revoke_share_link");
  const [hours, setHours] = useState(24);
  const [link, setLink] = useState<ShareLink | null>(null);
  const revoking = useStore((s) => (link ? !!s.busy[`share-revoke:${link.id}`] : false));
  // A fresh start each time it opens: an old link's address isn't kept anywhere.
  useEffect(() => {
    if (open) setLink(null);
  }, [open]);

  const url = link?.url ?? "";
  const copy = async () => {
    const ok = await copyText(url);
    pushToast({ tone: ok ? "ok" : "err", title: ok ? "Link copied" : "Couldn't copy the link", body: ok ? null : "Press and hold the link to copy it.", agentId: null, reason: null, duration: 3_000 });
  };
  const share = async () => {
    try {
      await navigator.share({ title: agent.title, url });
    } catch (e) {
      // Closing the share sheet isn't a failure; anything else falls back to copying.
      if ((e as Error)?.name !== "AbortError") await copy();
    }
  };

  return (
    <Sheet open={open} onClose={onClose} title="Share live view" description={agent.title}>
      {!link ? (
        <div className="space-y-4">
          <p className="text-[14px] leading-5 text-muted">
            Anyone with the link can watch this agent's messages as they come in. They can't see files, diffs or command output, and can't change anything.
          </p>
          <div>
            <p id="share-hours" className="mb-1.5 text-[13px] font-medium text-muted">
              Link works for
            </p>
            <div role="radiogroup" aria-labelledby="share-hours" className="grid grid-cols-3 gap-1 rounded-xl border border-line bg-panel p-1">
              {SHARE_HOURS.map((o) => (
                <button
                  key={o.hours}
                  type="button"
                  role="radio"
                  aria-checked={o.hours === hours}
                  onClick={() => setHours(o.hours)}
                  className={cn(
                    "press h-11 min-w-0 truncate rounded-lg px-2 text-[13.5px] font-medium",
                    o.hours === hours ? "bg-fg/12 font-semibold text-fg shadow-[inset_0_0_0_1px_color-mix(in_srgb,var(--text-1)_20%,transparent)]" : "text-muted",
                  )}
                >
                  {o.label}
                </button>
              ))}
            </div>
          </div>
          <Button
            variant="primary"
            size="lg"
            icon="link"
            className="w-full"
            loading={creating}
            onClick={async () => setLink(await createShareLink(agent.id, hours))}
          >
            Create link
          </Button>
        </div>
      ) : (
        <div className="space-y-3">
          <p className="selectable rounded-xl border border-line bg-code px-3.5 py-3 font-mono text-[13px] leading-5 break-all text-fg">{url}</p>
          <p className="px-0.5 text-[13px] leading-5 text-steel">
            Works until {clockLabel(link.expiresAt)}, or until the agent is archived or deleted.
          </p>
          <div className={cn("grid gap-2", canShareNatively() && "grid-cols-2")}>
            {canShareNatively() && (
              <Button variant="primary" size="lg" icon="arrowUpRight" onClick={() => void share()}>
                Share…
              </Button>
            )}
            <Button variant={canShareNatively() ? "secondary" : "primary"} size="lg" icon="copy" onClick={() => void copy()}>
              Copy link
            </Button>
          </div>
          {canRevoke ? (
            <Button
              variant="ghost"
              className="w-full"
              loading={revoking}
              onClick={async () => {
                if (await revokeShareLink(link.id)) onClose();
              }}
            >
              Turn off this link
            </Button>
          ) : (
            <p className="px-0.5 text-[12.5px] leading-5 text-steel">{hw("You can turn it off in Kvistcode on your computer.")}</p>
          )}
        </div>
      )}
    </Sheet>
  );
}
