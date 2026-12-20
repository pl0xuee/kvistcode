import { useEffect, useRef, useState, type ReactNode } from "react";
import { cn } from "@/lib/utils";

/** Matches the fold's fade, so it unmounts after it has faded out. */
export const COLLAPSE_MS = 220;

/** True for `ms` after `active` went from true to false (a finish worth showing). */
export function useLinger(active: boolean, ms: number): boolean {
  const [lingering, setLingering] = useState(false);
  const wasActive = useRef(false);
  useEffect(() => {
    if (active) {
      wasActive.current = true;
      setLingering(false);
      return;
    }
    if (!wasActive.current) return;
    wasActive.current = false;
    setLingering(true);
    const t = setTimeout(() => setLingering(false), ms);
    return () => clearTimeout(t);
  }, [active, ms]);
  return lingering;
}

/** Mount while open and a moment after, with `expanded` flipping a frame later so the fade animates. */
export function useCollapse(open: boolean): { mounted: boolean; expanded: boolean } {
  const [mounted, setMounted] = useState(open);
  const [expanded, setExpanded] = useState(false);
  useEffect(() => {
    if (open) {
      setMounted(true);
      let inner = 0;
      const outer = requestAnimationFrame(() => {
        inner = requestAnimationFrame(() => setExpanded(true));
      });
      return () => {
        cancelAnimationFrame(outer);
        cancelAnimationFrame(inner);
      };
    }
    setExpanded(false);
    const t = setTimeout(() => setMounted(false), COLLAPSE_MS);
    return () => clearTimeout(t);
  }, [open]);
  return { mounted, expanded };
}

/** The last non-null value: lets a section keep showing its content while it folds away. */
export function useRetained<T>(value: T | null): T | null {
  const last = useRef<T | null>(value);
  if (value !== null) last.current = value;
  return value ?? last.current;
}

/**
 * Something that comes and goes: it takes its room at once and fades in, rising 4px (~200 ms, none with
 * reduced motion). Only opacity and transform animate, so the tiles around it aren't laid out every frame.
 * Renders nothing once faded away. Children are only rendered while it is open or fading.
 */
export function Fold({ open, children, className }: { open: boolean; children: ReactNode; className?: string }) {
  const { mounted, expanded } = useCollapse(open);
  if (!mounted) return null;
  return (
    <div
      className={cn(
        "min-w-0 transition-[opacity,transform] duration-200 ease-out motion-reduce:transition-none",
        expanded ? "opacity-100" : "translate-y-1 opacity-0",
        className,
      )}
    >
      {children}
    </div>
  );
}
