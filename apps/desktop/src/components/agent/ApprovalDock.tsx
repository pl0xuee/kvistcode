import { ArrowUpRight, ChevronDown, MessageSquareX, ShieldAlert, Square } from "lucide-react";
import { useEffect, useState } from "react";
import { toast } from "sonner";
import { useIdentity } from "@/hooks/useIdentity";
import { useSingleKeys } from "@/hooks/useSingleKeys";
import { cancelTurn, respondPermission } from "@/lib/actions";
import { api } from "@/lib/api";
import { optionLabel, optionTooltip, sameAsCommand } from "@/lib/approvalWords";
import { planChoices, planTitle, primaryFirst } from "@/lib/planApproval";
import type { Agent, PermissionOption } from "@/lib/types";
import { cn, errorMessage } from "@/lib/utils";
import { usePermissionUi } from "@/store/permissionUi";
import { useUi } from "@/store/ui";
import { Button } from "../ui/button";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "../ui/menu";
import { Textarea } from "../ui/input";
import { Kbd } from "../ui/kbd";
import { Spinner } from "../ui/misc";
import { Tooltip } from "../ui/tooltip";
import { permissionKeyOptions, type PermissionItem } from "../timeline/usePermissionKeys";
import { insertIntoDraft } from "./drafts";

export interface DockChoice {
  option: PermissionOption;
  label: string;
  /** The provider's own wording, when the label says it differently. */
  tooltip: string | undefined;
  tone: "warn" | "secondary" | "danger";
  /** A shorter label for a narrow tile ("Approve"); the full one is then in the tooltip. */
  short?: string;
}

/** How many ways to approve a plan get their own button: the primary one and the adapter's next preference. */
const PLAN_BUTTONS = 2;

/**
 * The dock's answer buttons. For a plan: the primary way to approve first (the one the A key picks), the next
 * one as a secondary button (in a tile only the primary one), then "Keep planning", which isn't destructive;
 * the other ways to approve are in a menu (dockMore). For anything else: the agent's options in its order, in
 * the same words everywhere (lib/approvalWords).
 */
export function dockChoices(item: PermissionItem, compact = false): DockChoice[] {
  if (typeof item.plan === "string" && item.plan.length > 0) {
    const choices = planChoices(item);
    const approve = primaryFirst(choices).slice(0, compact ? 1 : PLAN_BUTTONS);
    return [
      ...approve.map((c, i): DockChoice => ({
        option: c.option,
        label: c.label,
        tooltip: c.hint,
        tone: i === 0 ? "warn" : "secondary",
        short: c.label.split(" · ")[0],
      })),
      ...(choices.keepPlanning
        ? [{ option: choices.keepPlanning, label: "Keep planning", tooltip: undefined, tone: "secondary" as const }]
        : []),
    ];
  }
  const always = item.options.filter((o) => o.kind === "allow_always").length;
  return item.options.map((o, i) => {
    const label = optionLabel(o, item.options);
    return {
      option: o,
      label,
      tooltip: optionTooltip(o, item.options),
      tone: o.kind === "reject_once" || o.kind === "reject_always" ? "danger" : i === 0 ? "warn" : "secondary",
      // "Always allow `pnpm prisma`" can't fit a narrow tile; its scope stays in the tooltip. Beside it,
      // "Allow" can only mean once.
      short:
        always !== 1
          ? undefined
          : o.kind === "allow_once"
            ? "Allow"
            : o.kind === "allow_always"
              ? /\bsession\b/i.test(label)
                ? "This session"
                : "Always"
              : undefined,
    };
  });
}

/** The ways to approve a plan that have no button of their own (dockChoices), for the dock's "More" menu. */
export function dockMore(item: PermissionItem, compact = false): DockChoice[] {
  if (typeof item.plan !== "string" || item.plan.length === 0) return [];
  return primaryFirst(planChoices(item))
    .slice(compact ? 1 : PLAN_BUTTONS)
    .map((c) => ({ option: c.option, label: c.label, tooltip: c.hint, tone: "secondary" }));
}

/**
 * The approval the agent is waiting on, as the "needs you" row of the pinned dock above the composer, so
 * you never have to scroll the conversation to find the card. It answers with the same actions as the
 * card in the timeline (`respondPermission`, the same option choice by kind); "Details" jumps to the full
 * card (command, diff, plan). Questions have their own row (PinnedQuestion).
 */
