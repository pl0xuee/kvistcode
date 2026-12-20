import type { PermissionOption } from "./types";

// One set of words for an approval on every surface (dock, card, Needs you, tiles):
//   Allow once · Always allow <what> · Deny · Deny with a note
// Providers word their options in their own way ("Yes", "Allow for this session", "No, and tell Claude
// what to do"); that wording goes in the button's tooltip.

/** "Yes, allow all edits this session" → "all edits this session"; null when the name doesn't start with an allow. */
function allowScope(name: string): string | null {
  const m = /^(?:yes\b[,:]?\s*(?:and\s+)?)?(?:always\s+)?allow(?:ed)?\b[,:]?\s*(.*)$/i.exec(name.trim());
  return m ? m[1].trim() : null;
}

function plainLabel(o: PermissionOption, options: readonly PermissionOption[]): string {
  switch (o.kind) {
    case "allow_once":
      return "Allow once";
    case "reject_once":
      return "Deny";
    case "reject_always":
      // Codex offers "Deny" and "Deny and stop": the second keeps its own name.
      if (!options.some((x) => x.kind === "reject_once")) return "Deny";
      return /^deny\b/i.test(o.name.trim()) ? o.name.trim() : "Always deny";
    case "allow_always": {
      const scope = allowScope(o.name);
      if (scope === null) return o.name;
      if (!scope) return "Always allow";
      // Scoped to the session: "always" would overstate it.
      if (/\bsession\b/i.test(scope)) return `Allow ${scope}`;
      return `Always allow ${scope}`;
    }
  }
}

/**
 * The button label of an approval option. Two options that would read the same keep the provider's own names.
 * Not for plan approvals: those have their own words (planChoices).
 */
export function optionLabel(o: PermissionOption, options: readonly PermissionOption[]): string {
  const label = plainLabel(o, options);
  const clash = options.some((x) => x.id !== o.id && plainLabel(x, options) === label);
  return clash ? o.name : label;
}

/** What a settled approval reads: "Allowed once", "Denied". Codex's "Deny and stop" also ends the turn. */
export function resolvedLabel(o: PermissionOption): string {
  switch (o.kind) {
    case "allow_once":
      return "Allowed once";
    case "allow_always":
      return /\bsession\b/i.test(o.name) ? "Allowed this session" : "Always allowed";
    case "reject_once":
      return "Denied";
    case "reject_always":
      return /\bstop\b/i.test(o.name) ? "Denied and stopped" : "Always denied";
  }
}

/** The provider's own wording, as a tooltip, when the label says it differently. */
export function optionTooltip(o: PermissionOption, options: readonly PermissionOption[]): string | undefined {
  return optionLabel(o, options) === o.name ? undefined : o.name;
}

/** The title says nothing the command doesn't: "npm test" or "Run npm test" for `npm test`. */
export function sameAsCommand(title: string, command: string | null | undefined): boolean {
  if (!command) return false;
  const t = title.trim();
  const c = command.trim();
  return t === c || t.replace(/^run\s+/i, "") === c;
}
