import { useEffect, useState, type FormEvent, type ReactNode } from "react";
import { AppMark } from "@/components/AppMark";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { openPhoneView } from "@/lib/host";
import { ConnectionBanner } from "./ConnectionBanner";
import { openServerSession, submitPasted, type GateState } from "@/lib/server/gate";

/**
 * The desktop UI served by kvistcode-server starts here: `children` (the app) render once this
 * browser is paired as an owner and the server's command list is loaded.
 */
export function ServerGate({ children }: { children: ReactNode }) {
  const [state, setState] = useState<GateState>({ kind: "checking" });

  const start = () => {
    setState({ kind: "checking" });
    void openServerSession().then(setState);
  };
  useEffect(start, []);

  if (state.kind === "ready") {
    return (
      <div className="flex h-full flex-col">
        <ConnectionBanner />
        <div className="min-h-0 flex-1">{children}</div>
      </div>
    );
  }
  return (
    <main className="flex h-screen flex-col items-center justify-center bg-base p-8 text-fg">
      <div className="flex w-full max-w-sm flex-col items-center gap-4 text-center">
        <AppMark size={44} />
        {state.kind === "checking" ? (
          <p className="text-body text-muted" role="status">
            Connecting to Kvistcode…
          </p>
        ) : state.kind === "offline" ? (
          <>
            <h1 className="text-[17px] font-semibold">Can't open Kvistcode</h1>
            <p className="text-body text-muted" role="alert">
              {state.message}
            </p>
            <Button variant="secondary" onClick={start}>
              Try again
            </Button>
          </>
        ) : state.kind === "viewer" ? (
          <>
            <h1 className="text-[17px] font-semibold">This link is read-only</h1>
            <p className="text-body text-muted">
              The desktop view needs a browser paired with the server. Read-only links open in the phone view.
            </p>
            <Button variant="primary" onClick={openPhoneView}>
              Open the phone view
            </Button>
          </>
        ) : (
          <PairForm error={state.error} onDone={setState} />
        )}
      </div>
    </main>
  );
}

function PairForm({ error, onDone }: { error: string | null; onDone: (s: GateState) => void }) {
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!text.trim() || busy) return;
    setBusy(true);
    void submitPasted(text).then((s) => {
      setBusy(false);
      onDone(s);
    });
  };

  return (
    <>
      <h1 className="text-[17px] font-semibold">Pair this browser</h1>
      <p className="text-body text-muted">
        On the server, run <code className="font-mono text-fg">kvistcode-server --pair</code> and open the link it
        prints, or paste the link or code here.
      </p>
      <form onSubmit={submit} className="flex w-full flex-col gap-2">
        <Input
          aria-label="Pairing link or code"
          placeholder="Pairing link or code"
          value={text}
          onChange={(e) => setText(e.target.value)}
          autoFocus
          autoComplete="off"
          spellCheck={false}
          aria-invalid={error ? true : undefined}
          aria-describedby={error ? "pair-error" : undefined}
        />
        {error && (
          <p id="pair-error" className="text-left text-caption text-err" role="alert">
            {error}
          </p>
        )}
        <Button type="submit" variant="primary" disabled={busy || !text.trim()}>
          {busy ? "Pairing…" : "Pair"}
        </Button>
      </form>
      <button type="button" onClick={openPhoneView} className="text-caption text-muted hover:text-fg hover:underline">
        Use the phone view instead
      </button>
    </>
  );
}
