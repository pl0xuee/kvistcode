import { CircleDot, RefreshCw } from "lucide-react";
import { useEffect } from "react";
import { useGithubRemote } from "@/hooks/useGithubRemote";
import { cn } from "@/lib/utils";
import { issueCountLabel, useIssues } from "@/store/issues";
import { useUi } from "@/store/ui";
import { Button } from "../ui/button";
import { DropdownMenuItem } from "../ui/menu";
import { Spinner } from "../ui/misc";
import { Tooltip } from "../ui/tooltip";

/**
 * The project's open GitHub issues, in an agent's header: the count, and a click opens the list to give one to
 * this agent. Shown only for projects on GitHub. The count is read on mount and when the window comes back into
 * focus (at most every few minutes), never polled.
 */
export function IssuesButton({
  agentId,
  projectPath,
  size,
}: {
  agentId: string;
  projectPath: string;
  size: "icon" | "icon-sm";
}) {
  const github = useGithubRemote(projectPath) === true;
  const focused = useUi((s) => s.windowFocused);
  const count = useIssues((s) => s.counts[projectPath]);
  useEffect(() => {
    if (github && focused) void useIssues.getState().refresh(projectPath);
  }, [github, focused, projectPath]);
  if (!github) return null;
  const n = count ? issueCountLabel(count) : null;
  const tip = n === null ? "GitHub issues" : `GitHub issues · ${n} open`;
  return (
    <Tooltip content={tip}>
      <Button
        size={size}
        variant="ghost"
        aria-label={tip}
        onClick={() => useUi.getState().openIssues(projectPath, agentId)}
        className={cn("relative", n !== null && count!.count > 0 && "w-auto gap-1 px-1.5")}
      >
        <CircleDot />
        {n !== null && count!.count > 0 && <span className="text-meta tabular text-muted">{n}</span>}
      </Button>
    </Tooltip>
  );
}

/** The ⋯ menu's issue entries: open the list (with the count) and read it again from GitHub. */
export function IssuesMenuItems({ agentId, projectPath }: { agentId: string; projectPath: string }) {
  const github = useGithubRemote(projectPath) === true;
  const count = useIssues((s) => s.counts[projectPath]);
  const loading = useIssues((s) => !!s.loading[projectPath]);
  if (!github) return null;
  return (
    <>
      <DropdownMenuItem onSelect={() => useUi.getState().openIssues(projectPath, agentId)}>
        <CircleDot /> GitHub issues…
        {count && <span className="ml-auto pl-3 text-xs text-steel tabular">{issueCountLabel(count)} open</span>}
      </DropdownMenuItem>
      <DropdownMenuItem
        disabled={loading}
        onSelect={(e) => {
          // Stays open, so the count can be seen to change.
          e.preventDefault();
          void useIssues.getState().refresh(projectPath, true);
        }}
      >
        {loading ? <Spinner className="h-3.5 w-3.5" /> : <RefreshCw />} Refresh GitHub issues
      </DropdownMenuItem>
    </>
  );
}
