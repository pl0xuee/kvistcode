import { ChevronDown, SlidersHorizontal } from "lucide-react";
import { useState, type ReactNode } from "react";
import { attempt } from "@/lib/actions";
import { api } from "@/lib/api";
import type { Agent, ConfigOption } from "@/lib/types";
import { isRememberableOption } from "@/lib/configMemory";
import { isPermissionOption } from "@/lib/permissionModes";
import { formatTokens } from "@/lib/format";
import {
  choiceHint,
  choiceName,
  isEffortOption,
  isModelOption,
  menuNote,
  switchNeedsNote,
  unlistedModelHint,
} from "@/lib/modelGuide";
import { cn } from "@/lib/utils";
import { useIdentity } from "@/hooks/useIdentity";
import { ConfirmDialog } from "../ui/alert-dialog";
import { Button } from "../ui/button";
import {
  DropdownMenu,
  DropdownMenuCheckItem,
  DropdownMenuContent,
  DropdownMenuLabel,
  DropdownMenuRadioRow,
  DropdownMenuSeparator,
  DropdownMenuSub,
  DropdownMenuSubContent,
  DropdownMenuSubTrigger,
  DropdownMenuTrigger,
} from "../ui/menu";
import { Tooltip } from "../ui/tooltip";
import { canCompact, compactContext } from "./compact";

/** Compact dropdown for one of the agent's session config options (model, mode, effort…). */
export function ConfigSelect({
  agent,
  option,
  effort,
  compact,
}: {
  agent: Agent;
  option: ConfigOption;
  /** The model's chip also holds the effort (see `pairModelEffort`): one chip, one menu. */
  effort?: ConfigOption | null;
  /** Narrow composer: shorter label. */
  compact?: boolean;
}) {
  const current = option.options.find((o) => o.value === option.currentValue);
  const identity = useIdentity(agent.provider, agent.customAgentId);
  const remembered = agent.provider !== "local" && isRememberableOption(option);
  const warn =
    option.currentValue === "bypassPermissions" ||
    option.currentValue === "never" ||
    option.currentValue === "full-access";
  const [pick, switchDialog] = useOptionPicker(agent);
  const note = menuNote(agent, option);
  const toggle = onOff(option);
  if (toggle) {
    const on = option.currentValue === toggle.on;
    return (
      <Tooltip
        content={`${option.name} is ${on ? "on" : "off"}. Click to turn it ${on ? "off" : "on"}${remembered ? `. New ${identity.short} agents start with your last choice` : ""}`}
      >
        <button
          type="button"
          aria-pressed={on}
          aria-label={option.name}
          onClick={() => setOption(agent, option, on ? toggle.off : toggle.on)}
          className={cn(
            "inline-flex h-6 items-center gap-1.5 rounded-md px-1.5 text-meta transition-colors minimal:h-7 minimal:rounded-lg minimal:px-2 minimal:text-small",
            on ? "bg-accent/10 text-accent hover:bg-accent/15" : "text-steel hover:bg-raised hover:text-fg",
          )}
        >
          <span
            className={cn("h-1.5 w-1.5 shrink-0 rounded-full", on ? "bg-accent" : "bg-line-strong minimal:hidden")}
            aria-hidden
          />
          <span className={cn("truncate", compact ? "max-w-[96px]" : "max-w-[130px]")}>{option.name}</span>
        </button>
      </Tooltip>
    );
  }
  const label = current ? choiceName(current.name, current.value) : option.currentValue;
  // "Default" or "None" says nothing on its own: name the option too.
  const bare = /^(default|none)\b/i.test(label);
  const suffix = effort ? effortSuffix(effort) : null;
  return (
    <DropdownMenu>
      <Tooltip content={effort ? `${option.name} and ${effort.name.toLowerCase()}` : option.name}>
        <DropdownMenuTrigger asChild>
          <button
            type="button"
            aria-label={
              effort ? `${option.name}: ${label}, ${effort.name}: ${currentName(effort)}` : `${option.name}: ${label}`
            }
            className={cn(
              "inline-flex h-6 min-w-0 items-center gap-1 rounded-md px-1.5 text-meta text-muted transition-colors hover:bg-raised hover:text-fg data-[state=open]:bg-raised data-[state=open]:text-fg minimal:h-7 minimal:rounded-lg minimal:px-2 minimal:text-small",
              warn && "text-warn hover:text-warn",
            )}
          >
            {/* Fixed caps, never taken from the label's own width: the model name gives way, the effort stays whole. */}
            <span
              className={cn(
                "flex min-w-0",
                effort ? (compact ? "max-w-[136px]" : "max-w-[190px]") : compact ? "max-w-[96px]" : "max-w-[130px]",
              )}
            >
              <span className="min-w-0 truncate">
                {bare && <span className="text-steel">{option.name}: </span>}
                {label}
              </span>
              {suffix && <span className="shrink-0 whitespace-pre text-steel">{` · ${suffix}`}</span>}
            </span>
            <ChevronDown className="h-3 w-3 shrink-0 text-steel" />
          </button>
        </DropdownMenuTrigger>
      </Tooltip>
      <DropdownMenuContent align="start" side="top" className={modelMenuWidth(effort)}>
        <OptionItems agent={agent} option={option} effort={effort} pick={pick} />
        <MenuNotes
          notes={[note, effort ? menuNote(agent, effort) : null]}
          remembered={remembered || (!!effort && agent.provider !== "local" && isRememberableOption(effort))}
          who={identity.short}
        />
      </DropdownMenuContent>
      {switchDialog}
    </DropdownMenu>
  );
}

