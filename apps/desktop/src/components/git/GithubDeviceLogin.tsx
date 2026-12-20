import { CircleCheck, ExternalLink, TriangleAlert } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { create } from "zustand";
import { CopyButton } from "@/components/CopyButton";
import { api } from "@/lib/api";
import { cancelDeviceLogin, deviceUrl, followDeviceLogin, isRunning, type DeviceLogin } from "@/lib/server/githubLogin";
import type { GithubStatus } from "@/lib/types";
import { errorMessage } from "@/lib/utils";
import { GithubGlyph } from "../settings/GithubGlyph";
import { Button } from "../ui/button";
import { Dialog, DialogBody, DialogContent, DialogFooter } from "../ui/dialog";
import { Spinner } from "../ui/misc";

/**
 * Whether the GitHub sign-in dialog is open. The desktop UI served by kvistcode-server signs the
 * server in with gh's device code (see lib/server/githubLogin.ts) instead of a terminal window.
 */
export const useGithubDeviceLogin = create<{ open: boolean; setOpen: (open: boolean) => void }>((set) => ({
  open: false,
  setOpen: (open) => set({ open }),
}));

type Phase =
  | { kind: "following"; login: DeviceLogin | null }
  | { kind: "connecting" }
  | { kind: "signed-in"; status: GithubStatus }
  | { kind: "problem"; message: string };

/** The sign-in dialog of the served desktop UI: shows gh's one-time code and waits for GitHub. */
export function GithubDeviceLogin() {
  const open = useGithubDeviceLogin((s) => s.open);
  const setOpen = useGithubDeviceLogin((s) => s.setOpen);
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      {open && <DeviceLoginBody onClose={() => setOpen(false)} />}
    </Dialog>
  );
}

function DeviceLoginBody({ onClose }: { onClose: () => void }) {
  const [phase, setPhase] = useState<Phase>({ kind: "following", login: null });
  const [attempt, setAttempt] = useState(0);
  // Per run of the effect (StrictMode runs it twice), so a stale run never updates the dialog.
  const run = useRef({ current: false });

  useEffect(() => {
    const stopped = { current: false };
    run.current = stopped;
    setPhase({ kind: "following", login: null });
    void (async () => {
      try {
        const end = await followDeviceLogin(
          (login) => setPhase({ kind: "following", login }),
          () => stopped.current,
        );
        if (stopped.current) return;
        if (end.state === "done") {
          // As in the desktop app: git is connected to the new sign-in right away.
          setPhase({ kind: "connecting" });
          const status = await api.githubSetupGit().catch(() => api.githubStatus());
          if (stopped.current) return;
          if (status.loggedIn) {
            toast.success(status.user ? `Signed in to GitHub as ${status.user}` : "Signed in to GitHub");
            setPhase({ kind: "signed-in", status });
          } else setPhase({ kind: "problem", message: "GitHub didn't finish the sign-in. Try again." });
        } else if (end.state === "failed") {
          setPhase({ kind: "problem", message: end.error ?? "The sign-in didn't finish." });
        } else if (end.state === "cancelled") {
          setPhase({ kind: "problem", message: "The sign-in was stopped." });
        }
      } catch (e) {
        if (!stopped.current) setPhase({ kind: "problem", message: errorMessage(e) });
      }
    })();
    return () => {
      stopped.current = true;
    };
  }, [attempt]);

  const running = phase.kind === "following" || phase.kind === "connecting";
  const cancel = () => {
    run.current.current = true;
    if (phase.kind === "following") void cancelDeviceLogin().catch(() => {});
    onClose();
  };
  const login = phase.kind === "following" ? phase.login : null;
  const code = login && isRunning(login) ? login.code : null;

  return (
    <DialogContent
      title={
        <span className="flex items-center gap-2">
          <GithubGlyph className="h-4 w-4 text-steel" /> Sign in to GitHub
        </span>
      }
      description="The server signs in with the GitHub CLI. Kvistcode never sees your password."
      className="w-[min(480px,calc(100vw-16px))]"
      hideClose={running}
      // A stray Esc or click outside must not drop a sign-in midway: use Cancel.
      onEscapeKeyDown={(e) => running && e.preventDefault()}
      onPointerDownOutside={(e) => running && e.preventDefault()}
      onInteractOutside={(e) => running && e.preventDefault()}
    >
      <DialogBody className="space-y-4">
        {phase.kind === "following" && !code && (
          <p className="flex items-center gap-2 text-body text-muted">
            <Spinner className="h-4 w-4" /> Asking GitHub for a sign-in code…
          </p>
        )}
        {code && login && (
          <>
            <div className="space-y-1.5">
              <p className="text-small text-muted">1. Copy this code</p>
              <div className="flex items-center gap-2">
                <code
                  className="selectable flex-1 rounded-lg border border-line bg-code px-3 py-2 text-center font-mono text-heading font-semibold tracking-[0.2em] text-fg"
                  aria-label="Your one-time code"
                >
                  {code}
                </code>
                <CopyButton text={code} ariaLabel="Copy the code" />
              </div>
            </div>
            <div className="space-y-1.5">
              <p className="text-small text-muted">2. Enter it on GitHub</p>
              <Button asChild variant="primary" size="sm">
                <a href={deviceUrl(login.url)} target="_blank" rel="noopener noreferrer">
                  <ExternalLink /> Open {deviceUrl(login.url).replace(/^https:\/\//, "")}
                </a>
              </Button>
            </div>
            <p className="flex items-center gap-2 text-caption text-muted">
              <Spinner className="h-3.5 w-3.5" /> Waiting for GitHub. This updates by itself; the code works for 15
              minutes.
            </p>
          </>
        )}
        {phase.kind === "connecting" && (
          <p className="flex items-center gap-2 text-body text-muted">
            <Spinner className="h-4 w-4" /> Connecting git to your sign-in…
          </p>
        )}
        {phase.kind === "signed-in" && (
          <p className="flex items-center gap-2 text-body text-fg">
            <CircleCheck className="h-4 w-4 text-ok" />
            Signed in{phase.status.user ? ` as ${phase.status.user}` : ""}.
            {phase.status.gitReady ? " Git is connected." : ""}
          </p>
        )}
        {phase.kind === "problem" && (
          <p
            role="alert"
            className="selectable flex items-start gap-1.5 whitespace-pre-wrap break-words rounded-lg border border-err/30 bg-err/[0.07] px-2.5 py-2 text-caption text-err"
          >
            <TriangleAlert className="mt-px h-3.5 w-3.5 shrink-0" /> <span>{phase.message}</span>
          </p>
        )}
      </DialogBody>
      <DialogFooter>
        {running ? (
          <Button variant="ghost" onClick={cancel}>
            Cancel
          </Button>
        ) : phase.kind === "problem" ? (
          <>
            <Button variant="ghost" onClick={onClose}>
              Close
            </Button>
            <Button variant="primary" onClick={() => setAttempt((n) => n + 1)}>
              Try again
            </Button>
          </>
        ) : (
          <Button variant="primary" onClick={onClose}>
            Done
          </Button>
        )}
      </DialogFooter>
    </DialogContent>
  );
}
