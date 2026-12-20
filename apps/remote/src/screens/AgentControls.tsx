/**
 * Owner controls for one agent: session settings (mode / model / effort, as
 * advertised by each provider), switching accounts, and lifecycle actions.
 */
import { memo, useEffect, useRef, useState, type ReactNode } from "react";
import { AccountDot } from "@/components/Identity";
import { Icon, Spinner } from "@/components/Icon";
import { Sheet } from "@/components/Sheet";
import { Button } from "@/components/ui";
import { cn } from "@/lib/cn";
import { confirmAction } from "@/lib/confirm";
import { navigate } from "@/lib/router";
import { choiceName, modelName, onOff, unlistedModelHint, visibleOptions } from "@/lib/config";
import { plainConfigOptions } from "@shared/permissionModes";
import { cancelTurn, resumeAgent, setArchived, setConfigOption, stopAgent, switchAccount } from "@/lib/controller";
import { accountNote, isBusy, isResumable, safeColor } from "@/lib/meta";
import { confirmDeleteAgent } from "@/lib/removeAgents";
import { choiceHint, optionNote, switchNeedsNote } from "@/lib/modelGuide";
import { accountProblem } from "@/lib/newAgent";
import { useStore } from "@/lib/store";
import type { Agent, ConfigOption, RemoteAccount } from "@/lib/types";
import { hw } from "@/lib/host";

/** Same-provider accounts the agent could switch to. */
export function switchableAccounts(agent: Agent, accounts: Record<string, RemoteAccount>): RemoteAccount[] {
  return Object.values(accounts).filter((a) => a.provider === agent.provider);
}

/** How the agent may act (Auto, Ask first, …) first, then the rest in the provider's order, as on the desktop app. */
export function modeFirst(options: ConfigOption[]): ConfigOption[] {
  const mode = (o: ConfigOption) => o.category === "mode" || o.id === "mode";
  return [...options.filter(mode), ...options.filter((o) => !mode(o))];
}

/** Which sides of a horizontal scroller have more to scroll to (for an edge fade). */
export function useScrollEdges(active: boolean) {
  const ref = useRef<HTMLDivElement>(null);
  const [edges, setEdges] = useState({ left: false, right: false });
  useEffect(() => {
    const el = ref.current;
    if (!el || !active) return;
    const update = () => {
      const left = el.scrollLeft > 4;
      const right = el.scrollLeft + el.clientWidth < el.scrollWidth - 4;
      setEdges((cur) => (cur.left === left && cur.right === right ? cur : { left, right }));
    };
    update();
    el.addEventListener("scroll", update, { passive: true });
    const ro = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(update);
    ro?.observe(el);
    if (el.firstElementChild) ro?.observe(el.firstElementChild);
    return () => {
      el.removeEventListener("scroll", update);
      ro?.disconnect();
    };
  }, [active]);
  return { ref, edges };
}

