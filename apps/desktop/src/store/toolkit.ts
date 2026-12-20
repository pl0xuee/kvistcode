import { create } from "zustand";
import type { ToolkitTab } from "@/lib/toolkit";
import { useProjectSettings } from "./projectSettings";
import { useUi } from "./ui";

interface ToolkitState {
  tab: ToolkitTab;
  setTab: (tab: ToolkitTab) => void;
  /** Tools & MCP's project: null shows what every project gets. */
  scope: string | null;
  setScope: (scope: string | null) => void;
}

export const useToolkit = create<ToolkitState>((set) => ({
  tab: "instructions",
  setTab: (tab) => set({ tab }),
  scope: null,
  setScope: (scope) => set({ scope }),
}));

/** The tabs on Tools & MCP; every other tab is on Project rules. */
export const TOOLS_TABS: readonly ToolkitTab[] = ["mcp", "skills"];

/** Opens Tools & MCP (for MCP and skills) or Project rules, optionally on a tab and for a project. */
export function openToolkit(tab?: ToolkitTab, project?: string | null) {
  if (tab) useToolkit.getState().setTab(tab);
  const tools = tab ? TOOLS_TABS.includes(tab) : false;
  if (project) {
    if (tools) useToolkit.getState().setScope(project);
    else useProjectSettings.getState().setProject(project);
  }
  useUi.getState().openSettings(tools ? "mcp" : "toolkit");
}
