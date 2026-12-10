import { Eye, EyeOff, KeyRound, LogIn, ShieldCheck } from "lucide-react";
import { useEffect, useState } from "react";
import { toast } from "sonner";
import { ProviderMark } from "@/components/ProviderGlyph";
import { Button } from "@/components/ui/button";
import { Dialog, DialogBody, DialogContent, DialogFooter } from "@/components/ui/dialog";
import { Input, Label } from "@/components/ui/input";
import { Segmented } from "@/components/ui/segmented";
import { startLogin } from "@/lib/actions";
import { api } from "@/lib/api";
import { ACCOUNT_COLORS, PROVIDER_ORDER, PROVIDERS, type BuiltinProvider } from "@/lib/providers";
import { LOCAL_KIND_LABEL } from "@/lib/local";
import type { AuthKind, LocalServer } from "@/lib/types";
import { cn, errorMessage } from "@/lib/utils";
import { useApp } from "@/store/app";
import { LocalSetup } from "@/components/local/LocalSetup";
import { ColorSwatches } from "./ColorSwatches";
import { onRadioGroupKeyDown } from "../ui/radioKeys";
import { KEY_STORE } from "@/lib/server/signin";

type CloudProvider = Exclude<BuiltinProvider, "local">;

const SUBSCRIPTION: Record<CloudProvider, string> = {
  claude: "Claude Pro or Max",
  codex: "ChatGPT Plus, Pro or Team",
  grok: "SuperGrok or X Premium+",
  gemini: "Google account (Free, Pro or Ultra)",
  opencode: "OpenCode's free models or your own provider login",
  cursor: "Cursor Pro or Business",
};

// OpenCode keeps one key per model provider in its own login, so it has no single API key here.
const KEY_HINT: Record<Exclude<CloudProvider, "opencode">, { env: string; placeholder: string }> = {
  claude: { env: "ANTHROPIC_API_KEY", placeholder: "sk-ant-…" },
  codex: { env: "OPENAI_API_KEY", placeholder: "sk-proj-…" },
  grok: { env: "XAI_API_KEY", placeholder: "xai-…" },
  gemini: { env: "GEMINI_API_KEY", placeholder: "AIza…" },
  cursor: { env: "CURSOR_API_KEY", placeholder: "key_…" },
};
type KeyProvider = keyof typeof KEY_HINT;

// These CLIs keep one login per computer (or per user), so a subscription account here can't
// have its own. A Cursor API key does stay with the account.
const SHARED_LOGIN: Partial<Record<BuiltinProvider, string>> = {
  opencode: "OpenCode keeps a single login on this computer",
  cursor: "Cursor keeps a single login on this computer",
};

