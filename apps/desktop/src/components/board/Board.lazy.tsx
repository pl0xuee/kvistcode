// The web build's Board (vite.config.ts `lazySwaps`): the board loads with Mission Control's Board
// tab instead of with the app. The desktop app imports ./Board directly.
import { lazy, Suspense } from "react";

const Pane = lazy(() => import("./Board").then((m) => ({ default: m.BoardPane })));

/** Opens Mission Control's Board on `path`. */
export function openBoardFor(path: string): void {
  void import("./Board").then((m) => m.openBoardFor(path));
}

export function BoardPane() {
  return (
    <Suspense fallback={null}>
      <Pane />
    </Suspense>
  );
}
