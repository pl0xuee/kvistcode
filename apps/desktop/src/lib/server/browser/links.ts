// `open_path` in a browser: web and email links open in a new tab; a file or folder on the server
// opens in the Files tab of the agent working there (the server's file manager is out of reach),
// anything else shows its path with a Copy button.

import { toast } from "sonner";
import { copyText } from "@/components/CopyButton";
import { useApp } from "@/store/app";
import { useUi } from "@/store/ui";
import { openFileInWorkspace, useWorkspace } from "@/store/workspace";
import { isOtherUrl, webLink, workspaceTarget } from "../paths";
import { browserCommand } from "../transport";

browserCommand("open_path", (args) => {
  const target = typeof args.path === "string" ? args.path.trim() : "";
  if (!target) throw "Nothing to open.";
  const link = webLink(target);
  if (link) {
    // noopener: the new tab can't reach back into this one.
    window.open(link, "_blank", "noopener,noreferrer");
    return;
  }
  if (isOtherUrl(target)) throw `Links of type ${target.split(":")[0]}: can't be opened`;

  const ui = useUi.getState();
  const agents = Object.values(useApp.getState().agents).map((a) => ({ id: a.id, cwd: a.cwd }));
  const place = workspaceTarget(target, agents, ui.view === "agents" ? ui.selectedAgentId : null);
  if (place) {
    if (!(ui.view === "agents" && ui.selectedAgentId === place.agentId)) ui.openAgent(place.agentId);
    if (place.rel) openFileInWorkspace(place.agentId, place.rel);
    else {
      useWorkspace.getState().setTab(place.agentId, "files");
      useWorkspace.getState().setFile(place.agentId, null);
      useUi.getState().setWorkspaceOpen(true);
    }
    return;
  }
  toast("On the server at", {
    description: target,
    action: { label: "Copy path", onClick: () => void copyText(target) },
  });
});
