/**
 * Rename, share, archive or delete without opening the agent: a menu for agent rows (a ⋯ button on hover or focus,
 * long-press on a phone, right-click on a computer) and for project headings ("Archive all agents",
 * "Delete all agents"). Owner only: share links never see any of it.
 */
import { useRef, useState, type MouseEvent, type PointerEvent, type ReactNode } from "react";
import { cn } from "@/lib/cn";
import { useCan } from "@/lib/commands";
import { setArchived, vibrate } from "@/lib/controller";
import { plural } from "@/lib/format";
import { planProjectAction } from "@/lib/projectActions";
import { confirmDeleteAgent, runProjectAction } from "@/lib/removeAgents";
import { useStore } from "@/lib/store";
import type { Agent } from "@/lib/types";
import { RenameSheet, ShareSheet } from "./AgentSheets";
import { Icon, type IconName } from "./Icon";
import { Sheet } from "./Sheet";

const LONG_PRESS_MS = 500;
const MOVE_PX = 10;

export interface MenuItem {
  label: string;
  icon: IconName;
  danger?: boolean;
  disabled?: boolean;
  hint?: string;
  run: () => unknown;
}

export function MenuSheet({
  open,
  onClose,
  title,
  description,
  items,
}: {
  open: boolean;
  onClose: () => void;
  title: string;
  description?: string;
  items: MenuItem[];
}) {
  return (
    <Sheet open={open} onClose={onClose} title={title} description={description}>
      <div className="overflow-hidden rounded-2xl border border-line bg-card">
        {items.map((it, i) => (
          <button
            key={it.label}
            type="button"
            disabled={it.disabled}
            onClick={() => {
              onClose();
              void it.run();
            }}
            className={cn(
              "press-row flex min-h-12 w-full items-center gap-3 px-4 text-left disabled:opacity-50",
              i > 0 && "border-t border-line/70",
              it.danger ? "text-err" : "text-fg",
            )}
          >
            <Icon name={it.icon} size={18} className="shrink-0" />
            <span className="flex-1 text-[14.5px]">{it.label}</span>
            {it.hint && <span className="text-[13px] text-steel tabular">{it.hint}</span>}
          </button>
        ))}
      </div>
    </Sheet>
  );
}

function AgentMenu({ agent, open, onClose }: { agent: Agent; open: boolean; onClose: () => void }) {
  const canRename = useCan("rename_agent");
  const canShare = useCan("create_share_link");
  const [sheet, setSheet] = useState<"rename" | "share" | null>(null);
  return (
    <>
      <MenuSheet
        open={open}
        onClose={onClose}
        title={agent.title}
        items={[
          ...(canRename ? [{ label: "Rename…", icon: "pencil" as const, run: () => setSheet("rename") }] : []),
          ...(canShare ? [{ label: "Share live view…", icon: "link" as const, run: () => setSheet("share") }] : []),
          { label: agent.archived ? "Unarchive" : "Archive", icon: "archive", run: () => setArchived(agent.id, !agent.archived) },
          { label: "Delete…", icon: "trash", danger: true, run: () => confirmDeleteAgent(agent) },
        ]}
      />
      {canRename && <RenameSheet agent={agent} open={sheet === "rename"} onClose={() => setSheet(null)} />}
      {canShare && <ShareSheet agent={agent} open={sheet === "share"} onClose={() => setSheet(null)} />}
    </>
  );
}

/**
 * Long-press (touch) and right-click open the menu; the tap that ends a long-press isn't a click.
 * `onOpen` gets the element the press started on.
 */
export function usePressMenu(onOpen: (target: Element | null) => void) {
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const start = useRef<{ x: number; y: number; target: Element | null } | null>(null);
  const fired = useRef(false);
  const cancel = () => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
    start.current = null;
  };
  const fire = (target: Element | null) => {
    cancel();
    fired.current = true;
    onOpen(target);
  };
  return {
    onPointerDown: (e: PointerEvent) => {
      fired.current = false;
      if (e.pointerType === "mouse" || e.button !== 0) return;
      const target = e.target instanceof Element ? e.target : null;
      start.current = { x: e.clientX, y: e.clientY, target };
      timer.current = setTimeout(() => {
        vibrate(10);
        fire(target);
      }, LONG_PRESS_MS);
    },
    onPointerMove: (e: PointerEvent) => {
      const s = start.current;
      if (s && Math.hypot(e.clientX - s.x, e.clientY - s.y) > MOVE_PX) cancel();
    },
    onPointerUp: cancel,
    onPointerCancel: cancel,
    // Android's long-press fires this too: one menu either way.
    onContextMenu: (e: MouseEvent) => {
      e.preventDefault();
      if (!fired.current) fire(e.target instanceof Element ? e.target : null);
    },
    onClickCapture: (e: MouseEvent) => {
      if (!fired.current) return;
      e.preventDefault();
      e.stopPropagation();
      fired.current = false;
    },
  };
}

/** Wraps an agent row so it can be archived or deleted from the list. */
export function AgentRowMenu({ agent, children, buttonClassName }: { agent: Agent; children: ReactNode; buttonClassName?: string }) {
  const owner = useStore((s) => s.session?.scope === "owner");
  const [open, setOpen] = useState(false);
  const press = usePressMenu(() => setOpen(true));
  if (!owner) return <>{children}</>;
  return (
    <>
      <div className="group/row relative [-webkit-touch-callout:none]" {...press}>
        {children}
        <button
          type="button"
          aria-label={`More for ${agent.title}`}
          aria-haspopup="dialog"
          onClick={() => setOpen(true)}
          className={cn(
            "absolute inline-flex items-center justify-center rounded-md text-muted opacity-0 hover:text-fg focus-visible:opacity-100 group-hover/row:opacity-100 group-focus-within/row:opacity-100 pointer-coarse:hidden",
            buttonClassName,
          )}
        >
          <Icon name="more" size={16} />
        </button>
      </div>
      {/* Outside the row: events from the (portalled) sheet must not reach its press handlers. */}
      <AgentMenu agent={agent} open={open} onClose={() => setOpen(false)} />
    </>
  );
}

/** ⋯ on a project heading: archive or delete the agents listed under it. */
export function ProjectMenu({ name, agents, className }: { name: string; agents: readonly Agent[]; className?: string }) {
  const owner = useStore((s) => s.session?.scope === "owner");
  const [open, setOpen] = useState(false);
  if (!owner || !agents.length) return null;
  const archive = planProjectAction(agents, "archive");
  const remove = planProjectAction(agents, "delete");
  const working = remove.working.length;
  return (
    <>
      <button
        type="button"
        aria-label={`More for ${name}`}
        aria-haspopup="dialog"
        onClick={() => setOpen(true)}
        className={cn("inline-flex shrink-0 items-center justify-center rounded-md text-steel hover:text-fg", className)}
      >
        <Icon name="more" size={16} />
      </button>
      <MenuSheet
        open={open}
        onClose={() => setOpen(false)}
        title={name}
        description={`${plural(agents.length, "agent")}${working ? ` · ${working} working, left alone` : ""}`}
        items={[
          {
            label: "Archive all agents",
            icon: "archive",
            hint: String(archive.targets.length),
            disabled: !archive.targets.length,
            run: () => runProjectAction("archive", name, agents),
          },
          {
            label: "Delete all agents…",
            icon: "trash",
            danger: true,
            hint: String(remove.targets.length),
            disabled: !remove.targets.length,
            run: () => runProjectAction("delete", name, agents),
          },
        ]}
      />
    </>
  );
}