/** Header strip: one chip per session option, plus a running sub-agents badge. */
export const SettingsChips = memo(function SettingsChips({
  agent,
  onPick,
  inline = false,
  lead,
}: {
  agent: Agent;
  onPick: (optionId: string) => void;
  /** In the message box's bottom row, as on the desktop app (headless server's wide layout). */
  inline?: boolean;
  /** A chip that leads the row (the PR), so the header keeps a single row of chips. */
  lead?: ReactNode;
}) {
  const options = modeFirst(visibleOptions(plainConfigOptions(agent)));
  const busy = useStore((s) => s.busy);
  const shown = options.length > 0 || (!inline && !!lead);
  const { ref, edges } = useScrollEdges(shown && !inline);
  if (!shown) return null;
  if (inline) {
    return (
      <div className="flex min-w-0 items-center gap-0.5 overflow-hidden">
        {options.map((o) => {
          const saving = !!busy[`config:${agent.id}:${o.id}`];
          const toggle = onOff(o);
          const cls = "inline-flex h-7 shrink-0 items-center gap-1 rounded-md px-2 text-caption text-muted hover:bg-raised hover:text-fg";
          if (toggle) {
            const on = o.currentValue === toggle.on;
            return (
              <button
                key={o.id}
                type="button"
                aria-pressed={on}
                disabled={saving}
                onClick={() => void setConfigOption(agent.id, o.id, on ? toggle.off : toggle.on)}
                className={cn(cls, on && "text-accent")}
              >
                {saving ? <Spinner size={11} /> : <span className={cn("h-1.5 w-1.5 rounded-full", on ? "bg-accent" : "bg-line-strong")} aria-hidden />}
                {o.name}
              </button>
            );
          }
          return (
            <button key={o.id} type="button" onClick={() => onPick(o.id)} aria-haspopup="dialog" aria-label={`${o.name}: ${choiceName(o)}`} title={o.name} className={cls}>
              <span className="max-w-[10rem] truncate">{choiceName(o)}</span>
              {saving ? <Spinner size={11} /> : <Icon name="chevronDown" size={13} className="text-steel" />}
            </button>
          );
        })}
      </div>
    );
  }
  return (
    // Landscape phones: vertical space is precious; the settings stay in the details sheet.
    // The edge fades say there are more chips to scroll to.
    <div
      ref={ref}
      className={cn(
        "scroll-x border-t border-line/60 [@media(orientation:landscape)_and_(max-height:500px)]:hidden",
        edges.left && edges.right ? "fade-x" : edges.right ? "fade-x-end" : edges.left ? "fade-x-start" : "",
      )}
    >
      <div className="mx-auto flex w-max min-w-full max-w-none items-center gap-1.5 px-safe py-1.5 md:w-full md:max-w-[860px]">
        {lead}
        {lead && options.length > 0 && <span aria-hidden className="mx-0.5 h-4 w-px shrink-0 bg-line-strong" />}
        {options.map((o) => {
          const saving = !!busy[`config:${agent.id}:${o.id}`];
          const toggle = onOff(o);
          if (toggle) {
            const on = o.currentValue === toggle.on;
            return (
              <button
                key={o.id}
                type="button"
                aria-pressed={on}
                disabled={saving}
                onClick={() => void setConfigOption(agent.id, o.id, on ? toggle.off : toggle.on)}
                className={cn(
                  "press hit relative inline-flex h-8 shrink-0 items-center gap-1.5 rounded-full border px-3 text-caption disabled:opacity-100",
                  on ? "border-accent/50 bg-accent/10 font-medium text-accent" : "border-line-strong bg-card text-steel",
                )}
              >
                {saving ? <Spinner size={12} /> : <span className={cn("h-1.5 w-1.5 rounded-full", on ? "bg-accent" : "bg-line-strong")} aria-hidden />}
                {o.name}
              </button>
            );
          }
          return (
            <button
              key={o.id}
              type="button"
              onClick={() => onPick(o.id)}
              aria-haspopup="dialog"
              className="press hit relative inline-flex h-8 shrink-0 items-center gap-1 rounded-full border border-line-strong bg-card pr-2 pl-3 text-caption"
            >
              <span className="text-steel">{o.name}</span>
              <span className="max-w-[9rem] truncate font-medium text-fg">{choiceName(o)}</span>
              {saving ? <Spinner size={12} className="ml-0.5 text-steel" /> : <Icon name="chevronDown" size={14} className="text-steel" />}
            </button>
          );
        })}
      </div>
    </div>
  );
});

