import { Icon } from "@/components/Icon";
import { Button } from "@/components/ui";
import { holdReach, holdText, holdTitle, raiseLabel, raiseSteps, SUBSCRIPTION_HOLD_HINT, type HoldChoice, type HoldLike } from "@/lib/budgetHold";
import { confirmAction } from "@/lib/confirm";
import { plural } from "@/lib/format";
import { resolveBudgetHold } from "@/lib/phoneActions";
import { useCostIsEquivalent } from "@/lib/selectors";
import { useStore } from "@/lib/store";
import type { Agent } from "@/lib/types";

/**
 * An agent held at a limit: what happened, and the ways to go on (raise the limit, continue for one turn, stop).
 * Written from the hold's own fields, so a kind of limit this app has no wording for still reads sensibly. The
 * agent screen's dock shows one raise step; the Needs-you card has room for two.
 */
export function HoldBody({ agent, hold, compact, onContinued }: { agent: Agent; hold: HoldLike; compact?: boolean; onContinued?: () => void }) {
  const busy = useStore((s) => !!s.busy[`budget:${agent.id}`]);
  const queued = agent.queuedPrompts ?? 0;
  const [first, second] = raiseSteps(hold);
  const reach = holdReach(hold, agent.projectPath);
  const equivalent = useCostIsEquivalent(agent);

  const choose = async (choice: HoldChoice) => {
    if (choice.action === "stop" && queued > 0) {
      const ok = await confirmAction({
        title: "Stop this agent?",
        body: `${plural(queued, "queued message")} will be dropped.`,
        confirmLabel: "Stop",
        destructive: true,
      });
      if (!ok) return;
    }
    const taken = await resolveBudgetHold(agent.id, choice);
    // Nothing queued to run: the next step is yours, so go to the conversation.
    if (taken && choice.action === "continue_once" && queued === 0) onContinued?.();
  };

  return (
    <div className="space-y-3">
      <div className="flex items-start gap-3">
        <span className="mt-0.5 inline-flex h-8 w-8 shrink-0 items-center justify-center rounded-lg border border-warn/40 bg-warn/15 text-warn">
          <Icon name="gauge" size={17} />
        </span>
        <div className="min-w-0 flex-1">
          <p className="text-copy font-semibold text-fg">{holdTitle(hold)}</p>
          <p className="mt-0.5 text-body break-words text-muted">
            {holdText(hold, equivalent)} It finished its turn first, so nothing was cut off.
            {queued > 0 && ` ${plural(queued, "queued message")} ${queued === 1 ? "is" : "are"} waiting.`}
          </p>
          {hold.metric === "cost" && equivalent && <p className="mt-1 text-caption text-steel">{SUBSCRIPTION_HOLD_HINT}</p>}
          {reach && <p className="mt-1 text-caption text-steel">{reach}</p>}
        </div>
      </div>
      <div className="space-y-2">
        {/* The two raise steps sit side by side only where "Raise by 10 turns" fits half the width: not on a phone. */}
        <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,13rem),1fr))] gap-2">
          <Button size="md" variant="warn" icon="arrowUp" disabled={busy} onClick={() => void choose({ action: "raise", by: first })}>
            Raise by {raiseLabel(hold, first)}
          </Button>
          {!compact && (
            <Button size="md" variant="secondary" disabled={busy} onClick={() => void choose({ action: "raise", by: second })}>
              Raise by {raiseLabel(hold, second)}
            </Button>
          )}
        </div>
        {/* "Continue once" gets the wider column so it fits on a 360px phone; "Stop" needs little room. */}
        <div className="grid grid-cols-[3fr_2fr] gap-2">
          <Button size="md" variant="secondary" icon="play" disabled={busy} onClick={() => void choose({ action: "continue_once" })}>
            Continue once
          </Button>
          <Button size="md" variant="ghost" icon="stop" disabled={busy} onClick={() => void choose({ action: "stop" })}>
            Stop
          </Button>
        </div>
      </div>
    </div>
  );
}
