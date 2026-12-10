// What a browser paired with phone access sees in place of a feature that needs full access
// (a terminal on the server, for one): why, and how to pair it again. For a single button, use
// `NeedsCommand` (components/ui/Unavailable.tsx), whose tooltip says the same.

import type { ReactNode } from "react";
import { commandState } from "@/lib/capabilities";
import { NEEDS_FULL } from "./transport";

/** The command that pairs a browser with full access. */
export const PAIR_FULL_COMMAND = "kvistcode-server --pair --full";

/** Whether `command` is served here but only for browsers paired with full access (never in the desktop app). */
export function needsFullAccess(command: string): boolean {
  const c = commandState(command);
  return !c.available && c.reason === NEEDS_FULL;
}

/** The explanation, with the command to run on the computer running Kvistcode. */
export function FullAccessNotice({ what, className }: { what: string; className?: string }) {
  return (
    <div
      role="note"
      className={
        className ?? "m-auto flex max-w-[460px] flex-col items-center gap-2 px-4 py-6 text-center text-small text-muted"
      }
    >
      <p className="font-medium text-fg">This browser can't {what}.</p>
      <p>
        It was paired with phone access. To use everything, run this on the computer running Kvistcode and open the
        link it prints:
      </p>
      <code className="select-all rounded-md border border-line bg-code px-2 py-1 font-mono text-caption text-fg">
        {PAIR_FULL_COMMAND}
      </code>
    </div>
  );
}

/** `children` where `command` can be called; the explanation where only full access may call it. */
export function NeedsFullAccess({
  command,
  what,
  children,
}: {
  command: string;
  /** What can't be done, after "This browser can't": "open a terminal on the server". */
  what: string;
  children: ReactNode;
}) {
  if (needsFullAccess(command)) return <FullAccessNotice what={what} />;
  return <>{children}</>;
}
