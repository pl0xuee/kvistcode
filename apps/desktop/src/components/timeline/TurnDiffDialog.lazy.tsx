// The web build's TurnDiffDialog (vite.config.ts `lazySwaps`): the diff viewer loads when a turn's
// changes are first opened instead of with the app. The desktop app imports ./TurnDiffDialog directly.
import { lazy, Suspense, useState } from "react";
import { useUi } from "@/store/ui";

const Dialog = lazy(() => import("./TurnDiffDialog").then((m) => ({ default: m.TurnDiffDialog })));

export function TurnDiffDialog() {
  const open = useUi((s) => !!s.turnDiff);
  // Once loaded it stays mounted, so closing animates like in the app.
  const [used, setUsed] = useState(false);
  if (open && !used) setUsed(true);
  if (!open && !used) return null;
  return (
    <Suspense fallback={null}>
      <Dialog />
    </Suspense>
  );
}
