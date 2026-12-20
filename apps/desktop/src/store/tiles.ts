import { toast } from "sonner";
import { helperGroupOf, MAX_TILES, tileIdsFor, tileNeighbour } from "@/lib/helpers";
import { useApp } from "./app";
import { useUi } from "./ui";

/** The agents on screen together on the Agents page (just the open one when there is no grid). */
function onScreen(): string[] {
  const ui = useUi.getState();
  return tileIdsFor(useApp.getState().agents, ui.selectedAgentId, ui.tileGroup, ui.tileHelpers);
}

/**
 * Ctrl/⌘+click or "Show beside current": puts `id` in a grid with the agents on screen and focuses it.
 * "full" when the grid already shows MAX_TILES (nothing changes then).
 */
export function showBeside(id: string): "added" | "shown" | "full" {
  const ui = useUi.getState();
  const current = onScreen();
  if (current.length === 0 || current.includes(id)) {
    ui.openAgent(id);
    return "shown";
  }
  if (current.length >= MAX_TILES) return "full";
  ui.openAgents([...current, id], id);
  return "added";
}

/** `showBeside`, saying so when the grid is full. */
export function addToView(id: string) {
  if (showBeside(id) === "full") toast(`A grid shows up to ${MAX_TILES} agents`);
}

/** Shows just `id`, out of its grid. Its helpers stay out too, without changing whether helpers tile. */
export function showAlone(id: string) {
  const ui = useUi.getState();
  const agents = useApp.getState().agents;
  const helpers = ui.tileHelpers && !!helperGroupOf(Object.values(agents), id);
  useUi.setState({ view: "agents", selectedAgentId: id, tileGroup: helpers ? [id] : null });
}

/** Takes `id` out of the agents shown together. Focus moves to its neighbour when it had it. */
export function removeFromView(id: string) {
  const ids = onScreen();
  if (ids.length < 2 || !ids.includes(id)) return;
  const rest = ids.filter((x) => x !== id);
  if (rest.length === 1) {
    showAlone(rest[0]);
    return;
  }
  const selected = useUi.getState().selectedAgentId;
  const focus = selected && selected !== id ? selected : (tileNeighbour(useApp.getState().agents, ids, id) ?? rest[0]);
  useUi.getState().openAgents(rest, focus);
}
