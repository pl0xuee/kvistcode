import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { AttachButton, AttachmentTray, usePhotoPicker } from "@/components/Attachments";
import { FolderPicker } from "@/components/FolderPicker";
import { AccountDot, ProviderBadge } from "@/components/Identity";
import { Icon } from "@/components/Icon";
import { Sheet } from "@/components/Sheet";
import { TopBar } from "@/components/TopBar";
import { Button, IconButton } from "@/components/ui";
import { errorMessage, newIdempotencyKey } from "@/lib/api";
import { cn } from "@/lib/cn";
import { createAgent } from "@/lib/controller";
import { basename } from "@/lib/format";
import { accountNote, safeColor } from "@/lib/meta";
import { mergeAttachments } from "@/lib/attachments";
import { KEEP, saveWorkChoice, WORK_TYPES } from "@/lib/modelGuide";
import { accountProblem, agentChoices, choiceCaption, initialForm, looksLikePath, saveLast, validate, type NewAgentForm } from "@/lib/newAgent";
import { draftGeneration, draftKey, saveDraft } from "@/lib/drafts";
import { createFolder, listFolder, recentFolders } from "@/lib/folders";
import { storage } from "@/lib/storage";
import { goBack, navigate } from "@/lib/router";
import { useStore } from "@/lib/store";
import type { Attachment } from "@/lib/types";
import { PERMISSION_DESCRIPTION, PERMISSION_LABEL } from "@shared/permissionModes";
import { EmptyState, ErrorState } from "./States";
import { hw } from "@/lib/host";
import { signInLabel } from "@/lib/usage";

const NEW_DRAFT = draftKey("new-agent");

const PROJECTS_SHOWN = 5;

