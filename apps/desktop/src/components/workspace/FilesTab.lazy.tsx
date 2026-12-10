// The web build's FilesTab (vite.config.ts `lazySwaps`): the file tree and viewer load when the
// Files tab is first shown instead of with the app. The desktop app imports ./FilesTab directly.
import { lazy, Suspense } from "react";
import type { Agent } from "@/lib/types";

const Tab = lazy(() => import("./FilesTab").then((m) => ({ default: m.FilesTab })));

export function FilesTab({ agent }: { agent: Agent }) {
  return (
    <Suspense fallback={null}>
      <Tab agent={agent} />
    </Suspense>
  );
}
