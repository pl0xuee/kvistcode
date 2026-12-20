import { ChevronRight } from "lucide-react";
import { useId, useState, type ReactNode } from "react";
import { cn } from "@/lib/utils";

/**
 * A quiet "More options" row at the bottom of a SettingGroup; the extra rows appear below it
 * (they are siblings, so the group's dividers still apply).
 */
export function MoreRows({ label = "More options", children }: { label?: string; children: ReactNode }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  return (
    <>
      <button
        type="button"
        aria-expanded={open}
        aria-controls={id}
        onClick={() => setOpen((o) => !o)}
        className="flex w-full items-center gap-1.5 px-4 py-2.5 text-left text-small text-muted transition-colors hover:bg-raised/40 hover:text-fg"
      >
        <ChevronRight className={cn("h-3.5 w-3.5 transition-transform duration-150", open && "rotate-90")} />
        {open ? "Fewer options" : label}
      </button>
      <div id={id} hidden={!open} className="contents">
        {open && children}
      </div>
    </>
  );
}

/**
 * The why behind a setting, folded away under its one-sentence description. Inline (it sits
 * inside the description's paragraph): a "More" toggle, and the text on its own line when open.
 */
export function LearnMore({ children }: { children: ReactNode }) {
  const [open, setOpen] = useState(false);
  const id = useId();
  return (
    <>
      {" "}
      <button
        type="button"
        aria-expanded={open}
        aria-controls={id}
        onClick={() => setOpen((o) => !o)}
        className="inline-flex items-center gap-0.5 rounded text-steel underline-offset-2 transition-colors hover:text-fg hover:underline"
      >
        {open ? "Less" : "More"}
        <ChevronRight className={cn("h-3 w-3 transition-transform duration-150", open && "rotate-90")} />
      </button>
      <span id={id} hidden={!open} className="mt-1 block text-steel">
        {children}
      </span>
    </>
  );
}