/**
 * Pairs the model option with the effort option, so the composer shows both as one chip with one menu. Returns the
 * options without the effort (it rides along with the model) and the effort option; or the options unchanged when
 * there is no model to pair it with, or no effort (Grok, local models, Gemini).
 */
export function pairModelEffort(options: ConfigOption[]): {
  options: ConfigOption[];
  modelId: string | null;
  effort: ConfigOption | null;
} {
  const model = options.find((o) => isModelOption(o) && !onOff(o));
  const effort = options.find((o) => o !== model && isEffortOption(o) && !isModelOption(o) && !onOff(o));
  if (!model || !effort) return { options, modelId: null, effort: null };
  return { options: options.filter((o) => o !== effort), modelId: model.id, effort };
}

/** What the model chip shows after the model name: the effort, unless it is just the default. */
export function effortSuffix(effort: ConfigOption): string | null {
  const name = currentName(effort);
  return name && !/^(default|auto)\b/i.test(name) ? name : null;
}

const currentName = (option: ConfigOption) => {
  const current = option.options.find((o) => o.value === option.currentValue);
  return current ? choiceName(current.name, current.value) : option.currentValue;
};

/** The choices of one option; with `effort`, the model's choices and then an effort section. */
function OptionItems({
  agent,
  option,
  effort,
  pick,
}: {
  agent: Agent;
  option: ConfigOption;
  effort?: ConfigOption | null;
  pick: (option: ConfigOption, value: string) => void;
}) {
  const permission = isPermissionOption(option);
  return (
    <>
      <DropdownMenuLabel>{option.name}</DropdownMenuLabel>
      {option.options.map((o) => (
        <DropdownMenuCheckItem
          key={o.value}
          checked={o.value === option.currentValue}
          description={o.description || choiceHint(agent, option, o.value) || unlistedModelHint(o.name, o.value)}
          wrap={permission}
          onSelect={() => pick(option, o.value)}
        >
          {choiceName(o.name, o.value)}
        </DropdownMenuCheckItem>
      ))}
      {effort && (
        <>
          <DropdownMenuSeparator />
          <DropdownMenuLabel>{effort.name}</DropdownMenuLabel>
          <EffortChoices agent={agent} effort={effort} pick={pick} />
        </>
      )}
    </>
  );
}

