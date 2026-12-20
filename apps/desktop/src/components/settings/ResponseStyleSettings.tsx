import { toast } from "sonner";
import { Segmented } from "@/components/ui/segmented";
import { Select } from "@/components/ui/select";
import { Switch } from "@/components/ui/switch";
import { openExternal } from "@/lib/external";
import { LANGUAGES } from "@/lib/languages";
import type { ResponseStyle, Settings } from "@/lib/types";
import { LearnMore } from "./Disclosure";
import { SettingGroup, SettingRow } from "./SettingRow";
import { saveSettingsPatch } from "./settingsErrors";

/** The public explanation of the problem-report option. */
export const PROBLEM_REPORTS_DOC = "https://github.com/pl0xuee/kvistcode/blob/main/docs/REPORTING-PROBLEMS.md";

/** The select's stand-in for "no language chosen" (an item can't have an empty value). */
const MATCH = "match";

const RESPONSE_STYLES: { value: ResponseStyle; label: string; description: string }[] = [
  {
    value: "concise",
    label: "Concise",
    description:
      "The outcome first, then only what you need to decide, verify or act on.",
  },
  {
    value: "balanced",
    label: "Balanced",
    description:
      "The outcome first, then what changed, how it was checked and what is left.",
  },
  {
    value: "detailed",
    label: "Detailed",
    description:
      "A structured write-up: what was done and why, how it was verified, risks and next steps.",
  },
];

/** "Agent replies" group in Settings → New agents. */
export function ResponseStyleSettings({ settings }: { settings: Settings }) {
  const style = settings.responseStyle ?? "concise";
  return (
    <SettingGroup title="Agent replies">
      <SettingRow
        stack
        title="How agents report"
        description={
          <>
            {RESPONSE_STYLES.find((o) => o.value === style)?.description}
            <LearnMore>
              This shapes how agents write their replies, not the work they do. Logs, diffs and long listings stay out of
              a concise reply; agents say where to look. It applies to new agents, and to existing ones the next time
              their session resumes.
            </LearnMore>
          </>
        }
      >
        <Segmented
          aria-label="How agents report"
          value={style}
          onChange={(v) =>
            void saveSettingsPatch({ responseStyle: v }, (message) =>
              toast.error("Couldn't save settings", { description: message }),
            )
          }
          className="w-full"
          options={RESPONSE_STYLES.map((o) => ({ value: o.value, label: o.label }))}
        />
      </SettingRow>
      <SettingRow
        title="Reply language"
        description={
          <>
            The language agents and the voice assistant reply in.
            <LearnMore>
              “Match what I write” answers in the language you write or speak. Code, commands and file names stay as
              they are. It applies like the style above.
            </LearnMore>
          </>
        }
        htmlFor="reply-language"
      >
        <Select
          id="reply-language"
          aria-label="Reply language"
          className="h-8 w-[200px]"
          value={settings.defaultLanguage || MATCH}
          onValueChange={(v) =>
            void saveSettingsPatch({ defaultLanguage: v === MATCH ? "" : v }, (message) =>
              toast.error("Couldn't save settings", { description: message }),
            )
          }
          options={[
            { value: MATCH, label: "Match what I write" },
            ...LANGUAGES.map((l) => ({ value: l, label: l })),
          ]}
        />
      </SettingRow>
    </SettingGroup>
  );
}

/** "Agents can report Kvistcode problems", in Settings → About → Diagnostics. */
export function ProblemReportsRow({ settings }: { settings: Settings }) {
  return (
    <SettingRow
      title="Agents can report Kvistcode problems"
      description={
        <>
          Lets you ask any agent to file a problem with Kvistcode as a public GitHub issue, after you read it.
          <LearnMore>
            The agent asks before reading Kvistcode&rsquo;s logs, leaves out anything private (keys, names, paths,
            your projects and code) and shows you every word first. Nothing is posted unless you say yes, and you
            can submit it yourself instead. Kvistcode never sends anything on its own.{" "}
            <button
              type="button"
              className="text-accent underline-offset-2 hover:underline"
              onClick={() => void openExternal(PROBLEM_REPORTS_DOC)}
            >
              How it works
            </button>
          </LearnMore>
        </>
      }
      htmlFor="agent-problem-reports"
    >
      <Switch
        id="agent-problem-reports"
        checked={settings.agentProblemReports ?? false}
        onCheckedChange={(v) =>
          void saveSettingsPatch({ agentProblemReports: v }, (message) =>
            toast.error("Couldn't save settings", { description: message }),
          )
        }
      />
    </SettingRow>
  );
}
