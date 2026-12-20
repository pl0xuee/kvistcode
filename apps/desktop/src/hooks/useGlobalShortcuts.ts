import { useEffect } from "react";
import { toast } from "sonner";
import "./useShortcutMap";
import { GO_TO, shortcutFor, type ShortcutId } from "@/lib/shortcuts";
import { numberedAgents, shortcutOrder, shownTiles } from "@/store/shortcutOrder";
import { api, onHotkeyWarning, onVaHotkey, onVaWake } from "@/lib/api";
import { selectNextTriage, triageQueueNow } from "@/components/triage/useTriage";
import { showOrHideAgentList } from "./useAgentListLayout";
import { isEditableTarget, isMac } from "@/lib/utils";
import { openShortcutHelp, toggleShortcutHelp } from "@/components/shell/ShortcutHelp";
import { stepInterfaceScale } from "@/lib/zoom";
import { isServerHost } from "@/lib/host";
import { useApp } from "@/store/app";
import { goBack, goForward } from "@/store/navHistory";
import { togglePreview } from "@/store/preview";
import { closeTour, useTour } from "@/store/tour";
import { useUi } from "@/store/ui";
import { toggleVoiceAssistant, wakeVoiceAssistant } from "@/store/voiceAssistant";

/** App-wide keyboard shortcuts. Mod = ⌘ on macOS, Ctrl elsewhere. */
export function useGlobalShortcuts(enabled: boolean) {
  useEffect(() => {
    if (!enabled) return;
    const onKey = (e: KeyboardEvent) => {
      // Typing through an input method, or AltGr (reported as Ctrl+Alt) producing a character in
      // a text field: that is text, never a shortcut.
      if (e.isComposing || e.keyCode === 229) return;
      if (
        !isMac &&
        e.ctrlKey &&
        e.altKey &&
        e.key.length === 1 &&
        !/[a-z0-9]/i.test(e.key) &&
        isEditableTarget(e.target)
      )
        return;
      // ⌘ on macOS, Ctrl elsewhere (Ctrl+K on a Mac is a text-editing shortcut).
      const mod = isMac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey;
      const action: ShortcutId | null = shortcutFor(e);
      // "?" (not while typing) opens the shortcut cheat sheet.
      if (!mod && e.key === "?" && !e.altKey && !e.repeat && !isEditableTarget(e.target) && !dialogOpen()) {
        e.preventDefault();
        openShortcutHelp();
        return;
      }
      const nav = action === "back" || action === "forward" ? action : null;
      if (nav && !e.repeat && !dialogOpen() && !inTerminal(e.target)) {
        e.preventDefault();
        if (nav === "back") goBack();
        else goForward();
        return;
      }
      // Alt+↑ / Alt+↓ (⌥ on a Mac) step to the previous / next agent in list order. Text fields,
      // terminals and the project header's own Alt+arrow nudge keep their keys.
      if (
        e.altKey &&
        !e.ctrlKey &&
        !e.metaKey &&
        !e.shiftKey &&
        (e.key === "ArrowUp" || e.key === "ArrowDown") &&
        !e.defaultPrevented &&
        !isEditableTarget(e.target) &&
        !inTerminal(e.target) &&
        !dialogOpen()
      ) {
        const list = shortcutOrder();
        if (list.length === 0) return;
        const step = e.key === "ArrowUp" ? -1 : 1;
        const at = list.findIndex((a) => a.id === useUi.getState().selectedAgentId);
        const next = at < 0 ? (step > 0 ? 0 : list.length - 1) : (at + step + list.length) % list.length;
        e.preventDefault();
        useUi.getState().openAgent(list[next].id);
        return;
      }
      // Dictation has its own listener (it must work while a message box has focus).
      // ⌘1–9 (jump to an agent) and the old ⌘I stay fixed.
      if (action === "dictate" || (!action && !(mod && !e.altKey && !e.shiftKey))) return;
      const ui = useUi.getState();
      const key = e.key.toLowerCase();

      if (action === "help") {
        e.preventDefault();
        toggleShortcutHelp();
        return;
      }

      // Interface zoom works anywhere, even over a dialog. (In a browser tab the browser's own zoom
      // takes these keys.)
      if (action === "zoomIn" && !isServerHost()) {
        e.preventDefault();
        stepInterfaceScale(1);
        return;
      }
      if (action === "zoomOut" && !isServerHost()) {
        e.preventDefault();
        stepInterfaceScale(-1);
        return;
      }
      if (action === "zoomReset" && !isServerHost()) {
        e.preventDefault();
        stepInterfaceScale(0);
        return;
      }

      if (action === "palette") {
        // The palette toggles itself; any other open dialog blocks it.
        if (!ui.paletteOpen && dialogOpen()) return;
        e.preventDefault();
        ui.setPaletteOpen(!ui.paletteOpen);
        return;
      }
      // The welcome tour teaches these two shortcuts, so they step it aside instead of being blocked by it.
      const tourOpen = useTour.getState().open;
      if (action === "search") {
        // Search every conversation (the palette's "?" mode); pressed again, it closes.
        if (!ui.paletteOpen && dialogOpen() && !tourOpen) return;
        if (tourOpen) closeTour();
        e.preventDefault();
        if (ui.paletteOpen) ui.setPaletteOpen(false);
        else ui.openSearch();
        return;
      }
      const newOverTour = action === "newAgent" && tourOpen;
      if (newOverTour) closeTour();
      // Ctrl+Shift+R is the webview's hard reload on Windows: it must never get through, dialog or not.
      if (action === "review") e.preventDefault();
      // Never navigate out from under an open dialog, sheet or menu.
      if (dialogOpen() && !newOverTour) return;
      if (action === "newAgent") {
        e.preventDefault();
        ui.setPaletteOpen(false);
        ui.openNewAgent();
        return;
      }
      if (action === "agentList") {
        e.preventDefault();
        showOrHideAgentList();
        return;
      }
      if (action === "workspace") {
        // Workspace panel (terminals, scripts) of the open agent.
        if (ui.view !== "agents" || !ui.selectedAgentId) return;
        e.preventDefault();
        ui.setWorkspaceOpen(!ui.workspaceOpen);
        return;
      }
      if (action === "preview") {
        // Preview pane (right of the conversation) of the open agent.
        if (ui.view !== "agents" || !ui.selectedAgentId) return;
        e.preventDefault();
        togglePreview(ui.selectedAgentId);
        return;
      }
      if (action === "review") {
        // Review the open agent's diff (agents with their own worktree).
        // Always handled: Ctrl+Shift+R is the webview's hard reload on Windows.
        e.preventDefault();
        const app = useApp.getState();
        const open = ui.selectedAgentId ? app.agents[ui.selectedAgentId] : undefined;
        if (ui.view !== "agents" || !open?.worktree) return;
        ui.setReviewAgent(open.id);
        return;
      }
      if (action === "needs") {
        e.preventDefault();
        // Opens Mission Control's "Needs you" tab; pressed again there, moves to the next waiting agent.
        if (ui.view === "mission" && ui.missionTab === "needs") selectNextTriage(triageQueueNow());
        else ui.openMission("needs");
        return;
      }
      if (!action && key === "i") {
        // The old Inbox's key: pending approvals are the first thing in "Needs you".
        e.preventDefault();
        ui.openMission("needs");
        return;
      }
      if (action === "voice") {
        e.preventDefault();
        toggleVoiceAssistant();
        return;
      }
      if (action === "mission") {
        e.preventDefault();
        ui.openMission("all");
        return;
      }
      if (action === "settings") {
        e.preventDefault();
        ui.openSettings();
        return;
      }
      const go = action ? GO_TO[action] : undefined;
      if (go) {
        e.preventDefault();
        if (go === "board") ui.openMission("board");
        else ui.setView(go);
        return;
      }
      if (!action && /^[1-9]$/.test(e.key)) {
        // While a grid is shown the numbers are its tiles (as their badges say); a number with no tile does nothing.
        const tiles = shownTiles();
        const target = (tiles ?? numberedAgents())[Number(e.key) - 1];
        if (tiles) e.preventDefault();
        if (target) {
          e.preventDefault();
          ui.openAgent(target);
          if (tiles) ui.focusComposer();
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [enabled]);

  // The mouse's back and forward side buttons.
  useEffect(() => {
    if (!enabled) return;
    const onUp = (e: MouseEvent) => {
      if (e.button !== 3 && e.button !== 4) return;
      e.preventDefault();
      if (dialogOpen()) return;
      if (e.button === 3) goBack();
      else goForward();
    };
    window.addEventListener("mouseup", onUp);
    return () => window.removeEventListener("mouseup", onUp);
  }, [enabled]);

  // The system-wide voice assistant hotkey (works while the window is in the background):
  // the shell sends an event, and it does what the in-app shortcut does. The wake phrase
  // arrives the same way, with whatever was said after it.
  useEffect(() => {
    if (!enabled) return;
    const offs: (() => void)[] = [];
    let gone = false;
    const keep = (un: () => void) => {
      if (gone) un();
      else offs.push(un);
    };
    void onVaHotkey(toggleVoiceAssistant)
      .then(keep)
      .then(() => !gone && api.takePendingVoiceAssistant())
      // A cold start via `kvistcode --voice-assistant`: as if the hotkey was pressed now.
      .then((pending) => {
        if (pending && !gone) toggleVoiceAssistant();
      })
      .catch(() => {});
    void onVaWake((e) => void wakeVoiceAssistant(e.request)).then(keep);
    // A shortcut was saved but this desktop doesn't let apps grab one (Wayland).
    void onHotkeyWarning((message) => toast.warning("Shortcut saved", { description: message, duration: 15000 })).then(
      keep,
    );
    return () => {
      gone = true;
      for (const off of offs) off();
    };
  }, [enabled]);
}

/** A shell uses Alt+arrows itself (word moves). */
export function inTerminal(t: EventTarget | null): boolean {
  return t instanceof Element && t.closest(".xterm") !== null;
}

export function dialogOpen(): boolean {
  return !!document.querySelector(
    '[role="dialog"][data-state="open"], [role="alertdialog"][data-state="open"], [role="menu"][data-state="open"]',
  );
}
