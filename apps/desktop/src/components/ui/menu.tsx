// Shared styling for dropdown + context menus.
import * as CM from "@radix-ui/react-context-menu";
import * as DM from "@radix-ui/react-dropdown-menu";
import { Check, ChevronRight } from "lucide-react";
import type { KeyboardEvent, ReactNode } from "react";
import { cn } from "@/lib/utils";

const baseClass =
  "anim-pop z-[70] min-w-[200px] max-w-[calc(100vw-16px)] overflow-y-auto overscroll-contain rounded-xl border border-line-strong bg-raised/95 p-1 text-body text-fg shadow-[0_16px_48px_-8px_rgba(0,0,0,0.55)] backdrop-blur-xl edge";
// Each menu kind sets its own variable for the room left in the window: a menu taller than that scrolls.
const contentClass = `${baseClass} max-h-[calc(var(--radix-dropdown-menu-content-available-height)-8px)]`;
const contextClass = `${baseClass} max-h-[calc(var(--radix-context-menu-content-available-height)-8px)]`;
const itemClass =
  "relative flex h-8 cursor-default select-none items-center gap-2 rounded-lg px-2 outline-none transition-colors data-[highlighted]:bg-gunmetal data-[disabled]:opacity-45 [&_svg]:h-4 [&_svg]:w-4 [&_svg]:shrink-0 [&_svg]:text-steel data-[highlighted]:[&_svg]:text-fg";
const dangerClass = "text-err data-[highlighted]:bg-err/15 [&_svg]:!text-err";

export const DropdownMenu = DM.Root;
export const DropdownMenuTrigger = DM.Trigger;
export const DropdownMenuSub = DM.Sub;

export function DropdownMenuContent({
  children,
  className,
  align = "start",
  side,
  sideOffset = 6,
  onCloseAutoFocus,
}: {
  children: ReactNode;
  className?: string;
  align?: "start" | "center" | "end";
  side?: "top" | "right" | "bottom" | "left";
  sideOffset?: number;
  /** Call `e.preventDefault()` to keep focus off the trigger on close (a popover is opening instead). */
  onCloseAutoFocus?: (e: Event) => void;
}) {
  return (
    <DM.Portal>
      <DM.Content
        align={align}
        side={side}
        sideOffset={sideOffset}
        collisionPadding={8}
        onCloseAutoFocus={onCloseAutoFocus}
        className={cn(contentClass, className)}
      >
        {children}
      </DM.Content>
    </DM.Portal>
  );
}

export function DropdownMenuItem({
  children,
  onSelect,
  danger,
  disabled,
  shortcut,
  className,
}: {
  children: ReactNode;
  onSelect?: (e: Event) => void;
  danger?: boolean;
  disabled?: boolean;
  shortcut?: string;
  className?: string;
}) {
  return (
    <DM.Item onSelect={onSelect} disabled={disabled} className={cn(itemClass, danger && dangerClass, className)}>
      {children}
      {shortcut && <span className="ml-auto pl-4 text-micro text-steel">{shortcut}</span>}
    </DM.Item>
  );
}

export function DropdownMenuCheckItem({
  children,
  checked,
  onSelect,
  description,
  wrap = false,
  disabled,
}: {
  children: ReactNode;
  checked: boolean;
  onSelect: () => void;
  description?: string | null;
  /** Show the whole description (short ones that must be read in full, like permission limits). */
  wrap?: boolean;
  /** Shown but not pickable here (say why in `description`). */
  disabled?: boolean;
}) {
  return (
    <DM.Item onSelect={onSelect} disabled={disabled} className={cn(itemClass, "h-auto min-h-8 py-1.5")}>
      <span className="flex w-4 shrink-0 justify-center">{checked && <Check className="!text-accent" />}</span>
      <span className="flex min-w-0 flex-col">
        <span>{children}</span>
        {description && (
          // Some descriptions run to a paragraph (sub-agent instructions); keep the menu short.
          <span title={description} className={cn("max-w-72 text-meta text-steel", !wrap && "line-clamp-2")}>
            {description}
          </span>
        )}
      </span>
    </DM.Item>
  );
}

export function DropdownMenuLabel({ children }: { children: ReactNode }) {
  return <DM.Label className="px-2 pb-1 pt-1.5 eyebrow text-steel">{children}</DM.Label>;
}

export function DropdownMenuSeparator() {
  return <DM.Separator className="-mx-1 my-1 h-px bg-line" />;
}

export function DropdownMenuSubTrigger({ children }: { children: ReactNode }) {
  return (
    <DM.SubTrigger className={cn(itemClass, "data-[state=open]:bg-gunmetal")}>
      {children}
      <ChevronRight className="ml-auto" />
    </DM.SubTrigger>
  );
}

