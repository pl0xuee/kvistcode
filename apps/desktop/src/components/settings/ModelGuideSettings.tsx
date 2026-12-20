import { useEffect, useMemo, useState } from "react";
import { toast } from "sonner";
import { ConfirmDialog } from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Segmented } from "@/components/ui/segmented";
import { api } from "@/lib/api";
import {
  agentsOffRecommended,
  onModelSetupChange,
  readWorkChoice,
  saveWorkChoice,
  type SwitchTarget,
  WORK_TYPES,
} from "@/lib/modelGuide";
import { readUndo, rememberForRevert, setupPreset, type SetupPreset } from "@/lib/modelSetup";
import { ModelSetupDialog } from "../ModelSetupDialog";
import { revertModelSetup } from "./modelSetupActions";
import type { Settings } from "@/lib/types";
import { useApp } from "@/store/app";
import { LearnMore } from "./Disclosure";
import { SettingGroup, SettingRow } from "./SettingRow";
import { applyTokenSaver } from "./TokenSavingSettings";
import { saveSettingsPatch } from "./settingsErrors";

/** The kind of work the recommended setup starts new Claude agents on (Opus at medium effort). */
const RECOMMENDED = WORK_TYPES[0];

/** Puts sub-agents on Sonnet unless a sub-agent model is already chosen. False if it couldn't save. */
async function helpersOnSonnet(): Promise<boolean> {
  const saver = useApp.getState().settings?.tokenSaver;
  if (!saver || saver.subagentModel) return true;
  return saveSettingsPatch({ tokenSaver: { ...saver, subagentModel: "sonnet" } }, (message) =>
    toast.error("Couldn't save settings", { description: message }),
  );
}

/**
 * Anthropic's advice in one step: new Claude agents start on Opus at medium effort and helper agents
 * run on Sonnet. A helper model you already chose (Sonnet or Haiku) is left alone. Running agents keep
 * what they have. Returns whether it was applied.
 */
export async function applyRecommendedModels(): Promise<boolean> {
  const saver = useApp.getState().settings?.tokenSaver;
  const change = await rememberForRevert(saver);
  if (!(await helpersOnSonnet())) {
    change.cancel();
    return false;
  }
  saveWorkChoice(RECOMMENDED.id);
  toast.success("Recommended models are on", {
    description: `New Claude agents start on Opus at ${RECOMMENDED.effort} effort, and their sub-agents run on ${
      saver?.subagentModel === "haiku" ? "Haiku" : "Sonnet"
    }. Running agents keep what they have; pick another kind of work next to the prompt any time.`,
    action: { label: "Undo", onClick: () => void revertModelSetup(change.id) },
  });
  return true;
}

const agentsWord = (n: number) => `${n} ${n === 1 ? "agent" : "agents"}`;

/**
 * Moves agents you already have to Opus at medium effort: the model first (a new model can reset
 * effort), then effort. Each keeps its conversation. Helpers go on Sonnet first unless you chose a
 * helper model; an agent picks that up when its Claude Code starts, so an idle one gets it now and a
 * running one on its next restart. Returns how many failed (all of them if the helper setting
 * couldn't be saved).
 */
export async function switchAgentsToRecommended(targets: readonly SwitchTarget[]): Promise<number> {
  const helper = useApp.getState().settings?.tokenSaver.subagentModel === "haiku" ? "Haiku" : "Sonnet";
  if (!(await helpersOnSonnet())) return targets.length;
  const results = await Promise.allSettled(
    targets.map(async ({ agent }) => {
      const opt = (id: string) => agent.configOptions?.find((o) => o.id === id);
      if (opt("model")?.currentValue !== RECOMMENDED.model)
        await api.setAgentConfig(agent.id, "model", RECOMMENDED.model);
      if (opt("effort")?.currentValue !== RECOMMENDED.effort)
        await api.setAgentConfig(agent.id, "effort", RECOMMENDED.effort);
    }),
  );
  const failed = results.filter((r) => r.status === "rejected").length;
  if (failed) toast.error(`Couldn't switch ${failed} of ${agentsWord(results.length)}`);
  else
    toast.success(`${agentsWord(results.length)} on Opus at ${RECOMMENDED.effort} effort`, {
      description: `Each keeps its conversation. Sub-agents run on ${helper}; an agent that was already busy picks that up when Kvistcode restarts.`,
    });
  return failed;
}

const SETUP_DESCRIPTION: Record<SetupPreset, string> = {
  recommended: "New Claude agents start on Opus at medium effort, with sub-agents on Sonnet.",
  save: "Shorter conversations, tidied command output and concise replies, with sub-agents on Sonnet.",
  custom: "Your own mix of the settings below.",
};