/**
 * Whether the effort levels fit one row of the menu (288px wide, or 320px with `wide`): a few names, at about 6.5px a
 * letter plus 14px of padding each. Otherwise they get a list like the models, so no level is ever cut short.
 */
export function effortInRow(effort: ConfigOption, wide = false): boolean {
  const width = effort.options.reduce((sum, o) => sum + o.name.length * 6.5 + 14, 0);
  return effort.options.length <= 6 && width <= (wide ? 296 : 264);
}

/** The model and effort menu's width: a little wider when that keeps the effort levels in one row (a list of six
 * two-line levels made the menu taller than the window). */
export function modelMenuWidth(effort: ConfigOption | null | undefined): string {
  if (!effort) return "w-64";
  return !effortInRow(effort) && effortInRow(effort, true) ? "w-80" : "w-72";
}

/** The effort levels: a row of radios (arrows move along it) with the hint of the one in focus under it. */
function EffortChoices({
  agent,
  effort,
  pick,
}: {
  agent: Agent;
  effort: ConfigOption;
  pick: (option: ConfigOption, value: string) => void;
}) {
  const [focus, setFocus] = useState<string | null>(null);
  const hintOf = (v: string) => effort.options.find((o) => o.value === v)?.description || choiceHint(agent, effort, v);
  if (!effortInRow(effort, true))
    return effort.options.map((o) => (
      <DropdownMenuCheckItem
        key={o.value}
        checked={o.value === effort.currentValue}
        description={hintOf(o.value)}
        onSelect={() => pick(effort, o.value)}
      >
        {o.name}
      </DropdownMenuCheckItem>
    ));
  const hint = hintOf(focus ?? effort.currentValue);
  return (
    <>
      <DropdownMenuRadioRow
        label={effort.name}
        value={effort.currentValue}
        choices={effort.options.map((o) => ({ value: o.value, name: o.name, hint: hintOf(o.value) }))}
        onPick={(v) => pick(effort, v)}
        onFocusChoice={setFocus}
      />
      {/* Always one line tall, so the menu doesn't jump as the focus moves along the row. */}
      <p className="h-7 truncate px-2 pt-1.5 text-micro leading-4 text-steel" title={hint ?? undefined}>
        {hint}
      </p>
    </>
  );
}

/** The lines under a menu: when to use it, and that new agents start with the last choice. */
function MenuNotes({ notes, remembered, who }: { notes: (string | null)[]; remembered: boolean; who: string }) {
  const shown = notes.filter((n): n is string => !!n);
  if (shown.length === 0 && !remembered) return null;
  return (
    <div className="space-y-1 border-t border-line px-2.5 pb-1 pt-2 text-micro leading-[15px] text-steel">
      {shown.map((n) => (
        <p key={n}>{n}</p>
      ))}
      {remembered && <p>New {who} agents start with your last choice</p>}
    </div>
  );
}

/** The values of an option that is only On or Off, shown as a named switch instead of a menu. */
export function onOff(option: ConfigOption): { on: string; off: string } | null {
  if (option.options.length !== 2) return null;
  const on = option.options.find((o) => o.name.trim().toLowerCase() === "on");
  const off = option.options.find((o) => o.name.trim().toLowerCase() === "off");
  return on && off ? { on: on.value, off: off.value } : null;
}

function setOption(agent: Agent, option: ConfigOption, value: string) {
  void attempt(`Couldn't change ${option.name.toLowerCase()}`, () => api.setAgentConfig(agent.id, option.id, value));
}

/**
 * Picks an option's value. Changing a Claude agent's model on a long conversation first asks: the new
 * model has to re-read all of it once, so compacting first is cheaper. Render `dialog` next to the menu.
 */