export function NewAgent() {
  const accounts = useStore((s) => s.accounts);
  const customAgents = useStore((s) => s.customAgents);
  const projects = useStore((s) => s.projects);
  const templates = useStore((s) => s.templates);
  const defaultWorktree = useStore((s) => s.defaultWorktree);
  const defaultPermissionMode = useStore((s) => s.defaultPermissionMode);
  const claudeChoicesRemembered = useStore((s) => s.claudeChoicesRemembered);
  const stateStatus = useStore((s) => s.stateStatus);
  const stateError = useStore((s) => s.stateError);
  const agents = useStore((s) => s.agents);

  const choices = useMemo(() => agentChoices(Object.values(accounts), Object.values(customAgents)), [accounts, customAgents]);
  const [form, setForm] = useState<NewAgentForm | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<{ message: string; field?: string } | null>(null);
  const [customPath, setCustomPath] = useState(false);
  const [allProjects, setAllProjects] = useState(false);
  const [advanced, setAdvanced] = useState(false);
  const [browsing, setBrowsing] = useState(false);
  const [sheet, setSheet] = useState<null | "agent" | "account" | "folder" | "work" | "permissions">(null);
  const promptRef = useRef<HTMLTextAreaElement>(null);
  const recent = useMemo(() => recentFolders(Object.values(agents)), [agents]);

  // Initialise once the state (accounts, projects) is available.
  useEffect(() => {
    if (form || stateStatus !== "ready") return;
    const f = initialForm(choices, projects, defaultWorktree, undefined, defaultPermissionMode, claudeChoicesRemembered);
    setForm({ ...f, prompt: f.prompt || (storage.get(NEW_DRAFT) ?? "") });
    setCustomPath(!projects.length);
    // Straight into the task, once the screen has settled (so iOS raises the keyboard).
    setTimeout(() => promptRef.current?.focus({ preventScroll: true }), 150);
  }, [choices, claudeChoicesRemembered, defaultPermissionMode, defaultWorktree, form, projects, stateStatus]);

  // One Idempotency-Key per distinct request: pressing Start again after a
  // timeout retries the same request (no duplicate agent); editing the form
  // makes it a new request.
  const requestKey = useRef<string | null>(null);
  // The first message is kept like a composer draft: Back or a reload must not lose it.
  const sent = useRef(false);
  const draft = form?.prompt;
  useEffect(() => {
    if (draft === undefined || sent.current) return;
    const t = setTimeout(() => saveDraft("new-agent", draft, since.current), 300);
    return () => clearTimeout(t);
  }, [draft]);
  // And at once when leaving, unless it was sent or purged (unpaired) meanwhile.
  const latest = useRef(draft);
  latest.current = draft;
  const since = useRef(draftGeneration("new-agent"));
  useEffect(
    () => () => {
      if (latest.current !== undefined && !sent.current) saveDraft("new-agent", latest.current, since.current);
    },
    [],
  );
  const [progress, setProgress] = useState<number | null>(null);
  const update = (patch: Partial<NewAgentForm>) => {
    setForm((f) => (f ? { ...f, ...patch } : f));
    setError(null);
    requestKey.current = null;
  };
  // A typed folder that isn't there yet: offer to create it (checked once typing pauses).
  const typed = customPath ? (form?.projectPath.trim() ?? "") : "";
  const [missing, setMissing] = useState<string | null>(null);
  const [creating, setCreating] = useState(false);
  useEffect(() => {
    setMissing(null);
    if (!looksLikePath(typed)) return;
    let live = true;
    const t = setTimeout(() => {
      listFolder(typed)
        .then((l) => live && !l.exists && setMissing(typed))
        // Older servers can't tell; starting the agent still reports a missing folder.
        .catch(() => {});
    }, 600);
    return () => {
      live = false;
      clearTimeout(t);
    };
  }, [typed]);
  const create = async () => {
    if (!missing || creating) return;
    setCreating(true);
    try {
      const made = await createFolder(missing);
      setMissing(null);
      if (made.path !== missing) update({ projectPath: made.path });
    } catch (e) {
      setError({ message: errorMessage(e), field: "folder" });
    } finally {
      setCreating(false);
    }
  };
  const picker = usePhotoPicker(form?.attachments ?? [], (list: Attachment[]) => {
    setForm((f) => (f ? { ...f, attachments: mergeAttachments(f.attachments, list).list } : f));
    requestKey.current = null;
  });

  let body: ReactNode;
  if (stateStatus === "error" && !choices.length) {
    body = <ErrorState title="Couldn't load your accounts" body={stateError} onRetry={() => location.reload()} />;
  } else if (!form) {
    body = <div className="skeleton mt-2 h-64 w-full rounded-2xl" aria-busy="true" aria-label="Loading" />;
  } else if (!choices.length) {
    body = (
      <EmptyState
        icon="user"
        title="No accounts yet"
        body={hw("Add a Claude, Codex, Grok, Gemini or custom agent account in Kvistcode on your computer, then come back to start agents from here.")}
        action={{ label: "Back to agents", onClick: () => navigate({ name: "fleet" }, { replace: true }) }}
      />
    );
  } else {
    const choice = choices.find((c) => c.key === form.choiceKey) ?? null;
    const account = choice?.accounts.find((a) => a.id === form.accountId);
    const problem = accountProblem(account);
    const visibleProjects = allProjects ? projects : projects.slice(0, PROJECTS_SHOWN);
    const work = WORK_TYPES.find((w) => w.id === form.workType);
    const folderLabel = form.projectPath.trim() ? basename(form.projectPath.trim()) : "Choose a folder";
    const pickProject = (p: string) => {
      setCustomPath(false);
      update({ projectPath: p });
      setSheet(null);
    };
    body = (
      <div className="space-y-5">
        <section>
          <h2 className="mb-2 px-1 text-page leading-5 font-semibold text-fg">
            <label htmlFor="new-agent-prompt">What should it do?</label>
          </h2>
          <div className="rounded-2xl border border-line-strong bg-card focus-within:border-accent/60 edge">
            <textarea
              id="new-agent-prompt"
              ref={promptRef}
              value={form.prompt}
              onChange={(e) => update({ prompt: e.target.value })}
              rows={4}
              placeholder="Describe the task"
              aria-describedby="new-agent-prompt-hint"
              className="block w-full resize-y rounded-2xl bg-transparent px-4 py-3 text-title leading-[22px] text-fg outline-none placeholder:text-steel"
            />
            <div className="flex items-center gap-1 border-t border-line/70 px-1.5 py-0.5">
              {picker.element}
              <AttachButton picker={picker} />
              <button
                type="button"
                onClick={picker.openCamera}
                disabled={picker.busy || picker.full}
                className="press inline-flex h-11 items-center gap-1.5 rounded-xl px-2 text-body font-medium text-muted disabled:opacity-40"
              >
                <Icon name="camera" size={18} />
                Take photo
              </button>
              <span className="ml-auto pr-2 text-caption text-steel">{form.attachments.length ? `${form.attachments.length} of 4` : ""}</span>
            </div>
          </div>
          <p id="new-agent-prompt-hint" className="mt-1.5 px-1 text-caption leading-[18px] text-steel">
            Optional. Leave it empty and the agent waits for you.
          </p>
          <AttachmentTray
            attachments={form.attachments}
            onRemove={(i) => update({ attachments: form.attachments.filter((_, j) => j !== i) })}
            className="pt-3 pr-3"
          />
          {templates.length > 0 && (
            <div className="scroll-x -mx-1 mt-2 flex gap-1.5 px-1 pb-0.5" role="group" aria-label="Templates">
              {templates.map((t) => (
                <button
                  key={t.id}
                  type="button"
                  onClick={() => update({ prompt: form.prompt.trim() ? `${form.prompt.trimEnd()}\n\n${t.text}` : t.text })}
                  className="press inline-flex h-11 shrink-0 items-center gap-1.5 rounded-full border border-line-strong bg-card px-3 text-body text-fg"
                >
                  <Icon name="plus" size={14} className="text-steel" />
                  {t.name}
                </button>
              ))}
            </div>
          )}
        </section>

        <section>
          <h2 className="mb-2 px-1 text-body leading-[18px] font-medium text-muted">Runs with</h2>
          <div role="group" aria-label="Setup" className="flex flex-wrap gap-2">
            <SetupChip label="Agent" invalid={error?.field === "agent"} onClick={() => setSheet("agent")}>
              {choice && <ProviderBadge agent={{ provider: choice.provider, customAgentId: choice.customAgentId }} size={22} />}
              {choice?.name ?? "Choose"}
            </SetupChip>
            {choice && choice.accounts.length > 1 && (
              <SetupChip label="Account" invalid={error?.field === "account"} warn={!!problem} onClick={() => setSheet("account")}>
                {account && <AccountDot color={safeColor(account.color)} size={8} />}
                {account?.name ?? "Choose"}
              </SetupChip>
            )}
            <SetupChip label="Folder" invalid={error?.field === "folder"} onClick={() => setSheet("folder")}>
              <Icon name="folder" size={16} className="shrink-0 text-steel" />
              {folderLabel}
              {form.worktree && <span className="text-steel">· worktree</span>}
            </SetupChip>
            {choice?.provider === "claude" && (
              <SetupChip label="Kind of work" onClick={() => setSheet("work")}>
                <Icon name="gauge" size={16} className="shrink-0 text-steel" />
                {work ? work.label : "My usual model"}
              </SetupChip>
            )}
            {form.permissionMode && (
              <SetupChip label="Permissions" danger={form.permissionMode === "full"} onClick={() => setSheet("permissions")}>
                <Icon name="shield" size={16} className="shrink-0 text-steel" />
                {PERMISSION_LABEL[form.permissionMode]}
              </SetupChip>
            )}
          </div>
          {error?.field && <FieldError>{error.message}</FieldError>}
          {problem && <AccountWarning>{problem}</AccountWarning>}
        </section>

        <section>
          <button
            type="button"
            onClick={() => setAdvanced((v) => !v)}
            aria-expanded={advanced}
            className="press -mx-1 flex h-11 items-center gap-1.5 rounded-lg px-1 text-body font-medium text-muted"
          >
            More options
            <Icon name="chevronDown" size={15} className={cn("transition-transform duration-150", !advanced && "-rotate-90")} />
          </button>
          {advanced && (
            <div className="animate-fade space-y-4">
              <div>
                <label htmlFor="new-agent-title" className="mb-1.5 block text-body font-medium text-muted">
                  Name <span className="font-normal text-steel">(optional)</span>
                </label>
                <input
                  id="new-agent-title"
                  value={form.title}
                  onChange={(e) => update({ title: e.target.value })}
                  placeholder="Named from the first message if empty"
                  maxLength={120}
                  className="block h-12 w-full rounded-xl border border-line-strong bg-card px-3.5 text-title text-fg outline-none placeholder:text-steel focus:border-accent/60"
                />
              </div>
              <div>
                <label htmlFor="new-agent-model" className="mb-1.5 block text-body font-medium text-muted">
                  Model <span className="font-normal text-steel">(optional)</span>
                </label>
                <input
                  id="new-agent-model"
                  value={form.model}
                  onChange={(e) => update({ model: e.target.value })}
                  placeholder="The agent's default"
                  autoCapitalize="off"
                  autoCorrect="off"
                  spellCheck={false}
                  maxLength={200}
                  className="block h-12 w-full rounded-xl border border-line-strong bg-card px-3.5 font-mono text-title text-fg outline-none placeholder:font-sans placeholder:text-steel focus:border-accent/60"
                />
                <p className="mt-1.5 px-1 text-caption leading-[18px] text-steel">
                  {choice?.provider === "local"
                    ? "The name of a model your local server has loaded."
                    : "A model id this agent understands (they differ per provider). You can also change the model after it starts."}
                </p>
              </div>
            </div>
          )}
        </section>

        <Sheet open={sheet === "agent"} onClose={() => setSheet(null)} title="Agent">
          <div className="grid grid-cols-2 gap-2 sm:grid-cols-3" role="radiogroup" aria-label="Agent">
            {choices.map((c) => {
              const selected = c.key === form.choiceKey;
              const caption = choiceCaption(c);
              return (
                <button
                  key={c.key}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  onClick={() => {
                    update({
                      choiceKey: c.key,
                      accountId: c.accounts.some((a) => a.id === form.accountId) ? form.accountId : (c.accounts[0]?.id ?? null),
                    });
                    setSheet(null);
                  }}
                  className={cn(
                    "press flex min-h-[60px] items-center gap-2.5 rounded-2xl border px-3 py-2.5 text-left",
                    selected ? "border-accent/60 bg-accent/[0.06]" : "border-line bg-card",
                  )}
                >
                  <ProviderBadge agent={{ provider: c.provider, customAgentId: c.customAgentId }} size={34} />
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-copy leading-5 font-semibold text-fg">{c.name}</span>
                    <span className={cn("block truncate text-caption leading-4", caption.warn ? "text-warn" : "text-steel")}>{caption.text}</span>
                  </span>
                </button>
              );
            })}
          </div>
        </Sheet>

        {choice && choice.accounts.length > 1 && (
          <Sheet open={sheet === "account"} onClose={() => setSheet(null)} title="Account" description={`Which ${choice.name} account runs it`}>
            <RadioList
              label="Account"
              items={choice.accounts.map((a) => ({
                key: a.id,
                selected: a.id === form.accountId,
                onSelect: () => {
                  update({ accountId: a.id });
                  setSheet(null);
                },
                content: (
                  <>
                    <AccountDot color={safeColor(a.color)} size={9} />
                    <span className="min-w-0 flex-1">
                      <span className="block truncate text-page text-fg">{a.name}</span>
                      {accountProblem(a) ? (
                        <span className="block truncate text-caption text-warn">{signInLabel(a) ?? "Needs attention"}</span>
                      ) : (
                        accountNote(a) && <span className="block truncate text-caption text-muted">{accountNote(a)}</span>
                      )}
                    </span>
                  </>
                ),
              }))}
            />
          </Sheet>
        )}

        <Sheet open={sheet === "folder"} onClose={() => setSheet(null)} title="Folder" description="Where the agent works">
          {projects.length > 0 && (
            <RadioList
              label="Folder"
              items={[
                ...visibleProjects.map((p) => ({
                  key: p,
                  selected: !customPath && p === form.projectPath,
                  onSelect: () => pickProject(p),
                  content: (
                    <>
                      <Icon name="folder" size={18} className="shrink-0 text-steel" />
                      <span className="min-w-0 flex-1">
                        <span className="block truncate text-page text-fg">{basename(p)}</span>
                        <span className="block truncate font-mono text-micro text-steel" title={p}>
                          {p}
                        </span>
                      </span>
                    </>
                  ),
                })),
                {
                  key: "__other",
                  selected: customPath,
                  onSelect: () => {
                    setCustomPath(true);
                    update({ projectPath: "" });
                  },
                  content: (
                    <>
                      <Icon name="pencil" size={17} className="shrink-0 text-steel" />
                      <span className="flex-1 text-page text-fg">Another folder…</span>
                    </>
                  ),
                },
              ]}
            />
          )}
          {projects.length > PROJECTS_SHOWN && !allProjects && (
            <button type="button" onClick={() => setAllProjects(true)} className="press mt-1 h-11 px-1 text-body font-medium text-accent">
              Show all {projects.length} folders
            </button>
          )}
          {customPath && (
            <PathInput
              value={form.projectPath}
              onChange={(projectPath) => update({ projectPath })}
              onBrowse={() => {
                setSheet(null);
                setBrowsing(true);
              }}
              invalid={error?.field === "folder"}
              autoFocus={projects.length > 0}
            />
          )}
          {customPath && missing !== null && missing === form.projectPath.trim() && (
            <div role="status" className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1.5 rounded-xl border border-line bg-card px-3 py-2">
              <span className="min-w-0 flex-1 text-body text-fg/90">This folder doesn't exist yet. Create it?</span>
              <Button size="sm" variant="secondary" icon="plus" loading={creating} onClick={() => void create()}>
                Create
              </Button>
            </div>
          )}
          {customPath && recent.length > 0 && (
            <div className="scroll-x -mx-1 mt-2 flex gap-1.5 px-1 pb-0.5" role="group" aria-label="Recent folders">
              {recent.map((p) => (
                <button
                  key={p}
                  type="button"
                  title={p}
                  aria-pressed={p === form.projectPath.trim()}
                  onClick={() => update({ projectPath: p })}
                  className={cn(
                    "press inline-flex h-11 max-w-[14rem] shrink-0 items-center gap-1.5 rounded-full border px-3 text-body text-fg",
                    p === form.projectPath.trim() ? "border-accent/60 bg-accent/[0.06]" : "border-line-strong bg-card",
                  )}
                >
                  <Icon name="folder" size={14} className="shrink-0 text-steel" />
                  <span className="truncate">{basename(p)}</span>
                </button>
              ))}
            </div>
          )}
          {error?.field === "folder" && <FieldError>{error.message}</FieldError>}
          <Toggle
            className="mt-3"
            checked={form.worktree}
            onChange={(worktree) => update({ worktree })}
            label="Isolated worktree"
            description="Works on its own git branch so your checkout stays untouched."
          />
          <Button variant="primary" size="lg" className="mt-3 w-full" onClick={() => setSheet(null)}>
            Done
          </Button>
        </Sheet>

        {choice?.provider === "claude" && (
          <Sheet open={sheet === "work"} onClose={() => setSheet(null)} title="What is this agent for?" description="Picks the model and how hard it thinks. You can change both after it starts.">
            <RadioList
              label="Kind of work"
              items={[...WORK_TYPES.map((w) => ({ id: w.id, label: w.label, blurb: w.blurb })), { id: KEEP, label: "My usual model", blurb: "The model and effort you used last" }].map((w) => ({
                key: w.id,
                selected: form.workType === w.id,
                onSelect: () => {
                  update({ workType: w.id });
                  setSheet(null);
                },
                content: (
                  <span className="min-w-0 flex-1">
                    <span className="block truncate text-page text-fg">{w.label}</span>
                    <span className="block text-caption text-muted">{w.blurb}</span>
                  </span>
                ),
              }))}
            />
          </Sheet>
        )}

        {form.permissionMode && (
          <Sheet open={sheet === "permissions"} onClose={() => setSheet(null)} title="Permissions" description="What it may do without asking you">
            <RadioList
              label="Permissions"
              items={(["ask", "auto", "full"] as const).map((m) => ({
                key: m,
                selected: form.permissionMode === m,
                onSelect: () => {
                  update({ permissionMode: m });
                  setSheet(null);
                },
                content: (
                  <span className="min-w-0 flex-1">
                    <span className={cn("block truncate text-page", m === "full" ? "text-err" : "text-fg")}>{PERMISSION_LABEL[m]}</span>
                    <span className="block text-caption text-muted">{PERMISSION_DESCRIPTION[m]}</span>
                  </span>
                ),
              }))}
            />
          </Sheet>
        )}

        <FolderPicker
          open={browsing}
          start={form.projectPath}
          onClose={() => setBrowsing(false)}
          onPick={(projectPath) => {
            setCustomPath(true);
            update({ projectPath });
          }}
        />
      </div>
    );
  }

  const start = async () => {
    if (!form || submitting) return;
    const v = validate(form, choices);
    if (!v.ok) {
      setError({ message: v.error, field: v.field });
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      requestKey.current ??= newIdempotencyKey();
      const uploading = !!v.request.attachments?.length;
      if (uploading) setProgress(0);
      const id = await createAgent(v.request, requestKey.current, uploading ? setProgress : undefined);
      saveLast({ choiceKey: form.choiceKey!, accountId: v.request.accountId, projectPath: v.request.projectPath });
      if (v.request.provider === "claude") saveWorkChoice(form.workType);
      storage.remove(NEW_DRAFT);
      sent.current = true;
      navigate({ name: "agent", agentId: id }, { replace: true });
    } catch (e) {
      setError({ message: errorMessage(e) });
      setSubmitting(false);
    } finally {
      setProgress(null);
    }
  };

  return (
    <div className="flex min-h-dvh flex-col">
      <TopBar left={<IconButton icon="chevronLeft" label="Back" onClick={goBack} />}>
        <h1 className="text-title font-semibold text-fg">New agent</h1>
      </TopBar>
      <main className="mx-auto w-full max-w-[720px] flex-1 px-safe pt-5 pb-8">{body}</main>
      {form && choices.length > 0 && (
        <div className="chrome sticky bottom-0 z-20 border-t border-line/70 pb-[max(12px,var(--safe-bottom))]">
          <div className="mx-auto w-full max-w-[720px] px-safe pt-3">
            {error && !error.field && (
              <p role="alert" className="mb-2 flex items-start gap-2 text-body text-err">
                <Icon name="alertCircle" size={16} className="mt-0.5 shrink-0" />
                {error.message}
              </p>
            )}
            <Button variant="primary" size="lg" icon="play" className="w-full" loading={submitting} onClick={() => void start()}>
              {submitting ? (progress !== null && progress < 1 ? `Uploading photos… ${Math.round(progress * 100)}%` : "Starting…") : "Start agent"}
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}

/** One choice in the "Runs with" row: what is picked now; tapping it opens the full list. */
function SetupChip({
  label,
  invalid,
  warn,
  danger,
  onClick,
  children,
}: {
  label: string;
  invalid?: boolean;
  warn?: boolean;
  danger?: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      aria-haspopup="dialog"
      className={cn(
        "press inline-flex h-11 max-w-full min-w-0 items-center gap-1.5 rounded-full border bg-card pr-2.5 pl-3 text-copy leading-5",
        invalid ? "border-err/60" : warn ? "border-warn/50" : "border-line-strong",
        danger ? "text-err" : "text-fg",
      )}
    >
      <span className="sr-only">{label}: </span>
      <span className="inline-flex min-w-0 items-center gap-1.5 truncate">{children}</span>
      <Icon name="chevronDown" size={14} className="shrink-0 text-steel" />
    </button>
  );
}

function AccountWarning({ children }: { children: ReactNode }) {
  return (
    <p role="status" className="mt-2 flex items-start gap-2 rounded-xl border border-warn/30 bg-warn/[0.07] px-3 py-2.5 text-body text-fg/90">
      <Icon name="alert" size={16} className="mt-px shrink-0 text-warn" />
      {children}
    </p>
  );
}

function FieldError({ children }: { children: ReactNode }) {
  return (
    <p role="alert" className="mt-2 flex items-center gap-1.5 px-1 text-body text-err">
      <Icon name="alertCircle" size={15} className="shrink-0" />
      {children}
    </p>
  );
}

function RadioList({
  label,
  items,
}: {
  label: string;
  items: { key: string; selected: boolean; onSelect: () => void; content: ReactNode }[];
}) {
  return (
    <div role="radiogroup" aria-label={label} className="overflow-hidden rounded-2xl border border-line bg-card">
      {items.map((it, i) => (
        <button
          key={it.key}
          type="button"
          role="radio"
          aria-checked={it.selected}
          onClick={it.onSelect}
          className={cn("press-row flex min-h-[52px] w-full items-center gap-3 px-3.5 py-2 text-left", i > 0 && "border-t border-line/70")}
        >
          {it.content}
          <span
            className={cn(
              "inline-flex h-5 w-5 shrink-0 items-center justify-center rounded-full border-2",
              it.selected ? "border-accent bg-accent text-accent-fg" : "border-line-strong",
            )}
            aria-hidden
          >
            {it.selected && <Icon name="check" size={12} strokeWidth={3} />}
          </span>
        </button>
      ))}
    </div>
  );
}

function PathInput({
  value,
  onChange,
  onBrowse,
  invalid,
  autoFocus,
}: {
  value: string;
  onChange: (v: string) => void;
  onBrowse: () => void;
  invalid: boolean;
  autoFocus: boolean;
}) {
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (autoFocus) ref.current?.focus();
  }, [autoFocus]);
  return (
    <div className="mt-2">
      <label htmlFor="new-agent-path" className="sr-only">
        {hw("Folder path on your computer")}
      </label>
      <div className="flex items-center gap-2">
        <input
          id="new-agent-path"
          ref={ref}
          value={value}
          onChange={(e) => onChange(e.target.value)}
          placeholder="/home/you/code/project"
          autoCapitalize="off"
          autoCorrect="off"
          spellCheck={false}
          inputMode="url"
          aria-invalid={invalid}
          className={cn(
            "block h-12 w-full min-w-0 flex-1 rounded-xl border bg-card px-3.5 font-mono text-title text-fg outline-none placeholder:text-steel focus:border-accent/60",
            invalid ? "border-err/60" : "border-line-strong",
          )}
        />
        <Button variant="secondary" icon="folder" className="h-12" onClick={onBrowse}>
          Browse
        </Button>
      </div>
      <p className="mt-1.5 px-1 text-caption text-steel">{hw("Full path of a folder on your computer.")}</p>
    </div>
  );
}

function Toggle({
  checked,
  onChange,
  label,
  description,
  className,
}: {
  checked: boolean;
  onChange: (v: boolean) => void;
  label: string;
  description?: string;
  className?: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      onClick={() => onChange(!checked)}
      className={cn("press-row flex min-h-14 w-full items-center gap-3 rounded-2xl border border-line bg-card px-4 py-2.5 text-left", className)}
    >
      <span className="min-w-0 flex-1">
        <span className="block text-page text-fg">{label}</span>
        {description && <span className="mt-0.5 block text-caption text-muted">{description}</span>}
      </span>
      <span
        className={cn("relative inline-flex h-[30px] w-[50px] shrink-0 rounded-full", checked ? "bg-accent" : "bg-raised border border-line-strong")}
        aria-hidden
      >
        <span
          className="absolute top-[3px] h-6 w-6 rounded-full bg-white shadow transition-transform duration-150"
          style={{ transform: `translateX(${checked ? 23 : 3}px)` }}
        />
      </span>
    </button>
  );
}