/** Pick a value for one session option. */
export function OptionSheet({ agent, optionId, onClose }: { agent: Agent; optionId: string | null; onClose: () => void }) {
  // Keep the last option's id (not the object: plainConfigOptions builds a new one on every
  // render, so comparing objects re-rendered forever) so the sheet keeps its content while it closes.
  const [shownId, setShownId] = useState(optionId);
  if (optionId && optionId !== shownId) setShownId(optionId);
  const options = plainConfigOptions(agent);
  const option = options.find((o) => o.id === optionId) ?? null;
  const o = option ?? options.find((x) => x.id === shownId) ?? null;
  return (
    <Sheet open={!!option} onClose={onClose} title={o?.name ?? "Setting"} description="Applies to this agent's session">
      {o && (
        <div className="space-y-1.5" role="radiogroup" aria-label={o.name}>
          {o.options.map((c) => {
            const selected = c.value === o.currentValue;
            return (
                <button
                  key={c.value}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  onClick={() => {
                    onClose();
                    if (selected) return;
                    if (!switchNeedsNote(agent, o, c.value)) {
                      void setConfigOption(agent.id, o.id, c.value);
                      return;
                    }
                    // A new model re-reads the whole conversation once, which is dear on a long one.
                    void confirmAction({
                      title: "Switch model now?",
                      body: `This conversation is about ${Math.round((agent.contextUsed ?? 0) / 1000)}k tokens long. The new model has to read all of it again, which costs more than a normal message. Switching at a natural break, or after /compact, is cheaper.`,
                      confirmLabel: "Switch anyway",
                    }).then((ok) => ok && setConfigOption(agent.id, o.id, c.value));
                  }}
                  className={cn(
                    "press flex min-h-14 w-full items-center gap-3 rounded-2xl border px-4 py-2.5 text-left",
                    selected ? "border-accent/50 bg-accent/10" : "border-line bg-card",
                  )}
                >
                  <span className="min-w-0 flex-1">
                    <span className="block text-page font-medium text-fg">{modelName(c.name, c.value)}</span>
                    {(c.description || choiceHint(agent, o, c.value) || unlistedModelHint(c.name, c.value)) && (
                      <span className="mt-0.5 line-clamp-2 text-body text-muted">
                        {c.description || choiceHint(agent, o, c.value) || unlistedModelHint(c.name, c.value)}
                      </span>
                    )}
                  </span>
                  {selected && <Icon name="check" size={18} strokeWidth={2.4} className="shrink-0 text-accent" />}
                </button>
            );
          })}
          {optionNote(agent, o) && <p className="px-1 pt-1 text-caption text-steel">{optionNote(agent, o)}</p>}
        </div>
      )}
    </Sheet>
  );
}

/** Move the agent to another account of the same provider (e.g. after a rate limit). */
export function AccountSheet({ agent, open, onClose }: { agent: Agent; open: boolean; onClose: () => void }) {
  const accounts = useStore((s) => s.accounts);
  const switching = useStore((s) => !!s.busy[`account:${agent.id}`]);
  const list = switchableAccounts(agent, accounts);
  return (
    <Sheet
      open={open}
      onClose={onClose}
      title="Switch account"
      description={agent.rateLimited ? "This account hit its rate limit. The session continues on the account you pick." : "The session continues on the account you pick."}
    >
      {list.length <= 1 ? (
        <p className="py-2 text-copy text-muted">{hw("There's no other account for this provider. Add one in Kvistcode on your computer.")}</p>
      ) : (
        <div className="space-y-1.5" role="radiogroup" aria-label="Accounts">
          {list.map((a) => {
            const current = a.id === agent.accountId;
            return (
                <button
                  key={a.id}
                  type="button"
                  role="radio"
                  aria-checked={current}
                  disabled={current || switching}
                  onClick={async () => {
                    if (await switchAccount(agent.id, a.id)) onClose();
                  }}
                  className={cn(
                    "press flex min-h-14 w-full items-center gap-3 rounded-2xl border px-4 py-2.5 text-left disabled:opacity-100",
                    current ? "border-accent/50 bg-accent/10" : "border-line bg-card",
                  )}
                >
                  <AccountDot color={safeColor(a.color)} size={10} />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-page font-medium text-fg">{a.name}</span>
                    {accountProblem(a) ? (
                      <span className="block text-caption text-warn">{accountProblem(a)}</span>
                    ) : (
                      accountNote(a) && <span className="block truncate text-body text-muted">{accountNote(a)}</span>
                    )}
                  </span>
                  {current ? (
                    <span className="shrink-0 text-caption font-medium text-accent">Current</span>
                  ) : switching ? (
                    <Spinner size={16} className="shrink-0 text-steel" />
                  ) : (
                    <Icon name="chevronRight" size={18} className="shrink-0 text-steel" />
                  )}
                </button>
            );
          })}
        </div>
      )}
    </Sheet>
  );
}

