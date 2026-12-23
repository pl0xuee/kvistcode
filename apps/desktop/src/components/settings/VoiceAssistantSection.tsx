import { ChevronRight, ShieldAlert, X } from "lucide-react";
import { useEffect, useState } from "react";
import { toast } from "sonner";
import { ConfirmDialog } from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Kbd } from "@/components/ui/kbd";
import { Segmented } from "@/components/ui/segmented";
import { Select } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { DesktopOnly } from "@/components/ui/Unavailable";
import { useShortcutCaps } from "@/hooks/useShortcutMap";
import { api } from "@/lib/api";
import type { Settings, VoiceAssistantSettings, VoiceAssistantUsage, VoiceSpeakUp } from "@/lib/types";
import { formatCost, VA_DEFAULT_VOICES, VA_MODEL_CHOICES, VA_MODEL_DEFAULT } from "@/lib/voiceAssistant";
import { secretStoreLabel } from "@/lib/secretStore";
import { cn, errorMessage, isMac } from "@/lib/utils";
import { useApp } from "@/store/app";
import { useUi } from "@/store/ui";
import { acceleratorCaps, sameAccelerator } from "./acceleratorLabels";
import { HotkeyRecorder } from "./HotkeyRecorder";
import { saveSettingsPatch } from "./settingsErrors";
import { LearnMore } from "./Disclosure";
import { SectionHeader, SettingGroup, SettingRow } from "./SettingRow";
import { useCommitOnUnmount } from "./useCommitOnUnmount";
import { WakePhraseGroup } from "./WakePhraseSettings";

export const VA_PRIVACY_NOTICE =
  "Your voice and the agent information it reads are sent to OpenAI. Billed to your OpenAI API account per minute.";

const SESSION_LENGTHS = [5, 10, 15, 30, 60];
const SILENCE_TIMEOUTS = [30, 60, 120, 300];

const DAILY_LIMITS = [1, 2, 5, 10, 20];
const NO_LIMIT = "none";

const SPEAK_UP: { value: VoiceSpeakUp; label: string }[] = [
  { value: "off", label: "Never" },
  { value: "mine", label: "Agents I use by voice" },
  { value: "needsMe", label: "Also any that need me" },
  { value: "all", label: "All agents" },
];

const MISSING = "__none__";

