// The web build's NewProjectDialog (vite.config.ts `lazySwaps`): the dialog and its model setup load
// when "New project…" is first opened instead of with the app. The desktop app imports
// ./NewProjectDialog directly.
import { lazy, Suspense, useState, type ComponentProps } from "react";

const Real = lazy(() => import("./NewProjectDialog").then((m) => ({ default: m.NewProjectDialog })));

export function NewProjectDialog(props: ComponentProps<typeof import("./NewProjectDialog").NewProjectDialog>) {
  // Once loaded it stays mounted, so closing animates like in the app.
  const [used, setUsed] = useState(false);
  if (props.open && !used) setUsed(true);
  if (!props.open && !used) return null;
  return (
    <Suspense fallback={null}>
      <Real {...props} />
    </Suspense>
  );
}
