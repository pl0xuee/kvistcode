// The web build's PreviewTab (vite.config.ts `lazySwaps`): the Preview pane loads when it is first
// opened instead of with the app. The desktop app imports ./PreviewTab directly.
import { lazy, Suspense, type ComponentProps } from "react";

const Pane = lazy(() => import("./PreviewTab").then((m) => ({ default: m.PreviewTab })));

export function PreviewTab(props: ComponentProps<typeof import("./PreviewTab").PreviewTab>) {
  return (
    <Suspense fallback={null}>
      <Pane {...props} />
    </Suspense>
  );
}
