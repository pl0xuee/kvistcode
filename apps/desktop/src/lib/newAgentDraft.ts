// The New agent dialog's small rules, kept apart so they can be tested.
import { clearLaunched, restoreDraft } from "./draftRestore";
import type { Provider } from "./types";

/**
 * Why Launch can't be pressed yet, in plain words (null when it can). Mirrors the dialog's
 * `canSubmit`, so the disabled button always says what is missing.
 */
export function launchBlocker(s: {
  project: string;
  compare: boolean;
  /** How many targets are picked (accounts or custom agents). */
  chosen: number;
  /** Agents already started by an earlier, partly failed launch in this dialog. */
  launched: number;
  prompt: string;
  provider: Provider;
  model: string;
  notGit: boolean;
}): string | null {
  if (!s.project.trim()) return "Choose a project folder";
  if (s.compare) {
    if (s.chosen < 2 && s.launched === 0) return "Pick at least two agents to compare";
    if (s.chosen === 0) return "Pick the agents to start";
    if (!s.prompt.trim()) return "Write the prompt to compare";
    return null;
  }
  if (s.chosen === 0) return s.provider === "local" ? "Add a local model server" : "Choose an account";
  if (s.notGit) return "Several agents need a git repository";
  if (s.provider === "local" && !s.model.trim()) return "Choose a model";
  return null;
}

/**
 * A prompt typed into the dialog and closed without launching comes back the next time it opens
 * (memory only, like an unsent message), unless that opening brings its own prompt.
 */
let unsent = "";

/**
 * Prompts whose agents are still starting. The dialog can be closed (and opened again) meanwhile:
 * such a prompt isn't "not sent", and offering it again would start it twice.
 */
const launching = new Set<{ prompt: string }>();

/** `text` without a prompt that is starting right now at its front (text typed after it stays). */
function withoutLaunching(text: string): string {
  for (const l of launching) if (l.prompt.trim()) text = clearLaunched(text, l.prompt);
  return text;
}

export function keepUnsentPrompt(prompt: string) {
  const rest = withoutLaunching(prompt);
  unsent = rest.trim() ? rest : "";
}

/** A launch with this prompt starts. Call the result once it is over (more calls do nothing). */
export function launchStarting(prompt: string): () => void {
  const entry = { prompt };
  launching.add(entry);
  return () => void launching.delete(entry);
}

let returnTo: ((prompt: string) => void) | null = null;

/** The open dialog takes back the prompt of a launch that failed after its own dialog was closed. */
export function onPromptReturned(fn: (prompt: string) => void): () => void {
  returnTo = fn;
  return () => {
    if (returnTo === fn) returnTo = null;
  };
}

/**
 * Nothing started from a dialog closed while it launched: its prompt comes back, into the dialog
 * open now or the next one to open (in front of anything typed there since).
 */
export function returnUnsentPrompt(prompt: string) {
  if (!prompt.trim()) return;
  if (returnTo) returnTo(prompt);
  else keepUnsentPrompt(restoreDraft(unsent, prompt));
}

/** The prompt to start the dialog with: the preset's, else the one left unsent last time. */
export function initialPrompt(preset: string | undefined): string {
  if (preset !== undefined && preset !== "") return preset;
  const rest = withoutLaunching(unsent);
  return rest.trim() ? rest : "";
}
