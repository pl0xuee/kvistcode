import { FileText, FolderOpen, GitBranch, Plug, Puzzle, Shield, ShieldCheck, Workflow } from "lucide-react";
import { useMemo } from "react";
import { McpSection } from "@/components/settings/McpSection";
import { ProjectSandbox } from "@/components/settings/ProjectSandbox";
import { ProjectAutoReview } from "@/components/settings/ProjectAutoReview";
import { ProjectRules } from "@/components/settings/ProjectSettingsSection";
import { ProjectWorktrees } from "@/components/settings/ProjectWorktrees";
import { SectionHeader } from "@/components/settings/SettingRow";
import { Segmented } from "@/components/ui/segmented";
import { Select } from "@/components/ui/select";
import { Button } from "@/components/ui/button";
import { attempt } from "@/lib/actions";
import { api } from "@/lib/api";
import { projectChoices } from "@/lib/projectConfig";
import { scopeServers, type ToolkitTab } from "@/lib/toolkit";
import type { McpServer } from "@/lib/types";
import { basename, prettyPath } from "@/lib/utils";
import { useApp } from "@/store/app";
import { draftKey, useProjectSettings } from "@/store/projectSettings";
import { TOOLS_TABS, useToolkit } from "@/store/toolkit";
import { InstructionsPanel } from "./InstructionsPanel";
import { SkillsPanel } from "./SkillsPanel";

/** Projects to pick from: where agents run and recent ones, plus one opened from elsewhere (an agent's menu). */
function useProjectOptions(chosen: string | null): string[] {
  const agents = useApp((s) => s.agents);
  const recent = useApp((s) => s.settings?.recentProjects);
  const choices = useMemo(
    () =>
      projectChoices(
        Object.values(agents).map((a) => a.projectPath),
        recent ?? [],
      ),
    [agents, recent],
  );
  return chosen && !choices.includes(chosen) ? [chosen, ...choices] : choices;
}

/** Settings → Tools & MCP: MCP servers and skills, for every project first, then for one. */
export function ToolsAndMcp({ servers }: { servers: McpServer[] }) {
  const stored = useToolkit((s) => s.tab);
  const setTab = useToolkit((s) => s.setTab);
  const scope = useToolkit((s) => s.scope);
  const setScope = useToolkit((s) => s.setScope);
  const options = useProjectOptions(scope);
  const tab = TOOLS_TABS.includes(stored) ? stored : "mcp";
  const scoped = scopeServers(servers, scope);

  return (
    <>
      <SectionHeader title="Tools & MCP" description="MCP servers and skills your agents can use." />

      <div className="mb-4 flex flex-wrap items-center gap-2">
        <div className="min-w-[220px] max-w-[420px] flex-1">
          <Select
            aria-label="Projects"
            value={scope ?? ALL}
            onValueChange={(v) => setScope(v === ALL ? null : v)}
            options={[
              { value: ALL, label: "All projects", description: "What every agent gets" },
              ...options.map((p) => ({ value: p, label: basename(p) || p, description: prettyPath(p) })),
            ]}
          />
        </div>
      </div>

      <Segmented<ToolkitTab>
        aria-label="Tools"
        className="mb-5"
        value={tab}
        onChange={setTab}
        options={[
          {
            value: "mcp",
            label: (
              <>
                <Plug className="h-3.5 w-3.5" /> MCP
                <span className="tabular text-micro text-steel">{scoped.global.length + scoped.project.length}</span>
              </>
            ),
          },
          {
            value: "skills",
            label: (
              <>
                <Puzzle className="h-3.5 w-3.5" /> Skills
              </>
            ),
          },
        ]}
      />

      {tab === "mcp" ? <McpSection servers={servers} project={scope} /> : <SkillsPanel project={scope} />}
    </>
  );
}

/** The Select's value for "All projects" (a project is a folder path, so never this). */
const ALL = "*";

/** Settings → Project rules: instructions, permission rules, hooks, worktrees, sandbox and second opinions, one project at a time. */
export function ToolsHub() {
  const stored = useToolkit((s) => s.tab);
  const setTab = useToolkit((s) => s.setTab);
  const chosen = useProjectSettings((s) => s.project);
  const setProject = useProjectSettings((s) => s.setProject);
  const drafts = useProjectSettings((s) => s.drafts);
  const options = useProjectOptions(chosen);
  const project = chosen && options.includes(chosen) ? chosen : (options[0] ?? null);
  const tab = TOOLS_TABS.includes(stored) ? "instructions" : stored;

  const unsaved = project
    ? ["CLAUDE.md", "AGENTS.md"].some((f) => draftKey(project, f as "CLAUDE.md") in drafts)
    : false;

  return (
    <>
      <SectionHeader
        title="Project rules"
        description="What your agents know and may do in each project. No config files to edit."
      />

      <div className="mb-4 flex flex-wrap items-center gap-2">
        <div className="min-w-[220px] max-w-[420px] flex-1">
          <Select
            aria-label="Project"
            value={project ?? undefined}
            onValueChange={setProject}
            placeholder="No projects yet"
            disabled={options.length === 0}
            options={options.map((p) => ({
              value: p,
              label: basename(p) || p,
              description: prettyPath(p),
            }))}
          />
        </div>
        <span className="min-w-0 flex-1 truncate text-caption text-steel" title={project ?? undefined}>
          {project ? prettyPath(project) : "Start an agent in a folder to see its instructions here."}
        </span>
        {project && (
          <Button
            size="sm"
            variant="ghost"
            onClick={() => void attempt("Couldn't open the folder", () => api.openPath(project))}
          >
            <FolderOpen /> Open folder
          </Button>
        )}
      </div>

      {/* Six tabs don't fit beside a narrow sidebar: they wrap instead of cutting off the last ones. */}
      <Segmented<ToolkitTab>
        aria-label="Project settings"
        className="mb-5 max-w-full flex-wrap"
        value={tab}
        onChange={setTab}
        options={[
          {
            value: "instructions",
            disabled: !project,
            label: (
              <>
                <FileText className="h-3.5 w-3.5" /> Instructions
                {unsaved && (
                  <span className="h-1.5 w-1.5 rounded-full bg-warn" role="img" aria-label="unsaved changes" />
                )}
              </>
            ),
          },
          {
            value: "permissions",
            disabled: !project,
            label: (
              <>
                <Shield className="h-3.5 w-3.5" /> Permissions
              </>
            ),
          },
          {
            value: "automation",
            disabled: !project,
            label: (
              <>
                <Workflow className="h-3.5 w-3.5" /> Hooks
              </>
            ),
          },
          {
            value: "worktrees",
            disabled: !project,
            label: (
              <>
                <GitBranch className="h-3.5 w-3.5" /> Worktrees
              </>
            ),
          },
          {
            value: "sandbox",
            disabled: !project,
            label: (
              <>
                <ShieldCheck className="h-3.5 w-3.5" /> Sandbox
              </>
            ),
          },
          {
            value: "auto_review",
            disabled: !project,
            label: (
              <>
                <ShieldCheck className="h-3.5 w-3.5" /> Second opinion
              </>
            ),
          },
        ]}
      />

      {tab === "instructions" && project ? (
        <InstructionsPanel project={project} />
      ) : tab === "worktrees" && project ? (
        <ProjectWorktrees project={project} />
      ) : tab === "sandbox" && project ? (
        <ProjectSandbox project={project} />
      ) : tab === "auto_review" && project ? (
        <ProjectAutoReview project={project} />
      ) : (tab === "permissions" || tab === "automation") && project ? (
        <ProjectRules project={project} show={tab} />
      ) : null}
    </>
  );
}
