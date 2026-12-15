/** Session options (mode / model / reasoning effort …): whatever each provider advertises. */
import type { ConfigOption } from "./types";

/** Display name of an option's current value (falls back to the raw value). */
export function choiceName(o: ConfigOption): string {
  const v = o.currentValue;
  return modelName(o.options.find((c) => c.value === v)?.name ?? v, v);
}

/**
 * A choice's display name. Claude Code lists a model it no longer offers in a conversation
 * by its ID ("claude-opus-5-5"): shown as "Opus 5.5" instead.
 */
export function modelName(name: string, value: string): string {
  if (name !== value) return name;
  const m = /^claude-(opus|sonnet|haiku|fable)-(\d+)(?:-(\d{1,2}))?(?:-\d{8})?$/.exec(value);
  if (!m) return name;
  return `${m[1][0].toUpperCase()}${m[1].slice(1)} ${m[2]}${m[3] ? `.${m[3]}` : ""}`;
}

/** The hint under a model shown only by its ID (see [`modelName`]): in use, but no longer offered. */
export function unlistedModelHint(name: string, value: string): string | null {
  return name === value && modelName(name, value) !== name
    ? "In use, but Claude Code no longer offers it in this conversation"
    : null;
}

/** The options worth showing: ones with at least one choice. */
export function visibleOptions(options: ConfigOption[] | undefined): ConfigOption[] {
  return (options ?? []).filter((o) => Array.isArray(o.options) && o.options.length > 0);
}

/** The values of an option that is only On or Off: shown as a switch, not a list to pick from. */
export function onOff(o: ConfigOption): { on: string; off: string } | null {
  if (o.options.length !== 2) return null;
  const on = o.options.find((c) => c.name.trim().toLowerCase() === "on");
  const off = o.options.find((c) => c.name.trim().toLowerCase() === "off");
  return on && off ? { on: on.value, off: off.value } : null;
}

export function applyConfigValue<T extends { id: string; currentValue: string }>(options: T[], optionId: string, value: string): T[] {
  return options.map((o) => (o.id === optionId ? { ...o, currentValue: value } : o));
}