export function DropdownMenuSubContent({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <DM.Portal>
      <DM.SubContent sideOffset={6} className={cn(contentClass, className)}>
        {children}
      </DM.SubContent>
    </DM.Portal>
  );
}

/** Moves focus along a row of menu items with Left / Right (Up / Down still walk every item, as in any menu). */
function onRowKeyDown(e: KeyboardEvent<HTMLDivElement>) {
  if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
  const items = Array.from(e.currentTarget.querySelectorAll<HTMLElement>("[role=menuitemradio]:not([data-disabled])"));
  const at = items.indexOf(document.activeElement as HTMLElement);
  if (at < 0) return;
  e.preventDefault();
  e.stopPropagation();
  items[(at + (e.key === "ArrowRight" ? 1 : -1) + items.length) % items.length]?.focus();
}

/**
 * A few short choices side by side in a menu (an effort level, say), one of them checked. Each is a menu radio item,
 * so arrows, Enter and type-ahead work as for the rest of the menu.
 */
export function DropdownMenuRadioRow({
  label,
  value,
  choices,
  onPick,
  onFocusChoice,
}: {
  /** Accessible name of the group. */
  label: string;
  value: string;
  choices: { value: string; name: string; hint?: string | null }[];
  onPick: (value: string) => void;
  /** The choice in focus (hovered or reached by keyboard), or null once focus leaves the row. */
  onFocusChoice?: (value: string | null) => void;
}) {
  return (
    <DM.RadioGroup
      value={value}
      aria-label={label}
      onKeyDown={onRowKeyDown}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) onFocusChoice?.(null);
      }}
      className="mx-1 flex gap-0.5 rounded-[10px] border border-line bg-base/70 p-0.5"
    >
      {choices.map((c) => (
        <DM.RadioItem
          key={c.value}
          value={c.value}
          textValue={c.name}
          aria-description={c.hint ?? undefined}
          onSelect={() => onPick(c.value)}
          onFocus={() => onFocusChoice?.(c.value)}
          className={cn(
            "flex h-7 min-w-0 flex-auto cursor-default select-none items-center justify-center rounded-md px-1.5 text-meta leading-4 text-muted outline-none transition-colors",
            "data-[highlighted]:bg-gunmetal data-[highlighted]:text-fg",
            "data-[state=checked]:bg-accent/15 data-[state=checked]:font-semibold data-[state=checked]:text-accent",
          )}
        >
          <span className="truncate">{c.name}</span>
        </DM.RadioItem>
      ))}
    </DM.RadioGroup>
  );
}

// ---------------------------------------------------------------- context menu

export const ContextMenu = CM.Root;
export const ContextMenuTrigger = CM.Trigger;
export const ContextMenuSub = CM.Sub;

export function ContextMenuContent({
  children,
  onCloseAutoFocus,
}: {
  children: ReactNode;
  /** e.g. preventDefault so an inline editor opened from the menu keeps focus. */
  onCloseAutoFocus?: (e: Event) => void;
}) {
  return (
    <CM.Portal>
      <CM.Content collisionPadding={8} className={contextClass} onCloseAutoFocus={onCloseAutoFocus}>
        {children}
      </CM.Content>
    </CM.Portal>
  );
}

export function ContextMenuItem({
  children,
  onSelect,
  danger,
  disabled,
  shortcut,
}: {
  children: ReactNode;
  onSelect?: (e: Event) => void;
  danger?: boolean;
  disabled?: boolean;
  shortcut?: string;
}) {
  return (
    <CM.Item onSelect={onSelect} disabled={disabled} className={cn(itemClass, danger && dangerClass)}>
      {children}
      {shortcut && <span className="ml-auto pl-4 text-micro text-steel">{shortcut}</span>}
    </CM.Item>
  );
}

export function ContextMenuSeparator() {
  return <CM.Separator className="-mx-1 my-1 h-px bg-line" />;
}

export function ContextMenuSubTrigger({ children }: { children: ReactNode }) {
  return (
    <CM.SubTrigger className={cn(itemClass, "data-[state=open]:bg-gunmetal")}>
      {children}
      <ChevronRight className="ml-auto" />
    </CM.SubTrigger>
  );
}

export function ContextMenuSubContent({ children }: { children: ReactNode }) {
  return (
    <CM.Portal>
      <CM.SubContent sideOffset={6} collisionPadding={8} className={contextClass}>
        {children}
      </CM.SubContent>
    </CM.Portal>
  );
}