export function VoiceAssistantSection({ settings }: { settings: Settings }) {
  const va = settings.voiceAssistant;
  const vaKeys = useShortcutCaps("voice");
  const accounts = useApp((s) => s.accounts);
  const setView = useUi((s) => s.setView);
  const [voices, setVoices] = useState<string[]>(VA_DEFAULT_VOICES);
  const [usage, setUsage] = useState<VoiceAssistantUsage | null>(null);
  const [confirm, setConfirm] = useState(false);
  const [model, setModel] = useState(va.model);
  // Follow the saved model when it changes elsewhere (the picker, another window).
  useEffect(() => setModel(va.model), [va.model]);
  const commitModel = () => {
    const next = model.trim() || VA_MODEL_DEFAULT;
    setModel(next);
    if (next !== va.model) void update({ model: next });
  };
  useCommitOnUnmount(commitModel);
  const [style, setStyle] = useState(va.speakingStyle);
  // The assistant saves this itself when asked to talk a certain way.
  useEffect(() => setStyle(va.speakingStyle), [va.speakingStyle]);
  const commitStyle = () => {
    const next = style.trim();
    setStyle(next);
    if (next !== va.speakingStyle) void update({ speakingStyle: next });
  };
  useCommitOnUnmount(commitStyle);
  const choice = VA_MODEL_CHOICES.find((c) => c.value === va.model);
  const [advanced, setAdvanced] = useState(false);
  const [hotkeyError, setHotkeyError] = useState<string | null>(null);
  const [hotkeySaving, setHotkeySaving] = useState(false);

  const keyAccounts = accounts.filter((a) => a.provider === "codex" && a.authKind === "api_key");

  useEffect(() => {
    let current = true;
    api
      .vaVoices(va.model)
      .then((v) => current && setVoices(v))
      .catch(() => {});
    return () => {
      current = false;
    };
  }, [va.model]);
  // What the assistant does too: a voice this model doesn't have becomes the default one.
  const voice = voices.includes(va.voice) ? va.voice : VA_DEFAULT_VOICES[0]!;

  useEffect(() => {
    api
      .vaUsage()
      .then(setUsage)
      .catch(() => {});
  }, []);

  const update = (patch: Partial<VoiceAssistantSettings>) =>
    saveSettingsPatch({ voiceAssistant: { ...va, ...patch } }, (message) =>
      toast.error("Couldn't save voice assistant settings", { description: message }),
    );

  const enable = async () => {
    const ok = await update({
      enabled: true,
      // A single OpenAI key account is the obvious choice.
      accountId: va.accountId ?? (keyAccounts.length === 1 ? keyAccounts[0]!.id : null),
    });
    if (ok) setConfirm(false);
  };

  const saveHotkey = async (hotkey: string) => {
    if (sameAccelerator(hotkey, settings.globalHotkey, isMac)) {
      setHotkeyError("That is already the global hotkey that brings Kvistcode forward. Pick a different one.");
      return;
    }
    setHotkeySaving(true);
    try {
      await useApp.getState().patchSettings({ voiceAssistant: { ...va, hotkey } });
      setHotkeyError(null);
    } catch (e) {
      // The backend refuses shortcuts it can't register (taken by another app, or not valid).
      setHotkeyError(errorMessage(e));
    } finally {
      setHotkeySaving(false);
    }
  };
  const hotkeyCaps = acceleratorCaps(va.hotkey, isMac);

  const accountOptions = [
    ...(va.accountId === null ? [{ value: MISSING, label: "Choose an OpenAI account…" }] : []),
    ...keyAccounts.map((a) => ({ value: a.id, label: a.name })),
  ];
  if (va.accountId && !keyAccounts.some((a) => a.id === va.accountId)) {
    accountOptions.push({ value: va.accountId, label: "Account removed" });
  }
  const hasAccount = !!va.accountId && keyAccounts.some((a) => a.id === va.accountId);
  const minutes = usage ? Math.round(usage.seconds / 60) : 0;

  return (
    <div className="space-y-8">
      <SectionHeader
        title="Voice assistant"
        description={
          <>
            Talk to Kvistcode hands-free: ask what your agents are doing, start one, send a message or open a view.
            Start it from the title bar
            {vaKeys && vaKeys.length > 0 && (
              <>
                {" "}
                or with{" "}
                <span className="inline-flex gap-0.5 align-middle">
                  {vaKeys.map((k) => (
                    <Kbd key={k}>{k}</Kbd>
                  ))}
                </span>
              </>
            )}
            . It can never approve permissions, delete or archive agents, commit or push. The only settings it changes
            are how it talks and what it remembers.
          </>
        }
      />

      <div className="flex items-start gap-3 rounded-xl border border-warn/30 bg-warn/[0.07] px-4 py-3 text-small leading-[21px] text-fg">
        <ShieldAlert className="mt-0.5 h-4 w-4 shrink-0 text-warn" />
        <p>
          <strong className="font-medium">{VA_PRIVACY_NOTICE}</strong> When you ask about an agent's code changes, parts
          of them are sent too. Unlike dictation, this is not processed on your device. Audio is not saved by Kvistcode.
        </p>
      </div>

      <SettingGroup>
        <SettingRow
          title="Enable the voice assistant"
          description="Nothing is sent to OpenAI until you press Talk or say your wake phrase."
          htmlFor="va-enabled"
        >
          <Switch
            id="va-enabled"
            checked={va.enabled}
            onCheckedChange={(on) => (on ? setConfirm(true) : void update({ enabled: false }))}
          />
        </SettingRow>
        <SettingRow
          title="Hotkey to talk from anywhere"
          description="Starts or stops the assistant even when Kvistcode is in the background. Record a shortcut, or leave it empty to turn it off."
        >
          <DesktopOnly capability="desktopShell">
            <div className="flex max-w-full flex-col items-end gap-1.5">
              <div className="flex items-center gap-1.5">
                {hotkeyCaps.length > 0 ? (
                  <span className="flex items-center gap-1">
                    {hotkeyCaps.map((c, i) => (
                      <Kbd key={`${c}${i}`}>{c}</Kbd>
                    ))}
                  </span>
                ) : (
                  <span className="text-caption text-steel">Off</span>
                )}
                {va.hotkey && (
                  <button
                    type="button"
                    aria-label="Clear hotkey (turn off)"
                    title="Clear (turn off)"
                    disabled={hotkeySaving}
                    onClick={() => void saveHotkey("")}
                    className="flex h-5 w-5 items-center justify-center rounded text-steel transition-colors hover:bg-raised hover:text-fg"
                  >
                    <X className="h-3 w-3" />
                  </button>
                )}
                <HotkeyRecorder disabled={hotkeySaving} onRecord={(acc) => void saveHotkey(acc)} />
              </div>
              {hotkeyError && (
                <p role="alert" className="max-w-[300px] text-right text-meta leading-[16px] text-err">
                  {hotkeyError}
                </p>
              )}
            </div>
          </DesktopOnly>
        </SettingRow>
      </SettingGroup>

      <WakePhraseGroup va={va} update={update} />

      <SettingGroup title="OpenAI account" description="Sessions are billed to this account's API key.">
        {keyAccounts.length === 0 ? (
          <SettingRow
            title="Choose an OpenAI account"
            description={`You have no OpenAI API key account yet. Add one in Accounts (Codex, API key). The key stays in ${secretStoreLabel()}.`}
            stack
          >
            <Button size="sm" variant="primary" onClick={() => setView("accounts")}>
              Open Accounts
            </Button>
          </SettingRow>
        ) : (
          <SettingRow
            title={hasAccount ? "Account" : "Choose an OpenAI account"}
            description="Only OpenAI API key accounts can be used."
            htmlFor="va-account"
            className={cn(!hasAccount && "bg-accent/[0.06]")}
          >
            <Select
              id="va-account"
              aria-label="OpenAI account"
              className="h-8 w-[240px] max-w-full"
              value={va.accountId ?? MISSING}
              onValueChange={(v) => v !== MISSING && void update({ accountId: v })}
              options={accountOptions}
            />
          </SettingRow>
        )}
      </SettingGroup>

      {/* Session settings only matter once an account is chosen. */}
      <div
        inert={!hasAccount}
        className={cn("transition-opacity", !hasAccount && "pointer-events-none opacity-50")}
        aria-disabled={!hasAccount}
      >
        <SettingGroup title="Session">
          <SettingRow
            title="Model"
            description={
              choice?.description ?? `A model you typed under Advanced (${va.model}). Pick one here to go back.`
            }
          >
            <Segmented<string>
              aria-label="Model"
              size="sm"
              value={choice?.value ?? ""}
              onChange={(m) => void update({ model: m })}
              options={VA_MODEL_CHOICES.map((c) => ({ value: c.value, label: c.label }))}
            />
          </SettingRow>
          <SettingRow title="Voice" htmlFor="va-voice">
            <Select
              id="va-voice"
              aria-label="Assistant voice"
              className="h-8 w-[160px]"
              value={voice}
              onValueChange={(voice) => void update({ voice })}
              options={voices.map((v) => ({ value: v, label: v[0]!.toUpperCase() + v.slice(1) }))}
            />
          </SettingRow>
          <SettingRow
            title="How it talks"
            description="Say “talk slower” or “keep it short” and it is saved here for every session. Leave empty for its usual way."
            htmlFor="va-style"
            stack
          >
            <Input
              id="va-style"
              maxLength={300}
              value={style}
              placeholder="For example: slowly, one short sentence at a time"
              onChange={(e) => setStyle(e.target.value)}
              onBlur={commitStyle}
              onKeyDown={(e) => e.key === "Enter" && commitStyle()}
            />
          </SettingRow>
          <SettingRow
            title="I'm using headphones (allow interrupting)"
            description="Without headphones the microphone is muted while the assistant talks, so your speakers can't make it hear itself. With them, you can talk over it."
            htmlFor="va-headphones"
          >
            <Switch
              id="va-headphones"
              checked={va.headphones}
              onCheckedChange={(on) => void update({ headphones: on })}
            />
          </SettingRow>
          <SettingRow
            title="Run actions without asking"
            description={
              <>
                Starting an agent, sending a message or renaming one happens at once, without a card to confirm.
                <LearnMore>
                  Anyone or anything that reaches the assistant, including text an agent wrote, could then trigger those
                  actions with no check from you. The assistant can never approve what an agent asks permission for.
                </LearnMore>
              </>
            }
            htmlFor="va-autoconfirm"
          >
            <Switch
              id="va-autoconfirm"
              checked={va.autoConfirm}
              onCheckedChange={(on) => void update({ autoConfirm: on })}
            />
          </SettingRow>
          <SettingRow
            title="Agents it starts"
            description={
              <>
                Ask before they change files or run commands, or work in your default mode for new agents.
                {va.agentMode === "default" && va.autoConfirm && (
                  <span role="note" className="mt-1 block text-warn">
                    With “Run actions without asking” on, something misheard can start an agent that changes files at
                    once.
                  </span>
                )}
              </>
            }
          >
            <Segmented<VoiceAssistantSettings["agentMode"]>
              aria-label="Agents it starts"
              size="sm"
              value={va.agentMode}
              onChange={(agentMode) => void update({ agentMode })}
              options={[
                { value: "ask", label: "Ask first" },
                { value: "default", label: "My default" },
              ]}
            />
          </SettingRow>
          <SettingRow
            title="Speaks up by itself"
            description="During a session it can tell you when an agent finishes, fails or needs you."
            htmlFor="va-speak-up"
          >
            <Select
              id="va-speak-up"
              aria-label="Speaks up by itself"
              className="h-8 w-[200px]"
              value={va.speakUp}
              onValueChange={(v) => void update({ speakUp: v as VoiceSpeakUp })}
              options={SPEAK_UP}
            />
          </SettingRow>
          <SettingRow
            title="Sounds"
            description="A short quiet tone when it hears your wake phrase, is ready, pauses, ends or fails."
            htmlFor="va-sounds"
          >
            <Switch id="va-sounds" checked={va.sounds} onCheckedChange={(on) => void update({ sounds: on })} />
          </SettingRow>
          <SettingRow
            title="Maximum session length"
            description="The session ends by itself after this long, so a forgotten one can't keep billing. You get a warning a minute before, and can keep going."
            htmlFor="va-max"
          >
            <Select
              id="va-max"
              aria-label="Maximum session length"
              className="h-8 w-[130px]"
              value={String(va.maxSessionMins)}
              onValueChange={(v) => void update({ maxSessionMins: Number(v) })}
              options={SESSION_LENGTHS.map((m) => ({ value: String(m), label: `${m} min` }))}
            />
          </SettingRow>
          <SettingRow
            title="End after silence"
            description="Ends the session when nobody has spoken for this long."
            htmlFor="va-silence"
          >
            <Select
              id="va-silence"
              aria-label="End after silence"
              className="h-8 w-[130px]"
              value={String(va.silenceTimeoutSecs)}
              onValueChange={(v) => void update({ silenceTimeoutSecs: Number(v) })}
              options={SILENCE_TIMEOUTS.map((s) => ({
                value: String(s),
                label: s < 120 ? `${s} sec` : `${s / 60} min`,
              }))}
            />
          </SettingRow>
          <SettingRow
            title="Daily limit"
            description="No new session starts once voice has cost about this much today. It is an estimate, and separate from the agents' daily budget."
            htmlFor="va-daily-limit"
          >
            <Select
              id="va-daily-limit"
              aria-label="Daily limit"
              className="h-8 w-[130px]"
              value={va.dailyLimitUsd === null ? NO_LIMIT : String(va.dailyLimitUsd)}
              onValueChange={(v) => void update({ dailyLimitUsd: v === NO_LIMIT ? null : Number(v) })}
              options={[
                { value: NO_LIMIT, label: "No limit" },
                // One set by hand stays as it is.
                ...[...new Set([...DAILY_LIMITS, ...(va.dailyLimitUsd === null ? [] : [va.dailyLimitUsd])])]
                  .sort((a, b) => a - b)
                  .map((usd) => ({ value: String(usd), label: `$${usd}` })),
              ]}
            />
          </SettingRow>
          <div>
            <button
              type="button"
              aria-expanded={advanced}
              onClick={() => setAdvanced((v) => !v)}
              className="flex w-full items-center gap-1.5 px-4 py-3 text-left text-body font-medium text-muted transition-colors hover:text-fg"
            >
              <ChevronRight className={cn("h-3.5 w-3.5 transition-transform", advanced && "rotate-90")} />
              Advanced
            </button>
            {advanced && (
              <div className="border-t border-line">
                <SettingRow
                  title="Model id"
                  description={`Any OpenAI Realtime or GPT-Live model id; it replaces the choice above. Default: ${VA_MODEL_DEFAULT}.`}
                  htmlFor="va-model"
                >
                  <Input
                    id="va-model"
                    className="h-8 w-[200px]"
                    value={model}
                    spellCheck={false}
                    onChange={(e) => setModel(e.target.value)}
                    onBlur={commitModel}
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        commitModel();
                      }
                    }}
                  />
                </SettingRow>
              </div>
            )}
          </div>
        </SettingGroup>
      </div>

      <SettingGroup
        title="What it remembers"
        description="Say “remember that…” and it is kept here. It is sent to OpenAI at the start of every session."
      >
        {va.notes.length === 0 ? (
          <p className="px-4 py-3.5 text-caption leading-[20px] text-steel">Nothing yet.</p>
        ) : (
          <ul aria-label="What it remembers" className="divide-y divide-line">
            {va.notes.map((note, i) => (
              <li key={`${i}-${note}`} className="flex items-start gap-3 px-4 py-2.5">
                <span className="selectable min-w-0 flex-1 break-words text-small leading-[20px] text-fg">{note}</span>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label={`Forget: ${note}`}
                  title="Forget this"
                  onClick={() => void update({ notes: va.notes.filter((_, j) => j !== i) })}
                >
                  <X />
                </Button>
              </li>
            ))}
          </ul>
        )}
      </SettingGroup>

      <SettingGroup title="This month">
        <SettingRow
          title={`${minutes} min used`}
          description="The cost is an estimate from the usage OpenAI reports, at the published rates of the model each session used. Your OpenAI usage page has the real figure."
        >
          <span className="tabular text-body text-fg">
            ~{formatCost(usage?.costUsd ?? 0)} <span className="text-steel">estimate</span>
          </span>
        </SettingRow>
      </SettingGroup>

      <ConfirmDialog
        open={confirm}
        onOpenChange={setConfirm}
        title="Turn on the voice assistant?"
        description={VA_PRIVACY_NOTICE}
        confirmLabel="Turn on"
        onConfirm={async () => {
          try {
            await enable();
          } catch (e) {
            toast.error(errorMessage(e));
          }
        }}
      >
        <p className="text-small text-muted">
          You'll also need to pick an OpenAI API key account below. You can turn this off any time.
        </p>
      </ConfirmDialog>
    </div>
  );
}
