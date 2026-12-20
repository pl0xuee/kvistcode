import { Zap } from "lucide-react";
import { PERMISSION_LABEL } from "@/lib/permissionModes";
import { cn } from "@/lib/utils";
import { Switch } from "./ui/switch";

/**
 * How agents started by a schedule or a trigger handle approvals: asking first, or running without
 * asking. One switch with a line under it that says what it means for this kind of run.
 */
export function RunWithoutAsking({
  checked,
  onChange,
  onNote,
  offNote,
}: {
  checked: boolean;
  onChange: (on: boolean) => void;
  /** Shown as a warning while it is on. */
  onNote: string;
  offNote: string;
}) {
  return (
    <div className="rounded-xl border border-line bg-base/40 px-3 py-2.5">
      <label className="flex items-center gap-2 text-small text-fg">
        <Switch checked={checked} onCheckedChange={onChange} aria-label={PERMISSION_LABEL.auto} />
        <Zap className={cn("h-3.5 w-3.5", checked ? "text-warn" : "text-steel")} />
        {PERMISSION_LABEL.auto}
      </label>
      <p role="note" className={cn("mt-1.5 text-meta", checked ? "text-warn" : "text-steel")}>
        {checked ? onNote : offNote}
      </p>
    </div>
  );
}