function useOptionPicker(agent: Agent) {
  const [pending, setPending] = useState<{ option: ConfigOption; value: string } | null>(null);
  const pick = (option: ConfigOption, value: string) => {
    if (switchNeedsNote(agent, option, value)) setPending({ option, value });
    else setOption(agent, option, value);
  };
  const dialog = pending && (
    <ConfirmDialog
      open
      onOpenChange={(open) => !open && setPending(null)}
      title="Switch model now?"
      description={`This conversation is about ${formatTokens(agent.contextUsed ?? 0)} tokens long. The new model has to read all of it again, which costs more than a normal message. Switching at a natural break, or after compacting, is cheaper.`}
      confirmLabel="Switch anyway"
      onConfirm={() => {
        setOption(agent, pending.option, pending.value);
        setPending(null);
      }}
    >
      {canCompact(agent) && (
        <Button
          variant="secondary"
          onClick={() => {
            void compactContext(agent);
            setPending(null);
          }}
        >
          Compact first
        </Button>
      )}
    </ConfirmDialog>
  );
  return [pick, dialog] as const;
}

/** "+" menu holding session options that don't fit inline on narrow composers. */
export function ConfigOverflowMenu({
  agent,
  options,
  modelId,
  effort,
  extra,
}: {
  agent: Agent;
  options: ConfigOption[];
  /** The model option (by id) carries `effort` in its submenu, as its chip would. */
  modelId?: string | null;
  effort?: ConfigOption | null;
  /** More entries after the options (the Helpers submenu). */
  extra?: ReactNode;
}) {
  const identity = useIdentity(agent.provider, agent.customAgentId);
  const [pick, switchDialog] = useOptionPicker(agent);
  if (options.length === 0 && !extra) return null;
  return (
    <DropdownMenu>
      <Tooltip content="More session options">
        <DropdownMenuTrigger asChild>
          <button
            type="button"
            aria-label="More session options"
            className="inline-flex h-6 w-6 items-center justify-center rounded-md text-muted transition-colors hover:bg-raised hover:text-fg data-[state=open]:bg-raised data-[state=open]:text-fg minimal:h-7 minimal:w-7 minimal:rounded-lg"
          >
            <SlidersHorizontal className="h-3.5 w-3.5" />
          </button>
        </DropdownMenuTrigger>
      </Tooltip>
      <DropdownMenuContent align="start" side="top" className="w-60">
        <DropdownMenuLabel>Session options</DropdownMenuLabel>
        {options.map((opt) => {
          const current = opt.options.find((o) => o.value === opt.currentValue);
          const toggle = onOff(opt);
          if (toggle) {
            const on = opt.currentValue === toggle.on;
            return (
              <DropdownMenuCheckItem
                key={opt.id}
                checked={on}
                description={
                  agent.provider !== "local" && isRememberableOption(opt)
                    ? `New ${identity.short} agents start with your last choice`
                    : undefined
                }
                onSelect={() => setOption(agent, opt, on ? toggle.off : toggle.on)}
              >
                {opt.name}
              </DropdownMenuCheckItem>
            );
          }
          const withEffort = effort && opt.id === modelId ? effort : null;
          const suffix = withEffort ? effortSuffix(withEffort) : null;
          return (
            <DropdownMenuSub key={opt.id}>
              <DropdownMenuSubTrigger>
                <span className="shrink-0">{opt.name}</span>
                <span className="ml-auto flex min-w-0 max-w-[140px] pl-3 text-meta text-steel">
                  <span className="min-w-0 truncate">{current ? choiceName(current.name, current.value) : opt.currentValue}</span>
                  {suffix && <span className="shrink-0 whitespace-pre">{` · ${suffix}`}</span>}
                </span>
              </DropdownMenuSubTrigger>
              <DropdownMenuSubContent className={withEffort ? "w-72" : undefined}>
                <OptionItems agent={agent} option={opt} effort={withEffort} pick={pick} />
              </DropdownMenuSubContent>
            </DropdownMenuSub>
          );
        })}
        {extra}
      </DropdownMenuContent>
      {switchDialog}
    </DropdownMenu>
  );
}