/** "Models" group in Settings → Models & spending: the Setup choice, the starting models, and agents you have now. */
export function ModelGuideSettings({ settings }: { settings: Settings }) {
  const [pick, setPick] = useState(readWorkChoice);
  const [canRevert, setCanRevert] = useState(() => readUndo() !== null);
  useEffect(
    () =>
      onModelSetupChange(() => {
        setPick(readWorkChoice());
        setCanRevert(readUndo() !== null);
      }),
    [],
  );
  const [choosing, setChoosing] = useState(false);
  const [reverting, setReverting] = useState(false);
  const preset = setupPreset(settings, pick);
  const choose = async (next: SetupPreset) => {
    if (next === "custom") return setChoosing(true);
    if (next === "save") return void (await applyTokenSaver());
    // Recommended leaves command output as Claude Code has it: undo the preset's two extras first.
    const t = useApp.getState().settings?.tokenSaver;
    if (t && (t.outputFilter || t.bashOutputMaxChars != null)) {
      const ok = await saveSettingsPatch({ tokenSaver: { ...t, outputFilter: false, bashOutputMaxChars: null } }, (m) =>
        toast.error("Couldn't save settings", { description: m }),
      );
      if (!ok) return;
    }
    if (await applyRecommendedModels()) setPick(RECOMMENDED.id);
  };
  const agents = useApp((s) => s.agents);
  const targets = useMemo(() => agentsOffRecommended(Object.values(agents)), [agents]);
  const longCount = targets.filter((t) => t.long).length;
  const [asking, setAsking] = useState(false);
  const [switching, setSwitching] = useState(false);
  const run = async (list: readonly SwitchTarget[]) => {
    setAsking(false);
    if (list.length === 0) return;
    setSwitching(true);
    try {
      await switchAgentsToRecommended(list);
    } finally {
      setSwitching(false);
    }
  };
  return (
    <SettingGroup title="Models">
      <SettingRow stack title="Setup" description={SETUP_DESCRIPTION[preset]}>
        <Segmented
          aria-label="Setup"
          value={preset}
          onChange={(v) => void choose(v)}
          className="w-full"
          options={[
            { value: "recommended", label: "Recommended" },
            { value: "save", label: "Save tokens" },
            { value: "custom", label: "Custom" },
          ]}
        />
      </SettingRow>
      <SettingRow
        title="Models for new agents"
        description="The model and effort each provider's new agents start with."
      >
        <div className="flex items-center gap-1.5">
          {canRevert && (
            <Button
              size="sm"
              variant="ghost"
              disabled={reverting}
              onClick={() => {
                setReverting(true);
                void revertModelSetup().finally(() => setReverting(false));
              }}
            >
              Revert
            </Button>
          )}
          <Button size="sm" variant="secondary" onClick={() => setChoosing(true)}>
            Choose models…
          </Button>
        </div>
      </SettingRow>
      <ModelSetupDialog open={choosing} onOpenChange={setChoosing} />
      <SettingRow
        title="Agents you have now"
        description={
          <>
            Switch open Claude agents to Opus at medium effort; each keeps its conversation.
            <LearnMore>
              On a long conversation the next message costs more once, because the new model reads it all again.
              Sub-agents move to Sonnet unless you chose another model for them; an agent that is busy now gets that
              when Kvistcode restarts.
            </LearnMore>
          </>
        }
      >
        <Button
          size="sm"
          variant="secondary"
          disabled={targets.length === 0 || switching}
          onClick={() => (longCount ? setAsking(true) : void run(targets))}
        >
          {switching ? "Switching…" : targets.length === 0 ? "All switched" : `Switch ${agentsWord(targets.length)}`}
        </Button>
      </SettingRow>
      <ConfirmDialog
        open={asking}
        onOpenChange={setAsking}
        title={`Switch ${agentsWord(targets.length)} now?`}
        description={`${longCount === 1 ? "One has a long conversation" : `${longCount} have long conversations`}. The new model has to read all of it again, so the next message there costs more than a normal one. You can skip those and switch them later, at a natural break.`}
        confirmLabel="Switch all"
        onConfirm={() => void run(targets)}
      >
        {longCount < targets.length && (
          <Button variant="secondary" onClick={() => void run(targets.filter((t) => !t.long))}>
            Skip long ones
          </Button>
        )}
      </ConfirmDialog>
    </SettingGroup>
  );
}
