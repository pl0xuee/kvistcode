import { memo, useEffect, useMemo, useRef, useState, type MouseEvent as ReactMouseEvent, type PointerEvent as ReactPointerEvent } from "react";
import { cn } from "@/lib/cn";
import { parseFileDiff, type ParsedDiff } from "@/lib/diff";
import { shortPath } from "@/lib/format";
import type { FileDiff } from "@/lib/types";
import { usePressMenu } from "../AgentMenu";
import { Icon } from "../Icon";
import { hw } from "@/lib/host";

const COLLAPSED_LINES = 14;

export function FileBlock({
  file,
  defaultOpen,
  openSignal = 0,
  id,
  onLinePress,
}: {
  file: ParsedDiff;
  defaultOpen: boolean;
  /** Incrementing this opens a collapsed block (e.g., tapping a file in the summary list). */
  openSignal?: number;
  id?: string;
  /** Long-press (or right-click) on a line: its file and line number (the new file's, or the old one's for a removed line). */
  onLinePress?: (path: string, line: number) => void;
}) {
  const press = usePressMenu((target) => {
    const n = Number(target?.closest("[data-line]")?.getAttribute("data-line"));
    if (n > 0) onLinePress?.(file.path, n);
  });
  // A right-click keeps the browser's own menu (copying a line); touch long-presses quote it. The pointer is the
  // one last pressed here: Firefox's contextmenu event carries no pointerType.
  const lastPointer = useRef("");
  const linePress = onLinePress
    ? {
        ...press,
        onPointerDown: (e: ReactPointerEvent) => {
          lastPointer.current = e.pointerType;
          press.onPointerDown(e);
        },
        onContextMenu: (e: ReactMouseEvent) => {
          if (lastPointer.current === "touch" || lastPointer.current === "pen") press.onContextMenu(e);
        },
      }
    : null;
  const [expanded, setExpanded] = useState(false);
  const [open, setOpen] = useState(defaultOpen);
  useEffect(() => {
    if (openSignal > 0) setOpen(true);
  }, [openSignal]);
  const long = file.lines.length > COLLAPSED_LINES;
  const lines = expanded || !long ? file.lines : file.lines.slice(0, COLLAPSED_LINES);
  return (
    <div id={id} className="scroll-mt-28 overflow-hidden rounded-xl border border-line bg-code">
      <button
        type="button"
        onClick={() => setOpen((o) => !o)}
        aria-expanded={open}
        className="press-row flex min-h-11 w-full items-center gap-2 px-3 text-left"
      >
        <Icon name="file" size={15} className="shrink-0 text-steel" />
        <span className="min-w-0 flex-1 truncate font-mono text-caption text-fg" title={file.path}>
          {shortPath(file.path, 3)}
        </span>
        {file.status !== "modified" && (
          <span
            className={cn(
              "eyebrow rounded-md px-1.5 py-px",
              file.status === "added" ? "bg-ok/12 text-ok" : "bg-err/12 text-err",
            )}
          >
            {file.status === "added" ? "New" : "Deleted"}
          </span>
        )}
        <span className="shrink-0 font-mono text-caption tabular">
          <span className="text-ok">+{file.additions}</span> <span className="text-err">−{file.deletions}</span>
        </span>
        <Icon name="chevronDown" size={16} className={cn("shrink-0 text-steel transition-transform duration-150", !open && "-rotate-90")} />
      </button>
      {open && file.tooLarge && (
        <p className="border-t border-line/80 px-3 py-3 text-caption text-muted">
          {hw("This change is too large to show on a phone. Review it in Kvistcode on your computer.")}
        </p>
      )}
      {open && !file.tooLarge && (
        <>
          <div className={cn("scroll-x border-t border-line/80 py-1", onLinePress && "[-webkit-touch-callout:none]")} {...linePress}>
            <div className="min-w-max font-mono text-caption">
              {lines.map((l, i) =>
                l.type === "gap" || l.type === "hunk" ? (
                  <div key={i} className="px-3 py-0.5 text-micro whitespace-pre text-steel">
                    {l.type === "gap" ? `⋯ ${l.text}` : `@@ ${l.text}`}
                  </div>
                ) : (
                  <div
                    key={i}
                    data-line={l.newNo ?? l.oldNo ?? undefined}
                    className={cn(
                      "flex pr-4 whitespace-pre",
                      l.type === "add" && "bg-[var(--diff-add)]",
                      l.type === "del" && "bg-[var(--diff-del)]",
                    )}
                  >
                    <span
                      className={cn(
                        "w-6 shrink-0 text-center select-none",
                        l.type === "add" ? "text-ok" : l.type === "del" ? "text-err" : "text-steel/50",
                      )}
                      aria-hidden
                    >
                      {l.type === "add" ? "+" : l.type === "del" ? "−" : " "}
                    </span>
                    <span className={cn(l.type === "ctx" ? "text-muted" : "text-fg")}>{l.text || " "}</span>
                  </div>
                ),
              )}
            </div>
          </div>
          {(long || file.truncated) && (
            <div className="border-t border-line/80">
              {long && (
                <button
                  type="button"
                  onClick={() => setExpanded((e) => !e)}
                  className="press-row h-11 w-full text-caption font-medium text-accent"
                >
                  {expanded ? "Show less" : `Show all ${file.lines.length} lines`}
                </button>
              )}
              {expanded && file.truncated && (
                <p className="px-3 pb-2 text-caption text-steel">{hw("Diff truncated. Open it on your computer to see everything.")}</p>
              )}
            </div>
          )}
        </>
      )}
    </div>
  );
}

export const DiffList = memo(function DiffList({ diffs, defaultOpen = true }: { diffs: FileDiff[]; defaultOpen?: boolean }) {
  const files = useMemo(() => diffs.flatMap(parseFileDiff), [diffs]);
  if (!files.length) return null;
  return (
    <div className="space-y-2">
      {files.map((f, i) => (
        <FileBlock key={`${f.path}-${i}`} file={f} defaultOpen={defaultOpen && files.length <= 3} />
      ))}
    </div>
  );
});
