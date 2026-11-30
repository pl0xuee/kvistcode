/**
 * Behind a welcome screen (first run and the home page). Plain since 1.0: the page itself is the backdrop,
 * with no grid or glow. Kept as a component so both screens stay in step if it ever gets a look again.
 */
export function HeroBackdrop(_props: { className?: string; top?: string }) {
  return null;
}

/** The second half of a headline, a step quieter than the first. */
export function AccentText({ children }: { children: React.ReactNode }) {
  return <span className="text-muted">{children}</span>;
}
