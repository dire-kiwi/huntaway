import type { HostProject as Project } from "@huntaway/client"
import type { ProjectPatch } from "@huntaway/contracts"
import { Exit } from "effect"
import { Bot, GitBranch, GitPullRequest, Loader2, MessageSquareText, Puzzle, ScanSearch, SlidersHorizontal, SquareTerminal, Workflow, Zap } from "lucide-react"
import { useMemo, useState, type ReactNode } from "react"
import { profileGroupNames } from "../../../projectGroups"
import { useBoard } from "../../../state/board"
import { useMutation } from "../../../state/mutation"
import { navigate } from "../../../state/route"
import { Button, ConfirmModal } from "../../ui"
import { toJson } from "../../ui/json"
import { ProjectAgentTools } from "../AgentTools"
import { ArchiveProjectModal } from "../ArchivedProjects"
import { ProjectAutomations } from "../Automations"
import { GuideLink } from "../GuideLink"
import { PanelHeading, rejectExit, SettingsShell } from "../parts"
import { ProjectWorkflows } from "../Workflows"
import { AgentsTab, GeneralTab, PromptsTab, PullRequestsTab, ReviewTab, StatusScriptsTab, WorktreesTab } from "./tabs"

export type ProjectForm = { -readonly [K in keyof Project]: Project[K] }
export type SetField = <K extends keyof Project>(k: K, v: Project[K]) => void

type ProjectTab = "general" | "agents" | "tools" | "worktrees" | "prompts" | "review" | "pull-requests" | "workflows" | "automations" | "scripts"

interface TabDef {
  id: ProjectTab
  label: string
  icon: ReactNode
  description: string
  help?: ReactNode
  fields: (keyof Project)[]
}

const GENERAL: TabDef = {
  id: "general",
  label: "General",
  icon: <SlidersHorizontal size={14} />,
  description: "The project's name, key and folder.",
  fields: ["name", "key", "repo_path", "group_name"],
}

const TAB_GROUPS: ReadonlyArray<ReadonlyArray<TabDef>> = [
  [GENERAL],
  [
    {
      id: "agents",
      label: "Agents",
      icon: <Bot size={14} />,
      description: "How the project's agents run. What's left unset follows the profile or the host.",
      fields: ["model", "output_style", "claude_config_ids", "github_account", "permission_mode", "unlimited_agent_messages"],
    },
    {
      id: "tools",
      label: "Skills and MCP",
      icon: <Puzzle size={14} />,
      description: "The skills and MCP servers the project's agents get. Saved as you change them.",
      fields: [],
    },
  ],
  [
    {
      id: "worktrees",
      label: "Worktrees",
      icon: <GitBranch size={14} />,
      description: "Where tasks do their work, and how a task's worktree is set up and removed.",
      fields: ["base_branch", "use_worktrees", "worktrees_root", "copy_files", "link_folders", "setup_script", "teardown_script"],
    },
    {
      id: "prompts",
      label: "Prompts",
      icon: <MessageSquareText size={14} />,
      description: "What the board tells agents as a task moves across it.",
      help: "Each is the host's default until the project has its own. Agents can change them too, when you ask them.",
      fields: ["start_prompt", "review_prompt", "merge_prompt"],
    },
    {
      id: "review",
      label: "Review",
      icon: <ScanSearch size={14} />,
      description: "Agents that review and summarise each task's changes.",
      fields: ["auto_review", "review_rounds", "reviewers", "auto_summary", "summarizers"],
    },
    {
      id: "pull-requests",
      label: "Pull requests",
      icon: <GitPullRequest size={14} />,
      description: "Each task's pull request, and when it's merged.",
      fields: ["pull_requests", "watch_pull_requests", "pr_preview_url", "require_pr_approval", "merge_approval", "done_when_merged"],
    },
  ],
  [
    {
      id: "workflows",
      label: "Workflows",
      icon: <Workflow size={14} />,
      description: "A task's way across the board, drawn as steps. Saved as you change them.",
      help: (
        <>
          <span className="block">
            Each <i>column</i> step is a column: a task entering it has its agent sent the column&apos;s prompt, and once that work is done the steps after it
            run (checks, agents that review or report in tabs of the task, pull requests, messages to the task&apos;s agent, and the next column).
          </span>
          <span className="block">
            <i>Board&apos;s default</i> is what the board does without workflows, as one to change. <GuideLink page="workflows">Workflows</GuideLink> in the
            guide explains each step.
          </span>
        </>
      ),
      fields: [],
    },
    {
      id: "automations",
      label: "Automations",
      icon: <Zap size={14} />,
      description: "Create a task, or message one, on a schedule or from a webhook. Saved as you change them.",
      fields: [],
    },
    {
      id: "scripts",
      label: "Status scripts",
      icon: <SquareTerminal size={14} />,
      description: "Run with bash when a task moves to another column.",
      help: (
        <>
          <span className="block">
            They run in the task&apos;s worktree (or the repository without one), e.g. to send a notification or clean up a finished build. Output shows in the
            task&apos;s thread.
          </span>
          <span className="block">
            Variables: <code>$IA_OLD_STATUS</code>, <code>$IA_NEW_STATUS</code> (e.g. in_review), <code>$IA_TASK_KEY</code>, <code>$IA_TASK_TITLE</code>,{" "}
            <code>$IA_RESOLUTION</code>, <code>$IA_PR_URL</code> and the setup script&apos;s.
          </span>
        </>
      ),
      fields: ["status_script", "status_scripts"],
    },
  ],
]

