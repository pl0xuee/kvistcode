import { useEffect, useState } from "react";
import { useDebounced } from "@/hooks/useDebounced";
import { api } from "@/lib/api";
import { startChoices } from "@/lib/startFrom";
import type { StartPoints } from "@/lib/types";
import { Select } from "./ui/select";

/** Radix Select items can't have an empty value. */
const CURRENT = "@current";

/**
 * "Start from" for a new worktree agent: the folder's current branch, the default branch (fetched
 * first) or, with `branches`, another existing branch. Shows nothing when the folder isn't a git
 * repository.
 */
export function StartFromPicker({
  projectPath,
  value,
  onChange,
  branches,
  className,
}: {
  projectPath: string;
  value: string | null;
  onChange: (baseRef: string | null) => void;
  /** Offer existing branches too (only one agent at a time can have a branch checked out). */
  branches: boolean;
  className?: string;
}) {
  const path = useDebounced(projectPath.trim(), 250);
  const [points, setPoints] = useState<StartPoints | null>(null);

  useEffect(() => {
    let live = true;
    if (!path) {
      setPoints(null);
      return;
    }
    api
      .projectBranches(path)
      .then((p) => live && setPoints(p))
      .catch(() => live && setPoints(null));
    return () => {
      live = false;
    };
  }, [path]);

  if (!points) return null;
  const choices = startChoices(points, branches, value);
  return (
    <label className={className ?? "flex min-w-0 items-center gap-2 text-small text-fg"}>
      <span className="shrink-0">Start from</span>
      <Select
        aria-label="Start from"
        value={value ?? CURRENT}
        onValueChange={(v) => onChange(v === CURRENT ? null : v)}
        className="h-8 w-auto min-w-0 max-w-[220px] text-small"
        options={choices.map((c) => ({ value: c.value ?? CURRENT, label: c.label, description: c.description }))}
      />
    </label>
  );
}
