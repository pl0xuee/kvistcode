import { Icon, type IconName } from "../Icon";

/**
 * An open request whose buttons live in the dock above the message box: the timeline keeps one muted
 * line as the record, so the request isn't shown twice.
 */
export function DockedNote({ icon, label, text }: { icon: IconName; label: string; text: string }) {
  return (
    <p className="flex min-h-10 items-center gap-2.5 rounded-xl border border-line/70 px-3 py-2 text-[13px] leading-5">
      <Icon name={icon} size={16} className="shrink-0 text-warn" />
      <span className="min-w-0 flex-1 truncate text-muted">
        <span className="sr-only">{label}: </span>
        {text}
      </span>
      <span className="inline-flex shrink-0 items-center gap-1 text-steel">
        Answer below
        <Icon name="arrowDown" size={14} />
      </span>
    </p>
  );
}