const PROJECT_TABS: ReadonlyArray<TabDef> = TAB_GROUPS.flat()
const sameValue = (a: unknown, b: unknown): boolean => toJson(a === "" ? null : (a ?? null)) === toJson(b === "" ? null : (b ?? null))

export function ProjectSettings({ projectId, tab }: { projectId: string; tab?: string | undefined }) {
  const project = useBoard((s) => s.projects.find((p) => p.id === projectId))
  const [edits, setEdits] = useState<Partial<ProjectForm>>({})
  const [saved, setSaved] = useState(false)
  const [{ busy: saving, error: saveError }, update] = useMutation("projects.update")
  const [discarded, setDiscarded] = useState(false)
  const err = discarded ? null : saveError
  const [, remove] = useMutation("projects.delete")
  const [confirm, setConfirm] = useState(false)
  const [archiving, setArchiving] = useState(false)
  const [moveRepo, setMoveRepo] = useState(false)
  const hostMode = useBoard((s) => (project ? s.hostSettings[project.host_id]?.default_permission_mode : null)) ?? "default"
  const profile = useBoard((s) => (project ? s.profiles.find((p) => p.host_id === project.host_id && p.id === project.profile_id) : undefined))
  const allProjects = useBoard((s) => s.projects)
  const groups = useMemo(() => (project ? profileGroupNames(allProjects, project) : []), [allProjects, project])
  if (!project) return <div className="p-8 text-muted">Project not found.</div>
  const form: ProjectForm = Object.assign({}, project, edits)
  const current = PROJECT_TABS.find((t) => t.id === tab) ?? GENERAL
  const set: SetField = (k, v) => {
    setEdits((e) => ({ ...e, [k]: v }))
    setSaved(false)
  }
  const repoChanged = "repo_path" in edits && edits.repo_path?.trim() !== project.repo_path
  const changed = (k: keyof Project): boolean => k in edits && !sameValue(edits[k], project[k])
  const unsaved = PROJECT_TABS.filter((t) => t.fields.some(changed))
  const save = (): void => {
    setDiscarded(false)
    const { host_id: _host, ...fields } = edits
    const patch: { -readonly [K in keyof ProjectPatch]: ProjectPatch[K] } = Object.assign({}, fields)
    if (repoChanged && moveRepo) patch.move_repo = true
    for (const k of ["base_branch", "model", "github_account"] as const) if (k in patch) patch[k] = patch[k] || null
    for (const k of ["output_style", "group_name", "pr_preview_url"] as const) if (k in patch) patch[k] = patch[k]?.trim() || null
    if ("claude_config_ids" in patch) patch.claude_config_ids = patch.claude_config_ids?.length ? patch.claude_config_ids : null
    void update(project.host_id, { id: project.id, patch }).then((exit) => {
      if (!Exit.isSuccess(exit)) return
      setEdits((e) => Object.fromEntries(Object.entries(e).filter(([k, v]) => v !== Reflect.get(edits, k))))
      setMoveRepo(false)
      setSaved(true)
    })
  }
  const discard = (): void => {
    setEdits({})
    setMoveRepo(false)
    setDiscarded(true)
    setSaved(false)
  }
  const navGroups = TAB_GROUPS.map((g) => g.map((t) => ({ ...t, badge: unsaved.includes(t) })))
  const footer =
    current.fields.length > 0 || unsaved.length > 0 ? (
      <footer className="shrink-0 border-t border-line">
        <div className="mx-auto flex max-w-4xl items-center gap-3 px-6 py-3 narrow:px-4 md:pl-64">
          <Button variant="primary" disabled={saving || !unsaved.length} onClick={save}>
            {saving && <Loader2 size={13} className="animate-spin" />} Save changes
          </Button>
          {unsaved.length > 0 && (
            <Button variant="ghost" disabled={saving} onClick={discard}>
              Discard
            </Button>
          )}
          {err ? (
            <span className="min-w-0 text-xs text-red-400">{err}</span>
          ) : unsaved.length > 0 ? (
            <span className="min-w-0 truncate text-[12px] text-faint">Unsaved changes in {unsaved.map((t) => t.label).join(", ")}</span>
          ) : (
            saved && <span className="text-[12px] text-emerald-400">Saved</span>
          )}
        </div>
      </footer>
    ) : null

  return (
    <>
      <SettingsShell
        header={
          <>
            <button className="no-drag text-[12.5px] text-muted hover:text-fg" onClick={() => navigate({ name: "board", projectId })}>
              {project.name}
            </button>
            <span className="text-faint">/</span>
            <h1 className="text-[14px] font-semibold">Settings</h1>
          </>
        }
        navLabel="Project settings"
        tabPrefix="project"
        groups={navGroups}
        currentId={current.id}
        onSelect={(id) => navigate({ name: "projectSettings", projectId, tab: id }, true)}
        panelClassName="space-y-6"
        footer={footer}
      >
        <PanelHeading key={current.id} title={current.label} description={current.description} help={current.help} />
        {current.id === "general" && (
          <GeneralTab
            project={project}
            form={form}
            groups={groups}
            repoChanged={repoChanged}
            moveRepo={moveRepo}
            setMoveRepo={setMoveRepo}
            onArchive={() => setArchiving(true)}
            onDelete={() => setConfirm(true)}
            set={set}
          />
        )}
        {current.id === "agents" && <AgentsTab form={form} profile={profile} hostMode={hostMode} set={set} />}
        {current.id === "worktrees" && <WorktreesTab project={project} form={form} set={set} />}
        {current.id === "review" && <ReviewTab form={form} profile={profile} set={set} />}
        {current.id === "pull-requests" && <PullRequestsTab form={form} profile={profile} set={set} />}
        {current.id === "prompts" && <PromptsTab project={project} form={form} set={set} />}
        {current.id === "scripts" && <StatusScriptsTab form={form} set={set} />}
        {current.id === "tools" && <ProjectAgentTools project={project} />}
        {current.id === "automations" && <ProjectAutomations project={project} />}
        {current.id === "workflows" && <ProjectWorkflows project={project} />}
      </SettingsShell>
      {archiving && <ArchiveProjectModal project={project} onClose={() => setArchiving(false)} />}
      {confirm && (
        <ConfirmModal
          title="Delete project"
          body="This deletes the project, its tasks and their threads, and removes their worktrees. Task branches stay in the repository."
          action="Delete project"
          danger
          width="max-w-lg"
          onConfirm={() =>
            remove(project.host_id, { id: project.id })
              .then((exit) => rejectExit(exit, "Not deleted."))
              .then(() => {
                navigate({ name: "home" }, true)
              })
          }
          onClose={() => setConfirm(false)}
        />
      )}
    </>
  )
}
