import { CircleCheck, CircleX, ExternalLink, LogIn } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { DialogBody, DialogContent, DialogFooter } from "@/components/ui/dialog";
import { Input, Label } from "@/components/ui/input";
import { Spinner } from "@/components/ui/misc";
import { ConfirmDialog } from "@/components/ui/alert-dialog";
import { CopyButton } from "@/components/CopyButton";
import { api } from "@/lib/api";
import {
  safeLink,
  signinCancel,
  signinCode,
  signinFinished,
  signinStatus,
  signinStep,
  type SigninView,
} from "@/lib/server/signin";
import { errorMessage } from "@/lib/utils";
import { useApp } from "@/store/app";
import type { TerminalSession } from "@/store/ui";

/**
 * Signing in from a browser (served by kvistcode-server): the server runs the provider's
 * no-browser sign-in; this shows its link (and code) and takes the code the provider's page shows.
 */
export function BrowserSignInBody({ session, onClose }: { session: TerminalSession; onClose: () => void }) {
  const id = session.terminalId;
  const [view, setView] = useState<SigninView | null>(null);
  const [lost, setLost] = useState<string | null>(null);
  const [code, setCode] = useState("");
  const [sending, setSending] = useState(false);
  const [codeError, setCodeError] = useState<string | null>(null);
  const [confirmStop, setConfirmStop] = useState(false);
  const finishedRef = useRef(false);

  // Long-poll the server: each answer comes back once something changed (or after ~20 s).
  useEffect(() => {
    let stopped = false;
    let after: number | undefined;
    let failures = 0;
    void (async () => {
      while (!stopped) {
        try {
          const v = await signinStatus(id, after);
          if (stopped) return;
          failures = 0;
          after = v.version;
          setView(v);
          if (signinFinished(v.phase)) {
            if (!finishedRef.current) {
              finishedRef.current = true;
              void refreshAccount(v);
            }
            return;
          }
        } catch (e) {
          if (stopped) return;
          // The sign-in is gone (ended long ago, or the server restarted): say so and stop asking.
          if (++failures >= 3) {
            setLost(errorMessage(e));
            return;
          }
          await new Promise((r) => setTimeout(r, 1000));
        }
      }
    })();
    return () => {
      stopped = true;
    };
  }, [id]);

  const running = !lost && (!view || !signinFinished(view.phase));
  const step = view ? signinStep(view) : null;
  const link = step?.kind === "open" ? safeLink(step.url) : null;

  const sendCode = async () => {
    const c = code.trim();
    if (!c || sending) return;
    setSending(true);
    setCodeError(null);
    try {
      await signinCode(id, c);
      setCode("");
    } catch (e) {
      setCodeError(errorMessage(e));
    } finally {
      setSending(false);
    }
  };

  const close = () => {
    if (running) void signinCancel(id).catch(() => {});
    onClose();
  };

  return (
    <DialogContent
      title={
        <span className="flex items-center gap-2">
          <LogIn className="h-4 w-4 text-steel" />
          {session.title}
        </span>
      }
      description={session.subtitle}
      className="w-[min(640px,calc(100vw-16px))]"
      sheet
      hideClose={running}
      // The code box takes focus once it appears; not the Stop button.
      onOpenAutoFocus={(e) => e.preventDefault()}
      onEscapeKeyDown={(e) => {
        if (running) e.preventDefault();
      }}
      onPointerDownOutside={(e) => {
        if (running) e.preventDefault();
      }}
      onInteractOutside={(e) => {
        if (running) e.preventDefault();
      }}
    >
      <DialogBody className="space-y-3">
        {lost ? (
          <p role="alert" className="text-small text-err">
            {lost}
          </p>
        ) : !step ? (
          <Busy text="Starting the sign-in…" />
        ) : step.kind === "busy" ? (
          <Busy text={step.text} />
        ) : step.kind === "finished" ? (
          <p
            role="status"
            className={`flex items-start gap-2 text-small ${step.ok ? "text-ok" : "text-err"}`}
            data-testid="signin-result"
          >
            {step.ok ? (
              <CircleCheck className="mt-0.5 h-4 w-4 shrink-0" />
            ) : (
              <CircleX className="mt-0.5 h-4 w-4 shrink-0" />
            )}
            {step.text}
          </p>
        ) : (
          <>
            <div>
              <p className="mb-1.5 text-small text-muted">
                1. Open the sign-in page and sign in to {view?.tool ?? "the provider"}.
              </p>
              <div className="flex min-w-0 items-center gap-2">
                {link ? (
                  <Button asChild variant="primary">
                    <a href={link} target="_blank" rel="noopener noreferrer">
                      <ExternalLink />
                      Open sign-in page
                    </a>
                  </Button>
                ) : null}
                <code
                  className="selectable min-w-0 flex-1 truncate rounded-md border border-line bg-code px-2 py-1.5 font-mono text-micro text-muted"
                  title={step.url}
                  data-testid="signin-url"
                >
                  {step.url}
                </code>
                <CopyButton text={step.url} label="" ariaLabel="Copy the sign-in link" />
              </div>
            </div>
            {step.deviceCode && (
              <div>
                <p className="mb-1.5 text-small text-muted">2. When the page asks for a code, enter this one:</p>
                <div className="flex items-center gap-2">
                  <code
                    className="selectable rounded-md border border-line bg-code px-3 py-1.5 font-mono text-body tracking-widest text-fg"
                    data-testid="signin-device-code"
                  >
                    {step.deviceCode}
                  </code>
                  <CopyButton text={step.deviceCode} label="" ariaLabel="Copy the code" />
                </div>
                <p className="mt-2 text-caption text-steel">This window updates by itself once you're signed in.</p>
              </div>
            )}
            {step.pasteCode && (
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  void sendCode();
                }}
              >
                <Label htmlFor="signin-code">2. Paste the code the page shows you</Label>
                <div className="flex gap-2">
                  <Input
                    id="signin-code"
                    autoFocus
                    autoComplete="off"
                    value={code}
                    onChange={(e) => setCode(e.target.value)}
                    aria-invalid={!!codeError}
                    aria-describedby={codeError ? "signin-code-error" : undefined}
                    className="min-w-0 flex-1 font-mono text-small"
                    placeholder="Code"
                  />
                  <Button type="submit" variant="secondary" disabled={!code.trim() || sending}>
                    {sending ? <Spinner className="h-3.5 w-3.5 text-current" /> : null}
                    Send code
                  </Button>
                </div>
                {codeError && (
                  <p id="signin-code-error" role="alert" className="mt-1.5 text-caption text-err">
                    {codeError}
                  </p>
                )}
                {view?.flow === "gemini" && (
                  <p className="mt-2 text-caption text-steel">
                    If the page says you're signed in and shows no code, wait a moment: this window updates by itself.
                  </p>
                )}
              </form>
            )}
            {view?.codeSent && <Busy text="Code sent. Finishing the sign-in…" />}
          </>
        )}
        {view && view.log.trim() && (
          <details className="text-caption text-steel">
            <summary className="cursor-pointer select-none">What {view.tool} printed</summary>
            <pre className="selectable mt-1.5 max-h-40 overflow-auto whitespace-pre-wrap rounded-md border border-line bg-code px-2 py-1.5 font-mono text-micro text-muted">
              {view.log}
            </pre>
          </details>
        )}
        {view?.command && (
          <p className="truncate text-caption text-steel" title={view.command}>
            Runs on the server: <code className="font-mono">{view.command}</code>
          </p>
        )}
      </DialogBody>
      <DialogFooter>
        {running ? (
          <Button variant="ghost" onClick={() => setConfirmStop(true)}>
            Stop sign-in
          </Button>
        ) : (
          <Button variant={step?.kind === "finished" && step.ok ? "primary" : "secondary"} onClick={close}>
            {step?.kind === "finished" && step.ok ? "Done" : "Close"}
          </Button>
        )}
      </DialogFooter>
      <ConfirmDialog
        open={confirmStop}
        onOpenChange={setConfirmStop}
        danger
        title="Stop the sign-in?"
        description="The sign-in process ends and this account stays signed out. You can start it again from Accounts."
        confirmLabel="Stop sign-in"
        cancelLabel="Keep going"
        onConfirm={() => {
          setConfirmStop(false);
          close();
        }}
      />
    </DialogContent>
  );
}

function Busy({ text }: { text: string }) {
  return (
    <p role="status" className="flex items-center gap-2 text-small text-muted">
      <Spinner className="h-3.5 w-3.5" />
      {text}
    </p>
  );
}

/** After the sign-in: show the account as the server sees it now. */
async function refreshAccount(v: SigninView) {
  try {
    const acc = await api.checkAccount(v.accountId);
    useApp.getState().upsertAccount(acc);
    if (acc.status?.loggedIn) {
      toast.success(`Signed in to ${acc.name}`, {
        description: [acc.status.label, acc.status.email].filter(Boolean).join(" · ") || undefined,
      });
    } else if (v.phase !== "cancelled") {
      toast.warning(`${acc.name} is still signed out`, { description: acc.status?.error ?? undefined });
    }
  } catch (e) {
    toast.error("Couldn't refresh status", { description: errorMessage(e) });
  }
}
