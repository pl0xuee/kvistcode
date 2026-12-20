import { forwardRef, Fragment, type ButtonHTMLAttributes, type ReactNode } from "react";
import { cn } from "@/lib/cn";
import { Icon, Spinner, type IconName } from "./Icon";

export type ButtonVariant = "primary" | "secondary" | "ghost" | "danger" | "ok" | "warn" | "outline";
export type ButtonSize = "sm" | "md" | "lg";

const VARIANTS: Record<ButtonVariant, string> = {
  primary: "bg-fg text-(--bg-0) font-semibold",
  secondary: "bg-raised text-fg border border-line-strong edge",
  ghost: "text-muted active:bg-raised",
  danger: "bg-err/12 text-err border border-err/35",
  ok: "bg-ok/12 text-ok border border-ok/35",
  warn: "bg-warn/14 text-warn border border-warn/40 font-semibold",
  outline: "border border-line-strong text-fg",
};

const SIZES: Record<ButtonSize, string> = {
  sm: "hit h-9 px-3 text-body rounded-xl gap-1.5",
  md: "h-11 px-4 text-copy rounded-xl gap-2",
  lg: "h-[52px] px-5 text-page rounded-2xl gap-2",
};

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  icon?: IconName;
  loading?: boolean;
  children?: ReactNode;
}

export const Button = forwardRef<HTMLButtonElement, ButtonProps>(function Button(
  { variant = "secondary", size = "md", icon, loading, className, children, disabled, type = "button", ...rest },
  ref,
) {
  return (
    <button
      ref={ref}
      type={type}
      disabled={disabled || loading}
      aria-busy={loading || undefined}
      className={cn(
        "press relative inline-flex min-w-0 shrink-0 items-center justify-center overflow-hidden font-medium whitespace-nowrap select-none disabled:opacity-45",
        VARIANTS[variant],
        SIZES[size],
        className,
      )}
      {...rest}
    >
      {loading ? <Spinner size={size === "sm" ? 14 : 16} className="shrink-0" /> : icon ? <Icon name={icon} size={size === "sm" ? 16 : 18} className="shrink-0" /> : null}
      {children !== undefined && children !== null && <span className="min-w-0 truncate">{children}</span>}
    </button>
  );
});

/** Text with a line-break chance after each "/", so a long path wraps at a folder rather than mid-name. */
export function breakAfterSlashes(text: string): ReactNode {
  if (!text.includes("/")) return text;
  return text.split("/").flatMap((part, i) => (i === 0 ? [part] : [<Fragment key={i}>/<wbr /></Fragment>, part]));
}

/** 44×44 icon-only button for headers and toolbars. */
export const IconButton = forwardRef<
  HTMLButtonElement,
  ButtonHTMLAttributes<HTMLButtonElement> & { icon: IconName; label: string; badge?: number | null; tone?: "default" | "warn" }
>(function IconButton({ icon, label, badge, tone = "default", className, type = "button", ...rest }, ref) {
  return (
    <button
      ref={ref}
      type={type}
      aria-label={badge ? `${label}, ${badge} waiting` : label}
      className={cn(
        "press relative inline-flex h-11 w-11 shrink-0 items-center justify-center rounded-xl text-muted active:bg-raised active:text-fg",
        className,
      )}
      {...rest}
    >
      <Icon name={icon} size={22} />
      {badge ? (
        <span
          className={cn(
            "absolute top-1 right-0.5 inline-flex h-[18px] min-w-[18px] items-center justify-center rounded-full px-1 text-micro font-bold tabular ring-2 ring-base",
            tone === "warn" ? "bg-warn text-warn-fg" : "bg-accent text-accent-fg",
          )}
          aria-hidden
        >
          {badge > 99 ? "99+" : badge}
        </span>
      ) : null}
    </button>
  );
});
