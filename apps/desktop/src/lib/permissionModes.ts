/**
 * The permission modes, named and described by what they actually do, the same everywhere
 * (launcher, the agent's Permissions menu, Settings, the phone app). Each provider's own choices
 * are shown under these names; their values stay the provider's own.
 */
import type { ConfigOption, Provider } from "./types";

/** How an agent starts. "full" is only ever picked per launch, never a default. */
export type PermissionMode = "auto" | "ask" | "full";

/** Plain names for the modes, used wherever a mode is shown or picked. */
export const PERMISSION_LABEL: Record<PermissionMode, string> = {
  ask: "Ask first",
  auto: "Run without asking",
  full: "Full access",
};

/** What each mode actually does, in one or two sentences. */
export const PERMISSION_DESCRIPTION: Record<PermissionMode, string> = {
  ask: "Asks you before it changes files or runs commands.",
  auto: "Changes files and runs commands on its own, within the agent's own limits: Codex and Antigravity keep commands in the project folder; Claude has no such limit.",
  full: "No limits: runs anything your user account can, including the network and files outside the project. Use only in projects you trust.",
};

/** What the mode helpers need of an agent (the phone's agents may lack options). */
export interface ModeAgent {
  provider: Provider;
  permissionMode?: string | null;
  configOptions?: ConfigOption[];
}

/** The plain modes every provider's own permission choices are shown as. */
export type PlainMode = "ask" | "edits" | "plan" | "auto" | "sandbox" | "full";

const LABEL: Record<PlainMode, string> = {
  ask: PERMISSION_LABEL.ask,
  edits: "Edit without asking",
  plan: "Plan only",
  auto: PERMISSION_LABEL.auto,
  sandbox: "Sandbox only",
  full: PERMISSION_LABEL.full,
};

const DESCRIPTION: Record<PlainMode, string> = {
  ask: PERMISSION_DESCRIPTION.ask,
  edits: "Changes files on its own; asks before running commands.",
  plan: "Reads and plans; changes nothing until you approve the plan.",
  auto: "Changes files and runs commands on its own.",
  sandbox: "Never asks; anything that needs more than the project folder just fails.",
  full: PERMISSION_DESCRIPTION.full,
};

/** What "Run without asking" means for each provider: its own safety limits, said plainly. */
const AUTO_DESCRIPTION: Partial<Record<Provider, string>> = {
  claude:
    "Changes files and runs commands on its own. Claude has no sandbox, so this already reaches the network and files outside the project.",
  codex:
    "Changes files and runs commands on its own in the project folder; Kvistcode approves anything that needs more.",
  local:
    "Changes files and runs commands on its own in the project folder; Kvistcode approves anything that needs more.",
  gemini: "Changes files and runs commands on its own, inside Antigravity's sandbox: project folder only, no network.",
};

/** Which of each provider's own permission values is which plain mode. */
const PLAIN_MODE: Partial<Record<Provider, Record<string, PlainMode>>> = {
  claude: { default: "ask", acceptEdits: "edits", plan: "plan", bypassPermissions: "auto" },
  codex: { untrusted: "ask", "on-request": "auto", never: "sandbox", "full-access": "full" },
  local: { untrusted: "ask", "on-request": "auto", never: "sandbox", "full-access": "full" },
  grok: { ask: "ask", auto: "auto" },
  // Antigravity's accept-edits has no sandbox: with Full access, Kvistcode approves its
  // commands, so there it is the Full access choice. "yolo" is the older Gemini CLI's.
  gemini: {
    default: "ask",
    "accept-edits": "edits",
    acceptEdits: "edits",
    autoEdit: "edits",
    auto: "auto",
    yolo: "auto",
    plan: "plan",
  },
};

export const isPermissionOption = (opt: ConfigOption) =>
  opt.category === "mode" && (opt.id === "mode" || opt.id === "approval");

function plainOf(agent: ModeAgent, value: string): PlainMode | undefined {
  const plain = PLAIN_MODE[agent.provider]?.[value];
  if (plain === "edits" && agent.provider === "gemini" && agent.permissionMode === "full") return "full";
  return plain;
}

/** The plain mode the agent is in right now (undefined when its provider isn't mapped). */
export function currentPlainMode(agent: ModeAgent): PlainMode | undefined {
  const opt = (agent.configOptions ?? []).find(isPermissionOption);
  return opt ? plainOf(agent, opt.currentValue) : undefined;
}

/** The agent runs with no limits right now: started (or switched) to Full access and still in it. */
export function isFullAccess(agent: ModeAgent): boolean {
  if (agent.permissionMode !== "full") return false;
  const now = currentPlainMode(agent);
  return now === undefined || now === "auto" || now === "full";
}

/**
 * The agent's session options with permission choices renamed to the shared plain words
 * ("Ask first", "Run without asking", "Full access", …), each described by what it actually
 * does. The values stay the provider's own; the provider's exact name moves into the hint.
 */
export function plainConfigOptions(agent: ModeAgent): ConfigOption[] {
  const options = agent.configOptions ?? [];
  if (!PLAIN_MODE[agent.provider]) return options;
  return options.map((opt) => {
    if (!isPermissionOption(opt)) return opt;
    return {
      ...opt,
      name: "Permissions",
      options: opt.options.map((o) => {
        const plain = plainOf(agent, o.value);
        if (!plain) return o;
        // The older Gemini CLI's "yolo" isn't Antigravity's sandboxed auto.
        const sandboxedAuto = agent.provider !== "gemini" || o.value === "auto";
        const what =
          plain === "auto" && sandboxedAuto
            ? (AUTO_DESCRIPTION[agent.provider] ?? DESCRIPTION.auto)
            : DESCRIPTION[plain];
        return {
          ...o,
          name: LABEL[plain],
          description: LABEL[plain] === o.name ? what : `${what} (“${o.name}”)`,
        };
      }),
    };
  });
}
