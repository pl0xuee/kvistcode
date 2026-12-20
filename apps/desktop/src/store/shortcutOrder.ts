import { sidebarOrder } from "@/lib/agents";
import { layoutOf } from "@/lib/projectLayout";
import { byActivity } from "@/hooks/useLook";
import { tileIdsFor } from "@/lib/helpers";
import { useApp } from "./app";
import { useBackgroundStore } from "./background";
import { useUi } from "./ui";

/** The agents in the sidebar's order, as ⌘1–9, Alt+↑/↓ and the voice assistant number them. */
export function shortcutOrder() {
  const app = useApp.getState();
  const layout = layoutOf(app.settings);
  return sidebarOrder(
    Object.values(app.agents),
    layout,
    byActivity(useUi.getState(), layout.sections.length),
    useBackgroundStore.getState().active,
  );
}

/** The agents tiled on the Agents page, in tile order, while several are shown together; else null. */
export function shownTiles(): string[] | null {
  const ui = useUi.getState();
  if (ui.view !== "agents") return null;
  const ids = tileIdsFor(useApp.getState().agents, ui.selectedAgentId, ui.tileGroup, ui.tileHelpers);
  return ids.length > 1 ? ids : null;
}

/** What ⌘1–9 open, in order: the tiles while a grid is shown, else the sidebar's first nine. */
export function numberedAgents(): string[] {
  return shownTiles() ?? shortcutOrder().slice(0, 9).map((a) => a.id);
}
