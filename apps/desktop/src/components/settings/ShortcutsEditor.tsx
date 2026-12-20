import { RotateCcw, X } from "lucide-react";
import { useState } from "react";
import { bindingFor, capsFor, SHORTCUTS, shortcutConflict, type ShortcutId } from "@/lib/shortcuts";
import type { Settings } from "@/lib/types";
import { cn, errorMessage, isMac, modKey } from "@/lib/utils";
import { useApp } from "@/store/app";
import { Button } from "../ui/button";
import { Kbd } from "../ui/kbd";
import { acceleratorCaps } from "./acceleratorLabels";
import { useHotkeyRecording } from "./HotkeyRecorder";

const FIXED_ROWS: { keys: string[]; label: string }[] = [
  { keys: [modKey, "1–9"], label: "Jump to an agent" },
  { keys: [modKey, "F"], label: "Find in this conversation" },
  { keys: [isMac ? "⌥" : "Alt", "↑", "↓"], label: "Previous or next agent" },
  { keys: ["Esc"], label: "Close, or stop the turn" },
];

/** Settings → Keyboard: every in-app shortcut, with change, reset and unassign. */
export function ShortcutsEditor({ settings }: { settings: Settings }) {
  const map = settings.shortcuts ?? {};
  const [warning, setWarning] = useState<{ id: ShortcutId; text: string } | null>(null);

  const save = async (id: ShortcutId, next: Record<string, string>) => {
    try {
      await useApp.getState().patchSettings({ shortcuts: next });
    } catch (e) {
      setWarning({ id, text: `Couldn't save: ${errorMessage(e)}` });
    }
  };
  const set = (id: ShortcutId, accelerator: string) => {
    const def = SHORTCUTS.find((s) => s.id === id)?.default ?? "";
    const next = { ...map };
    if (accelerator === def) delete next[id];
    else next[id] = accelerator;
    void save(id, next);
  };
  const change = (id: ShortcutId, accelerator: string) => {
    const taken = [
      { keys: settings.globalHotkey, label: "the global hotkey" },
      { keys: settings.voiceAssistant.hotkey, label: "the voice assistant's global hotkey" },
    ].filter((t) => t.keys.trim());
    const problem = shortcutConflict(id, accelerator, map, taken);
    if (problem) {
      setWarning({ id, text: problem });
      return;
    }
    setWarning(null);
    set(id, accelerator);
  };

  return (
    <>
      {SHORTCUTS.map((s) => (
        <ShortcutRow
          key={s.id}
          label={s.label}
          caps={capsFor(s.id, map)}
          resetTo={s.id in map ? s.default : null}
          warning={warning?.id === s.id ? warning.text : null}
          onRecord={(acc) => change(s.id, acc)}
          onReset={() => {
            setWarning(null);
            change(s.id, s.default);
          }}
          onUnassign={
            bindingFor(s.id, map) !== ""
              ? () => {
                  setWarning(null);
                  void save(s.id, { ...map, [s.id]: "" });
                }
              : null
          }
        />
      ))}
      {FIXED_ROWS.map((r) => (
        <div key={r.label} className="flex items-center justify-between gap-3 px-4 py-2.5">
          <span className="min-w-0 text-body text-muted">{r.label}</span>
          <span className="flex shrink-0 items-center gap-2">
            <span className="text-meta text-steel">Fixed</span>
            <span className="flex gap-1">
              {r.keys.map((k) => (
                <Kbd key={k}>{k}</Kbd>
              ))}
            </span>
          </span>
        </div>
      ))}
    </>
  );
}

/** One shortcut: press its keys to change them; × (on hover or focus) unassigns, Reset restores the default. */
function ShortcutRow({
  label,
  caps,
  resetTo,
  warning,
  onRecord,
  onReset,
  onUnassign,
}: {
  label: string;
  caps: string[];
  /** The default, when the shortcut was changed (null: it is the default). */
  resetTo: string | null;
  warning: string | null;
  onRecord: (accelerator: string) => void;
  onReset: () => void;
  onUnassign: (() => void) | null;
}) {
  const { recording, hint, toggle, stop } = useHotkeyRecording(onRecord);
  return (
    <div className="group px-4 py-2.5">
      <div className="flex items-center justify-between gap-3">
        <span className="min-w-0 text-body text-muted">{label}</span>
        <span className="flex shrink-0 items-center gap-1">
          {resetTo !== null && (
            <Button
              size="icon-sm"
              variant="ghost"
              aria-label={`Reset ${label} to ${resetTo ? acceleratorCaps(resetTo, isMac).join(" ") : "not set"}`}
              title="Reset to default"
              onClick={onReset}
            >
              <RotateCcw />
            </Button>
          )}
          <button
            type="button"
            aria-label={`${label}: ${caps.length ? caps.join(" ") : "not set"}. Press to change`}
            aria-pressed={recording}
            title="Click, then press the new keys"
            onClick={toggle}
            onBlur={stop}
            className={cn(
              "flex h-8 min-w-[88px] items-center justify-center gap-1 rounded-md border px-2 transition-colors",
              recording
                ? "border-accent bg-accent/10 text-accent"
                : "border-transparent hover:border-line hover:bg-raised focus-visible:border-line",
            )}
          >
            {recording ? (
              <span className="text-meta">Press keys…</span>
            ) : caps.length > 0 ? (
              caps.map((k) => <Kbd key={k}>{k}</Kbd>)
            ) : (
              <span className="text-meta text-steel">Not set</span>
            )}
          </button>
          <Button
            size="icon-sm"
            variant="ghost"
            aria-label={`Unassign ${label}`}
            title="Unassign"
            disabled={!onUnassign}
            onClick={() => onUnassign?.()}
            className="opacity-0 transition-opacity focus-visible:opacity-100 group-hover:opacity-100 disabled:invisible"
          >
            <X />
          </Button>
        </span>
      </div>
      {recording && (
        <p role="status" className="mt-1.5 text-right text-meta text-steel">
          {hint ?? "Press the shortcut, or Esc to cancel"}
        </p>
      )}
      {warning && (
        <p role="alert" className="mt-1.5 text-meta leading-[16px] text-err">
          {warning}
        </p>
      )}
    </div>
  );
}
