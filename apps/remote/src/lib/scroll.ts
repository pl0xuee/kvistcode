/**
 * The timeline follows new content while the reader is at the bottom. When the
 * reader expands something themselves, the resulting growth must not yank the
 * page, so toggles call `noteUserLayoutChange()` first.
 */
let suppressUntil = 0;

export function noteUserLayoutChange() {
  suppressUntil = performance.now() + 600;
}

export function isUserLayoutChange() {
  return performance.now() < suppressUntil;
}

/**
 * Scroll corrections the timeline makes on its own (rows above the viewport changing height, older
 * messages prepended) keep what the reader sees in place, so they must not count as the reader
 * scrolling away: the resulting scroll events are ignored for a moment (`isProgrammaticScroll`).
 */
let programmaticUntil = 0;

export function scrollByProgrammatic(dy: number) {
  programmaticUntil = performance.now() + 200;
  window.scrollBy(0, dy);
}

export function isProgrammaticScroll() {
  return performance.now() < programmaticUntil;
}

/** Scrolls the page to `top` as a correction of the timeline's own (not the reader leaving the bottom). */
export function scrollToProgrammatic(top: number) {
  programmaticUntil = performance.now() + 200;
  window.scrollTo({ top, behavior: "instant" });
}

/**
 * The conversation's follow-the-bottom check. Rows are measured by a ResizeObserver, and the list's height
 * changes in the render that follows; the screen's own observer of the conversation sits higher in the page,
 * so the browser only tells it a frame later, and that frame shows the new text below the fold for a moment
 * (the "Working…" line hops down and back). The list calls this right after it grows, before the frame is drawn.
 */
let grew: (() => void) | null = null;

export function onTimelineGrew(fn: (() => void) | null) {
  grew = fn;
}

export function timelineGrew() {
  grew?.();
}
