// Shared responsive breakpoints (viewport widths, px).
/** At or above this width the agent list docks beside the conversation; below it becomes a drawer. */
export const LIST_DOCK_QUERY = "(min-width: 960px)";
/** Compact title bar below this width. */
export const COMPACT_TITLEBAR_QUERY = "(max-width: 759px)";

/** Preview pane (right of the conversation): least width each side keeps. */
export const PREVIEW_MIN_WIDTH = 320;
export const CHAT_MIN_WIDTH = 360;
export const PREVIEW_DEFAULT_WIDTH = 560;

export interface PreviewLayout {
  /** "split": chat left, preview right. "full": the preview covers the whole agent view. */
  mode: "split" | "full";
  /** Preview width in px (split mode). */
  width: number;
}

/** Clamps a wanted preview width into [PREVIEW_MIN_WIDTH, room - CHAT_MIN_WIDTH] (min wins if room is short). */
export function clampPreviewWidth(want: number, room: number): number {
  const max = Math.max(PREVIEW_MIN_WIDTH, room - CHAT_MIN_WIDTH);
  return Math.max(PREVIEW_MIN_WIDTH, Math.min(max, Math.round(want)));
}

/**
 * Lays out the agent view when the preview is open. `container` is the agent view's width. If chat and
 * preview don't fit side by side, the preview takes the whole view.
 */
export function previewLayout(container: number, want: number): PreviewLayout {
  if (container > 0 && container < CHAT_MIN_WIDTH + PREVIEW_MIN_WIDTH) return { mode: "full", width: container };
  return { mode: "split", width: clampPreviewWidth(want, container) };
}

/** How much of the agent header fits in `width`: labelled buttons, icon buttons, or the rest folded into the ⋯ menu. */
export type HeaderTier = "full" | "icons" | "compact";

/**
 * Below this width the status chips and action buttons would squeeze the title to a few letters (at 200% zoom it
 * vanished), so the header folds its secondary actions into the ⋯ menu first.
 */
export const HEADER_ICONS_MIN_WIDTH = 800;
export const HEADER_FULL_MIN_WIDTH = 1000;

export function headerTier(width: number, tiled: boolean): HeaderTier {
  if (tiled) return "compact";
  if (width === 0 || width >= HEADER_FULL_MIN_WIDTH) return "full";
  return width >= HEADER_ICONS_MIN_WIDTH ? "icons" : "compact";
}
