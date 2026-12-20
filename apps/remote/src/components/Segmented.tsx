import { cn } from "@/lib/cn";

/** A row of equal buttons, one picked (a radio group): "How agents report", "Appearance". */
export function Segmented<T extends string>({
  labelId,
  options,
  value,
  onChange,
}: {
  labelId: string;
  options: readonly { value: T; label: string }[];
  value: T;
  onChange: (value: T) => void;
}) {
  return (
    <div role="radiogroup" aria-labelledby={labelId} className="mt-2 grid grid-cols-3 gap-1 rounded-xl border border-line bg-panel p-1">
      {options.map((o) => (
        <button
          key={o.value}
          type="button"
          role="radio"
          aria-checked={o.value === value}
          onClick={() => onChange(o.value)}
          className={cn(
            "press h-11 min-w-0 truncate rounded-lg px-2 text-[13.5px] font-medium",
            o.value === value ? "bg-fg/12 font-semibold text-fg shadow-[inset_0_0_0_1px_color-mix(in_srgb,var(--text-1)_20%,transparent)]" : "text-muted",
          )}
        >
          {o.label}
        </button>
      ))}
    </div>
  );
}
