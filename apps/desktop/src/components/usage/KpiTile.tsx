import type { ReactNode } from "react";

export function KpiTile({
  label,
  value,
  sub,
  icon,
}: {
  label: string;
  value: ReactNode;
  sub?: ReactNode;
  icon: ReactNode;
}) {
  return (
    <div className="relative overflow-hidden rounded-xl border border-line bg-card px-4 py-3.5 edge">
      <div className="flex min-w-0 items-center gap-1.5 eyebrow text-steel [&_svg]:h-3.5 [&_svg]:w-3.5 [&_svg]:shrink-0">
        {icon}
        <span className="truncate">{label}</span>
      </div>
      <div className="mt-2 text-display font-semibold leading-none tracking-tight text-fg tabular">{value}</div>
      {sub && (
        <div className="mt-1.5 truncate text-meta text-muted" title={typeof sub === "string" ? sub : undefined}>
          {sub}
        </div>
      )}
    </div>
  );
}