export function ApprovalSection({
  agent,
  item,
  focused = true,
  compact = false,
}: {
  agent: Agent;
  item: PermissionItem;
  focused?: boolean;
  /** A grid tile: short labels, the secondary actions as icons, and a second row rather than a cut-off label. */
  compact?: boolean;
}) {
  const identity = useIdentity(agent.provider, agent.customAgentId);
  const singleKeys = useSingleKeys();
  const [busy, setBusy] = useState<string | null>(null);
  const requestId = item.requestId;
  const reasonOpen = usePermissionUi((s) => Boolean(s.reasonOpen[requestId]));
  const setReasonOpen = (open: boolean) => usePermissionUi.getState().setReasonOpen(requestId, open);
  const reason = usePermissionUi((s) => s.reasonDraft[requestId] ?? "");
  const armed = usePermissionUi((s) => Boolean(s.armed[requestId]));

  // While docked, the approval keys (A / Y / D / N) act even if the full card has been scrolled away, and
  // the card in the timeline leaves the buttons to the dock.
  useEffect(() => {
    usePermissionUi.getState().setDocked(requestId, true);
    return () => usePermissionUi.getState().setDocked(requestId, false);
  }, [requestId]);

  const reveal = (itemId: string) => useUi.getState().revealItem(agent.id, itemId);

  const plan = typeof item.plan === "string" && item.plan.length > 0;
  const keyed = permissionKeyOptions(item);
  const { keepPlanning } = planChoices(item);
  const answer = async (o: PermissionOption) => {
    if (busy) return;
    setBusy(o.id);
    await respondPermission(agent.id, item, o);
    setBusy(null);
  };
  const setReason = (text: string) => usePermissionUi.getState().setReasonDraft(item.requestId, text);
  const denyWithReason = async () => {
    const text = reason.trim();
    const deny = plan ? keepPlanning : keyed.deny;
    if (!deny || !text || busy) return;
    setBusy(deny.id);
    if (!(await respondPermission(agent.id, item, deny))) {
      setBusy(null);
      return;
    }
    try {
      await api.sendPrompt(agent.id, text);
      setReason("");
      setReasonOpen(false);
    } catch (e) {
      // The request is answered, so this form is about to go: keep the note in the message box.
      insertIntoDraft(agent.id, text);
      setReason("");
      toast.error("Answered, but couldn't send your note", {
        description: `It is in the message box. ${errorMessage(e)}`,
      });
    } finally {
      setBusy(null);
    }
  };

  const choices = dockChoices(item, compact);
  const more = dockMore(item, compact);
  // The other ways to approve a plan go in a menu right after its approve buttons.
  const lastApprove = choices.filter((c) => c.option !== keepPlanning).length - 1;
  const moreMenu = more.length > 0 && (
    <DropdownMenu key="more">
      <DropdownMenuTrigger asChild>
        <Button
          size="icon-sm"
          variant="secondary"
          disabled={busy !== null}
          aria-label="More ways to approve"
          title="More ways to approve"
          className="shrink-0"
        >
          <ChevronDown />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start">
        {more.map((c) => (
          <DropdownMenuItem key={c.option.id} onSelect={() => void answer(c.option)}>
            {c.label}
          </DropdownMenuItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  );
  const hint = (o: PermissionOption): string | null => {
    if (!focused || !singleKeys) return null;
    if (keyed.allow?.id === o.id) return "A";
    if (keyed.always?.id === o.id) return "⇧A";
    if (keyed.deny?.id === o.id) return "D";
    return null;
  };
  const denyOption = plan ? keepPlanning : keyed.deny;

  return (
    <div role="group" aria-label={plan ? "Plan waiting for your approval" : "Approval needed"} data-approval-dock>
      <div className="flex items-start gap-3 px-3.5 pb-2.5 pt-3">
        <span className="mt-0.5 flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-warn/40 bg-warn/15 text-warn">
          <ShieldAlert className="h-4 w-4" />
        </span>
        <div className="min-w-0 flex-1">
          <div className="eyebrow text-warn">
            {plan ? `${identity.short} has a plan for you` : `${identity.short} needs your approval`}
          </div>
          <div
            className={cn(
              "truncate text-copy font-medium text-fg",
              !plan && item.toolKind === "execute" && "font-mono text-small",
            )}
            title={plan ? planTitle(item.plan ?? "") : (item.command ?? item.title)}
          >
            {plan ? planTitle(item.plan ?? "") : item.title}
          </div>
          {!plan && !compact && item.command && !sameAsCommand(item.title, item.command) && (
            <div className="mt-0.5 truncate font-mono text-meta text-steel" title={item.command}>
              ❯ {item.command}
            </div>
          )}
        </div>
        <Button
          size={compact ? "icon-sm" : "sm"}
          variant="ghost"
          onClick={() => reveal(item.id)}
          aria-label={plan ? "Show the full plan in the conversation" : "Show the full request in the conversation"}
          title={compact ? (plan ? "Review plan" : "Details") : undefined}
        >
          <ArrowUpRight />
          {!compact && (plan ? "Review plan" : "Details")}
        </Button>
      </div>
      <div
        className={cn(
          "flex items-center border-t border-warn/15 bg-base/30",
          // A tile wraps the row rather than cut a label short: the icons move down together.
          compact ? "@container/dock flex-wrap gap-1 px-2.5 py-2" : "flex-wrap gap-2 px-3.5 py-2.5",
        )}
      >
        {choices.map(({ option: o, label, tooltip, tone, short }, i) => {
          const allow = tone !== "danger";
          const k = compact ? null : hint(o);
          return [
            <Button
              key={o.id}
              size="sm"
              disabled={busy !== null}
              variant={tone}
              onClick={() => void answer(o)}
              title={compact ? [label, tooltip].filter(Boolean).join(": ") : tooltip}
              className={cn(!allow && !compact && "sm:ml-auto", compact && "min-w-0 max-w-full px-2")}
            >
              {busy === o.id ? <Spinner className="h-3.5 w-3.5 text-current" /> : null}
              {/* A narrow tile says just "Approve" or "Always"; the full label is in the tooltip. */}
              <span className={cn(compact && "truncate", compact && short && "@max-[440px]/dock:hidden")}>{label}</span>
              {compact && short && <span className="hidden @max-[440px]/dock:inline">{short}</span>}
              {k && <Kbd className="ml-0.5 border-current/50 bg-transparent text-current">{k}</Kbd>}
            </Button>,
            i === lastApprove && moreMenu,
          ];
        })}
        <div className={cn(compact ? "ml-auto flex shrink-0 items-center gap-1" : "contents")}>
          {denyOption && !reasonOpen && (
            <Button
              size={compact ? "icon-sm" : "sm"}
              variant="ghost"
              disabled={busy !== null}
              onClick={() => setReasonOpen(true)}
              aria-label={compact ? (plan ? "Give feedback" : "Deny with a note") : undefined}
              title={compact ? (plan ? "Give feedback…" : "Deny with a note…") : undefined}
            >
              <MessageSquareX />
              {!compact && (plan ? "Give feedback…" : "Deny with a note…")}
            </Button>
          )}
          <Tooltip content="Stop the whole turn instead of answering" shortcut={["Esc ×2"]}>
            <Button
              size={compact ? "icon-sm" : "sm"}
              variant="ghost"
              disabled={busy !== null}
              onClick={() => void cancelTurn(agent)}
              aria-label="Stop this turn"
              className={cn(!compact && "ml-auto")}
            >
              <Square className="!h-3 !w-3 fill-current" />
              {!compact && "Stop turn"}
            </Button>
          </Tooltip>
        </div>
      </div>
      {armed && keyed.always && (
        <div
          role="status"
          className="border-t border-warn/25 bg-warn/[0.12] px-3.5 py-2 text-caption font-medium text-warn"
        >
          Press <Kbd className="mx-0.5 border-warn/40 text-warn">⇧A</Kbd> again to confirm “{optionLabel(keyed.always, item.options)}”.
        </div>
      )}
      {reasonOpen && denyOption && (
        <form
          className="border-t border-warn/15 bg-base/40 px-3.5 py-2.5"
          onSubmit={(e) => {
            e.preventDefault();
            void denyWithReason();
          }}
        >
          <Textarea
            autoFocus
            aria-label={`Tell ${identity.short} what to do instead`}
            value={reason}
            onChange={(e) => setReason(e.target.value)}
            onKeyDown={(e) => {
              // Enter or Esc that ends an IME composition isn't for us (WebKit reports it as keyCode 229).
              if (e.nativeEvent.isComposing || e.keyCode === 229) return;
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                void denyWithReason();
              } else if (e.key === "Escape") {
                e.preventDefault();
                e.stopPropagation();
                setReasonOpen(false);
              }
            }}
            placeholder={`Tell ${identity.short} what to do instead…`}
            className="min-h-14"
          />
          <div className="mt-2 flex items-center justify-end gap-2">
            <span className="mr-auto text-micro text-steel">
              Declines this request, then sends your note as the next message.
            </span>
            <Button type="button" size="sm" variant="ghost" onClick={() => setReasonOpen(false)}>
              Cancel
            </Button>
            <Button type="submit" size="sm" variant={plan ? "warn" : "danger"} disabled={!reason.trim() || busy !== null}>
              {busy ? <Spinner className="h-3.5 w-3.5 text-current" /> : null}
              {plan ? "Keep planning" : "Deny and send"}
            </Button>
          </div>
        </form>
      )}
    </div>
  );
}