/** Settings rows and lifecycle buttons at the top of the agent's details sheet. */
export function AgentActions({
  agent,
  onClose,
  onPickOption,
  onSwitchAccount,
  onAddAgents,
  onRename,
  onShare,
}: {
  agent: Agent;
  onClose: () => void;
  onPickOption: (optionId: string) => void;
  onSwitchAccount: () => void;
  onAddAgents?: () => void;
  /** Present when this device may rename the agent / create share links. */
  onRename?: () => void;
  onShare?: () => void;
}) {
  const accounts = useStore((s) => s.accounts);
  const busy = useStore((s) => s.busy);
  const options = visibleOptions(plainConfigOptions(agent));
  const canSwitch = switchableAccounts(agent, accounts).length > 1;
  const running = agent.running && agent.status !== "stopped";
  const working = isBusy(agent.status);
  const resumable = isResumable(agent.status);
  const run = (fn: () => unknown) => () => {
    onClose();
    void fn();
  };

  return (
    <div className="space-y-3">
      {(options.length > 0 || canSwitch) && (
        <div className="overflow-hidden rounded-2xl border border-line bg-card">
          {options.map((o, i) => (
            <button
              key={o.id}
              type="button"
              onClick={() => onPickOption(o.id)}
              className={cn("press-row flex min-h-12 w-full items-center gap-3 px-4 text-left", i > 0 && "border-t border-line/70")}
            >
              <span className="flex-1 text-copy text-fg">{o.name}</span>
              <span className="max-w-[50%] truncate text-copy text-muted">{choiceName(o)}</span>
              <Icon name="chevronRight" size={16} className="shrink-0 text-steel" />
            </button>
          ))}
          {canSwitch && (
            <button
              type="button"
              onClick={onSwitchAccount}
              className={cn("press-row flex min-h-12 w-full items-center gap-3 px-4 text-left", options.length > 0 && "border-t border-line/70")}
            >
              <span className="flex-1 text-copy text-fg">Account</span>
              <span className="max-w-[50%] truncate text-copy text-muted">{accounts[agent.accountId ?? ""]?.name ?? "Switch"}</span>
              <Icon name="chevronRight" size={16} className="shrink-0 text-steel" />
            </button>
          )}
        </div>
      )}
      <Button
        variant="secondary"
        icon="file"
        className="w-full"
        onClick={() => {
          onClose();
          navigate({ name: "review", agentId: agent.id });
        }}
      >
        Review changes
      </Button>
      {onAddAgents && (
        <Button variant="secondary" icon="plus" className="w-full" onClick={onAddAgents}>
          Add agents
        </Button>
      )}
      {(onRename || onShare) && (
        // Side by side from 375px; on a narrower phone "Share live view" doesn't fit half the width.
        <div className={cn("grid gap-2", onRename && onShare && "min-[375px]:grid-cols-2")}>
          {onRename && (
            <Button variant="secondary" icon="pencil" onClick={onRename}>
              Rename
            </Button>
          )}
          {onShare && (
            <Button variant="secondary" icon="link" onClick={onShare}>
              Share live view
            </Button>
          )}
        </div>
      )}
      <div className="grid grid-cols-2 gap-2">
        {resumable && (
          <Button variant="primary" icon="play" loading={!!busy[`resume:${agent.id}`]} onClick={run(() => resumeAgent(agent.id))}>
            Resume
          </Button>
        )}
        {working && (
          <Button variant="secondary" icon="stop" loading={!!busy[`cancel:${agent.id}`]} onClick={run(() => cancelTurn(agent.id))}>
            Cancel turn
          </Button>
        )}
        {running && (
          <Button
            variant="danger"
            icon="power"
            loading={!!busy[`stop:${agent.id}`]}
            onClick={run(async () => {
              const ok = await confirmAction({
                title: "Stop this agent?",
                body: "This ends the agent's process. The conversation is kept and you can resume it later.",
                confirmLabel: "Stop agent",
                destructive: true,
              });
              if (ok) await stopAgent(agent.id);
            })}
          >
            Stop agent
          </Button>
        )}
        <Button variant="secondary" icon="archive" onClick={run(() => setArchived(agent.id, !agent.archived))}>
          {agent.archived ? "Unarchive" : "Archive"}
        </Button>
        <Button variant="danger" icon="trash" loading={!!busy[`delete:${agent.id}`]} onClick={run(() => confirmDeleteAgent(agent))}>
          Delete
        </Button>
      </div>
      {running && (
        <p className="px-1 text-caption text-steel">
          {working ? "Cancel ends this turn. " : ""}Stop ends the agent's process; you can resume the session later.
        </p>
      )}
    </div>
  );
}
