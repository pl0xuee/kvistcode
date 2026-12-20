import { CircleDot } from "lucide-react";
import { useEffect } from "react";
import { useGithubRemote } from "@/hooks/useGithubRemote";
import { cn } from "@/lib/utils";
import { issueCountLabel, useIssues } from "@/store/issues";
import { useUi } from "@/store/ui";
import { Button } from "../ui/button";
import { DropdownMenuItem } from "../ui/menu";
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

/** The ⋯ menu's issue entry: opens the list, which has its own refresh. Shows the open count. */
export function IssuesMenuItems({ agentId, projectPath }: { agentId: string; projectPath: string }) {
  const github = useGithubRemote(projectPath) === true;
  const count = useIssues((s) => s.counts[projectPath]);
  if (!github) return null;
  return (
    <DropdownMenuItem onSelect={() => useUi.getState().openIssues(projectPath, agentId)}>
      <CircleDot /> GitHub issues…
      {count && <span className="ml-auto pl-3 text-caption text-steel tabular">{issueCountLabel(count)} open</span>}
    </DropdownMenuItem>
  );
}
