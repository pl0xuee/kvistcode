import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { MAX_TILES, tileIdsFor } from "@/lib/helpers";
import { seedAgents } from "@/lib/mock-data";
import type { Agent } from "@/lib/types";
import { useApp } from "./app";
import { goBack, installNavHistory } from "./navHistory";
import { numberedAgents, shownTiles } from "./shortcutOrder";
import { removeFromView, showAlone, showBeside } from "./tiles";
import { useUi } from "./ui";

const base = seedAgents()[0];
const agent = (id: string, over: Partial<Agent> = {}): Agent => ({
  ...base,
  id,
  title: id,
  archived: false,
  parentId: null,
  forkedFrom: null,
  ...over,
});
const settle = () => new Promise<void>((r) => queueMicrotask(r));
const shown = () => {
  const s = useUi.getState();
  return tileIdsFor(useApp.getState().agents, s.selectedAgentId, s.tileGroup, s.tileHelpers);
};

let off: () => void = () => {};

beforeEach(() => {
  const list = ["a", "b", "c", "d", "e", "f", "g", "h", "i"].map((id, n) => agent(id, { createdAt: n }));
  list.push(agent("m"), agent("m1", { parentId: "m" }), agent("m2", { parentId: "m" }));
  useApp.setState({ agents: Object.fromEntries(list.map((a) => [a.id, a])) });
  useUi.setState({ view: "agents", selectedAgentId: "a", tileGroup: null, tileHelpers: true, missionTab: null });
  off = installNavHistory();
});

afterEach(() => off());

describe("showBeside", () => {
  it("adds the agent to the one on screen and focuses it", () => {
    expect(showBeside("b")).toBe("added");
    expect(shown()).toEqual(["a", "b"]);
    expect(useUi.getState().selectedAgentId).toBe("b");
    expect(showBeside("c")).toBe("added");
    expect(shown()).toEqual(["a", "b", "c"]);
  });

  it("just focuses an agent that is already shown", () => {
    showBeside("b");
    expect(showBeside("a")).toBe("shown");
    expect(shown()).toEqual(["a", "b"]);
    expect(useUi.getState().selectedAgentId).toBe("a");
  });

  it("opens the agent when nothing is open", () => {
    useUi.setState({ selectedAgentId: null });
    expect(showBeside("c")).toBe("shown");
    expect(shown()).toEqual(["c"]);
  });

  it("joins a main agent's tiled helpers", () => {
    useUi.setState({ selectedAgentId: "m" });
    showBeside("a");
    expect(shown()).toEqual(["m", "m1", "m2", "a"]);
  });

  it("stops at the most a grid shows", () => {
    for (const id of ["b", "c", "d", "e", "f", "g", "h"]) showBeside(id);
    expect(shown()).toHaveLength(MAX_TILES);
    expect(showBeside("i")).toBe("full");
    expect(shown()).toHaveLength(MAX_TILES);
    expect(useUi.getState().selectedAgentId).toBe("h");
  });
});

describe("removeFromView", () => {
  it("takes a tile out and keeps the focus where it was", () => {
    useUi.getState().openAgents(["a", "b", "c"], "a");
    removeFromView("b");
    expect(shown()).toEqual(["a", "c"]);
    expect(useUi.getState().selectedAgentId).toBe("a");
  });

  it("moves the focus on when the focused tile goes", () => {
    useUi.getState().openAgents(["a", "b", "c"], "b");
    removeFromView("b");
    expect(shown()).toEqual(["a", "c"]);
    expect(["a", "c"]).toContain(useUi.getState().selectedAgentId);
  });

  it("leaves the last agent alone, without its helpers", () => {
    useUi.getState().openAgents(["m", "a"], "a");
    removeFromView("a");
    expect(useUi.getState().selectedAgentId).toBe("m");
    expect(shown()).toEqual(["m"]);
    expect(useUi.getState().tileHelpers).toBe(true);
  });

  it("can take a helper out of its main agent's grid", () => {
    useUi.setState({ selectedAgentId: "m" });
    removeFromView("m1");
    expect(shown()).toEqual(["m", "m2"]);
  });

  it("does nothing with one agent shown", () => {
    removeFromView("a");
    expect(shown()).toEqual(["a"]);
  });
});

describe("showAlone", () => {
  it("shows one agent of a grid by itself", () => {
    useUi.getState().openAgents(["a", "b", "c"], "a");
    showAlone("b");
    expect(shown()).toEqual(["b"]);
    expect(useUi.getState().selectedAgentId).toBe("b");
  });

  it("keeps a main agent's helpers out without turning tiling off", () => {
    useUi.getState().openAgents(["m", "a"], "a");
    showAlone("m");
    expect(shown()).toEqual(["m"]);
    expect(useUi.getState().tileHelpers).toBe(true);
    // Opening it again from the list tiles its helpers as usual.
    useUi.getState().openAgent("m1");
    expect(shown()).toEqual(["m", "m1", "m2"]);
  });

  it("Back brings the grid back", async () => {
    useUi.getState().openAgents(["a", "b", "c"], "c");
    await settle();
    showAlone("b");
    await settle();
    expect(goBack()).toBe(true);
    expect(shown()).toEqual(["a", "b", "c"]);
    expect(useUi.getState().selectedAgentId).toBe("c");
  });
});

describe("numbered shortcuts", () => {
  it("number the tiles while a grid is shown", () => {
    useUi.getState().openAgents(["c", "a", "b"], "a");
    expect(shownTiles()).toEqual(["c", "a", "b"]);
    expect(numberedAgents()).toEqual(["c", "a", "b"]);
  });

  it("number the sidebar otherwise", () => {
    expect(shownTiles()).toBeNull();
    expect(numberedAgents()).toHaveLength(9);
    useUi.getState().openAgents(["c", "a", "b"], "a");
    useUi.getState().setView("usage");
    expect(shownTiles()).toBeNull();
  });
});