export function AddAccountDialog({
  open,
  onOpenChange,
  defaultProvider = "claude",
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  defaultProvider?: BuiltinProvider;
}) {
  const accounts = useApp((s) => s.accounts);
  const [provider, setProvider] = useState<BuiltinProvider>(defaultProvider);
  const [name, setName] = useState("");
  const [color, setColor] = useState(ACCOUNT_COLORS[0]);
  const [auth, setAuth] = useState<Exclude<AuthKind, "default">>("oauth");
  const [apiKey, setApiKey] = useState("");
  const [showKey, setShowKey] = useState(false);
  const [busy, setBusy] = useState(false);
  const [localServer, setLocalServer] = useState<LocalServer | null>(null);
  const [localKey, setLocalKey] = useState<string | null>(null);
  const isLocal = provider === "local";

  useEffect(() => {
    if (!open) return;
    setProvider(defaultProvider);
    setName("");
    setAuth("oauth");
    setApiKey("");
    setShowKey(false);
    // Pick a color not yet used, if possible.
    const used = new Set(accounts.map((a) => a.color.toLowerCase()));
    setColor(ACCOUNT_COLORS.find((c) => !used.has(c.toLowerCase())) ?? ACCOUNT_COLORS[0]);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, defaultProvider]);

  const existing = accounts.filter((a) => a.provider === provider).length;
  const placeholder = isLocal
    ? localServer
      ? LOCAL_KIND_LABEL[localServer.kind]
      : "Local model"
    : existing === 0
      ? "Personal"
      : existing === 1
        ? "Work"
        : `Account ${existing + 1}`;
  const finalName = name.trim() || placeholder;
  const valid = isLocal ? localServer !== null : auth === "oauth" || apiKey.trim().length >= 8;
  const keyTooShort = !isLocal && auth === "api_key" && apiKey.trim().length > 0 && !valid;

  const submit = async () => {
    if (!valid || busy) return;
    setBusy(true);
    try {
      const acc = await api.createAccount({
        provider,
        name: finalName,
        color,
        authKind: isLocal ? "default" : auth,
        apiKey: isLocal ? localKey : auth === "api_key" ? apiKey.trim() : null,
        local: isLocal ? localServer : null,
      });
      useApp.getState().upsertAccount(acc);
      onOpenChange(false);
      if (isLocal) {
        toast.success(`Added “${acc.name}”`, { description: acc.status?.label ?? "Start the server to use it." });
      } else if (auth === "oauth") {
        await startLogin(acc);
      } else {
        toast.success(`Added “${acc.name}”`, { description: `API key stored in ${KEY_STORE}.` });
      }
    } catch (e) {
      toast.error("Couldn't add account", { description: errorMessage(e) });
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        title="Add account"
        description={
          isLocal
            ? "Run models on this computer, or on a machine you control. Free to use, and nothing goes to a cloud provider."
            : "Each account gets its own isolated profile, so you can stay signed in to several at once."
        }
        className="w-[min(520px,calc(100vw-32px))]"
      >
        <form
          className="flex min-h-0 flex-1 flex-col"
          onSubmit={(e) => {
            e.preventDefault();
            void submit();
          }}
        >
          <DialogBody className="space-y-5">
            <div>
              <Label>Provider</Label>
              <Segmented
                aria-label="Provider"
                // Eight providers don't fit one row: wrap rather than scroll the dialog sideways.
                className="w-full flex-wrap"
                value={provider}
                onChange={(p) => {
                  setProvider(p);
                  if (p === "opencode") setAuth("oauth");
                }}
                options={PROVIDER_ORDER.map((p) => ({
                  value: p,
                  label: (
                    <>
                      <span style={{ color: PROVIDERS[p].colorVar }}>
                        <ProviderMark provider={p} size={14} />
                      </span>
                      {PROVIDERS[p].short}
                    </>
                  ),
                }))}
              />
            </div>

            <div>
              <Label htmlFor="add-acc-name">Name</Label>
              <Input
                id="add-acc-name"
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder={placeholder}
                maxLength={40}
                autoFocus
              />
            </div>

            <div>
              <Label>Color</Label>
              <ColorSwatches value={color} onChange={setColor} />
            </div>

            {isLocal ? (
              <LocalSetup
                onChange={(server, key) => {
                  setLocalServer(server);
                  setLocalKey(key);
                }}
              />
            ) : (
              <>
                <div>
                  <Label>Sign-in method</Label>
                  <div
                    className="grid grid-cols-2 gap-2"
                    role="radiogroup"
                    aria-label="Sign-in method"
                    onKeyDown={onRadioGroupKeyDown}
                  >
                    <AuthOption
                      active={auth === "oauth"}
                      onClick={() => setAuth("oauth")}
                      icon={<LogIn />}
                      title="Subscription"
                      description={SUBSCRIPTION[provider as CloudProvider]}
                    />
                    {provider !== "opencode" && (
                      <AuthOption
                        active={auth === "api_key"}
                        onClick={() => setAuth("api_key")}
                        icon={<KeyRound />}
                        title="API key"
                        description="Billed per token"
                      />
                    )}
                  </div>
                </div>

                {auth === "api_key" && provider !== "opencode" ? (
                  <div>
                    <Label htmlFor="add-acc-key">{KEY_HINT[provider as KeyProvider].env}</Label>
                    <div className="relative">
                      <Input
                        id="add-acc-key"
                        type={showKey ? "text" : "password"}
                        value={apiKey}
                        onChange={(e) => setApiKey(e.target.value)}
                        placeholder={KEY_HINT[provider as KeyProvider].placeholder}
                        autoComplete="off"
                        aria-describedby={keyTooShort ? "add-acc-key-hint" : undefined}
                        className="pr-10 font-mono"
                      />
                      <button
                        type="button"
                        onClick={() => setShowKey((s) => !s)}
                        aria-label={showKey ? "Hide key" : "Show key"}
                        className="absolute right-1.5 top-1/2 flex h-7 w-7 -translate-y-1/2 items-center justify-center rounded-md text-steel hover:bg-raised hover:text-fg"
                      >
                        {showKey ? <EyeOff className="h-4 w-4" /> : <Eye className="h-4 w-4" />}
                      </button>
                    </div>
                    {keyTooShort && (
                      <p id="add-acc-key-hint" className="mt-1.5 text-meta text-muted">
                        Paste the whole API key (at least 8 characters).
                      </p>
                    )}
                    <p className="mt-2 flex items-center gap-1.5 text-meta text-steel">
                      <ShieldCheck className="h-3.5 w-3.5 text-ok" />
                      Stored in {KEY_STORE}, only injected into this account's agents.
                    </p>
                  </div>
                ) : (
                  <p className="rounded-lg border border-line bg-base/50 px-3 py-2.5 text-caption leading-relaxed text-muted">
                    After you click <span className="text-fg">Add & sign in</span>, {PROVIDERS[provider].tagline}'s own
                    login runs in a terminal and opens your browser. Kvistcode never sees your password or tokens.
                    {SHARED_LOGIN[provider] &&
                      ` ${SHARED_LOGIN[provider]}, so every ${PROVIDERS[provider].short} subscription account shares it.${
                        provider === "cursor" ? " Use an API key for a separate one." : ""
                      }`}
                    {provider === "gemini" &&
                      " Antigravity stores Google sign-in in your OS keychain and may share it with other local Antigravity apps."}
                  </p>
                )}
              </>
            )}
          </DialogBody>
          <DialogFooter>
            <Button variant="ghost" onClick={() => onOpenChange(false)}>
              Cancel
            </Button>
            <Button variant="primary" type="submit" disabled={!valid || busy}>
              {isLocal ? (
                "Add server"
              ) : auth === "oauth" ? (
                <>
                  <LogIn /> Add & sign in
                </>
              ) : (
                "Add account"
              )}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

function AuthOption({
  active,
  onClick,
  icon,
  title,
  description,
}: {
  active: boolean;
  onClick: () => void;
  icon: React.ReactNode;
  title: string;
  description: string;
}) {
  return (
    <button
      type="button"
      role="radio"
      aria-checked={active}
      tabIndex={active ? 0 : -1}
      onClick={onClick}
      className={cn(
        "flex items-start gap-2.5 rounded-xl border p-3 text-left transition-[border-color,background-color,transform] duration-150 active:scale-[0.98] [&_svg]:mt-0.5 [&_svg]:h-4 [&_svg]:w-4 [&_svg]:shrink-0",
        active
          ? "border-accent/60 bg-accent/[0.07] ring-1 ring-accent/30 [&_svg]:text-accent"
          : "border-line bg-base/40 hover:border-line-strong [&_svg]:text-steel",
      )}
    >
      {icon}
      <span className="min-w-0">
        <span className="block text-body font-medium text-fg">{title}</span>
        <span className="block text-meta text-muted">{description}</span>
      </span>
    </button>
  );
}
