import { Context, Effect, Layer, Option } from "effect"
import { DocumentLabel, isOnBoard, TaskId, threadKindOf } from "@huntaway/contracts"
import type { Agent, PermissionMode, ProjectId, Task, ThreadKind, ThreadKindFields } from "@huntaway/contracts"
import { Git } from "../git/Git.ts"
import { taskBase } from "../git/worktree/stacks.ts"
import { GithubRemote } from "../github/GithubRemote.ts"
import { DataDir } from "../platform/DataDir.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { AgentConfigs } from "../profiles/AgentConfigs.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { Projects } from "../projects/Projects.ts"
import type { AssistantProject } from "../prompts/assistant.ts"
import type { StackLevel } from "../prompts/codeTask.ts"
import type { DocumentFile } from "../prompts/documentGuide.ts"
import type { LostWork } from "../prompts/lostBackground.ts"
import { penBrief } from "../prompts/penBrief.ts"
import { planCommand } from "../prompts/planCommand.ts"
import type { SetBrief } from "../prompts/setNote.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { isMerged } from "../tasks/checks.ts"
import { stackOf } from "../tasks/lanes.ts"
import { PenRepo } from "../tasks/PenRepo.ts"
import { StackThreads, stackThreadOf } from "../tasks/StackThreads.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { Tasks } from "../tasks/Tasks.ts"
import { expandHome } from "./adapterSupport.ts"
import { AgentTools } from "./AgentTools.ts"
import { DOCS_SERVER, GH_SERVER, usesServer } from "./claude/access.ts"
import type { PromptContext, PromptProject, PromptTask } from "./prompts/context.ts"
import { mentionKeys, mentionsNote } from "./prompts/mentions.ts"
import type { MentionTask } from "./prompts/mentions.ts"
import { stackBriefOf, stackLevelOf } from "./prompts/stack.ts"
import { mentionsScanned, planRest, runPrompt } from "./prompts/start.ts"
import { systemPrompt } from "./prompts/system.ts"
import { WorkflowFacts } from "./WorkflowFacts.ts"

export interface RunTold {
  readonly codex: boolean
  readonly acp?: boolean | undefined
  readonly permission_mode: PermissionMode
  readonly tmp?: string | null | undefined
  readonly desktopHost?: string | null | undefined
  readonly spacesHost?: string | null | undefined
  readonly browserTools?: boolean | undefined
  readonly docsServer?: boolean | undefined
  readonly memory?: string | undefined
  readonly granted?: ReadonlyArray<TaskId> | undefined
}

export interface PreviewOptions {
  readonly type?: "task" | "scratch" | undefined
  readonly labels?: ReadonlyArray<DocumentLabel> | undefined
  readonly worktree?: boolean | undefined
  readonly runtime?: Agent | undefined
  readonly permission_mode?: PermissionMode | undefined
}

export interface PromptPreview {
  readonly text: string
  readonly runtime: Agent
  readonly permission_mode: PermissionMode
}

const documentFile: { readonly [L in DocumentLabel]: string } = { plan: "plan.html", artifact: "artifact.html", diagram: "diagram.mmd" }
const documentsOf = (folder: string, task: Pick<Task, "kind" | "labels">): ReadonlyArray<DocumentFile> =>
  task.kind !== "task" ? [] : DocumentLabel.literals.filter((l) => task.labels.includes(l)).map((l): DocumentFile => [l, `${folder}/${documentFile[l]}`])

type ContextTask = PromptTask & ThreadKindFields & Pick<Task, "profile_id"> & { readonly assistant_project_id?: Task["assistant_project_id"] }

const set = (s: string | null | undefined) => {
  const t = s?.trim()
  return t === undefined || t === "" ? null : t
}

const OFF = {
  github: null,
  ghTools: false,
  boardPr: false,
  workflowStart: null,
  docsTools: false,
  desktopHost: null,
  spacesHost: null,
  browserTools: false,
  a2ui: false,
  tmp: null,
  memory: "",
} as const

export class Prompts extends Context.Service<Prompts>()("huntaway-server/agents/Prompts", {
  make: Effect.gen(function* () {
    const tasks = yield* Tasks
    const taskRepo = yield* TaskRepo
    const projects = yield* Projects
    const projectRepo = yield* ProjectRepo
    const profiles = yield* Profiles
    const configs = yield* AgentConfigs
    const settings = yield* HostSettings
    const penRepo = yield* PenRepo
    const dataDir = yield* DataDir
    const remote = yield* GithubRemote
    const config = yield* ServerConfig
    const agentTools = yield* AgentTools
    const workflowFacts = yield* WorkflowFacts
    const stackThreads = yield* StackThreads
    const git = yield* Git

    const githubOf = (task: ContextTask, project: PromptProject | null) =>
      task.kind === "task" && project !== null && task.branch !== null
        ? remote.github(expandHome(project.repo_path, config.home), task.base_branch ?? set(project.base_branch))
        : Effect.succeed(null)

    const projectOf = (id: ProjectId | null) => (id === null ? Effect.succeed(null) : projectRepo.get(id).pipe(Effect.map(Option.getOrNull)))

    const penOf = Effect.fnUntraced(function* (task: ContextTask, kind: Extract<ThreadKind, { readonly _tag: "Pen" }>) {
      const pen = (yield* penRepo.list(task.profile_id)).find((p) => p.id === kind.pen || p.thread_id === task.id)
      if (pen === undefined) return penBrief(null)
      const names = new Map((yield* projectRepo.list(pen.profile_id)).map((p) => [p.id, p.name]))
      const inPen = (yield* taskRepo.list({ _tag: "ByProfile", profile_id: pen.profile_id })).filter((t) => t.pen_id === pen.id)
      return penBrief({
        name: pen.name,
        id: pen.id,
        active: pen.active,
        tasks: inPen.map((t) => ({
          key: t.key,
          status: t.status,
          running: t.running,
          project: t.project_id !== null ? (names.get(t.project_id) ?? "another project") : "no project",
          title: t.title,
        })),
      })
    })

    const stackRows = (task: Pick<Task, "project_id" | "profile_id">) =>
      task.project_id === null
        ? Effect.succeed([])
        : Effect.map(taskRepo.projectTasks(task.project_id), (all) => all.filter((t) => t.kind === "task" && t.profile_id === task.profile_id))

    const stackBriefFor = Effect.fnUntraced(function* (task: ContextTask) {
      const parent = task.parent_id === null ? null : yield* taskRepo.get(task.parent_id)
      return stackBriefOf(yield* stackRows(task), parent)
    })

    const stackLevelFor = Effect.fnUntraced(function* (task: Task) {
      if (task.kind !== "task" || task.project_id === null) return null
      const rows = yield* stackRows(task)
      const st = stackOf(rows, task)
      if (st === null) return null
      const thread = stackThreadOf(rows, st.levels) ?? (yield* stackThreads.thread(task.id).pipe(Effect.orElseSucceed(() => null)))
      return thread === null ? null : stackLevelOf(rows, task, thread.key)
    })

    const setFor = Effect.fnUntraced(function* (task: Task, run: RunTold) {
      if (task.kind !== "task" || (typeof task.set_branch !== "string" && (task.lead_id ?? null) === null)) return null
      const rows = yield* taskRepo.inSet(task.lead_id ?? task.id)
      if (rows.length < 2) return null
      const granted = new Set(run.granted ?? [])
      const brief: SetBrief = {
        noDirs: run.acp === true,
        members: yield* Effect.forEach(
          rows,
          (t) =>
            Effect.map(projectOf(t.project_id), (p) => ({
              key: t.key,
              title: t.title,
              project: p?.name ?? "no project",
              repository: p?.repo_path ?? "none",
              worktree: t.worktree_state === "ready" ? t.worktree_path : null,
              branch: t.branch ?? (typeof t.set_branch === "string" && t.set_branch !== "" ? t.set_branch : null),
              base: t.base_branch ?? set(p?.base_branch),
              status: t.status,
              closed: t.status === "done" && !isMerged(t),
              lead: (t.lead_id ?? null) === null,
              self: t.id === task.id,
              granted: granted.has(t.id),
            })),
          { concurrency: 1 },
        ),
      }
      return brief
    })

    const assistantProjectOf = Effect.fnUntraced(function* (id: ProjectId) {
      const project = yield* projectOf(id)
      if (project === null) return null
      const open = (yield* taskRepo.projectTasks(id))
        .filter((t) => t.status !== "done" && isOnBoard(threadKindOf(t)))
        .map((t) => ({ key: t.key, title: t.title, status: t.status.replaceAll("_", " ") }))
      const told: AssistantProject = { name: project.name, key: project.key, repo_path: project.repo_path, base_branch: project.base_branch, open }
      return told
    })

    const contextOf = Effect.fnUntraced(function* (task: ContextTask, kind: ThreadKind, run: RunTold, stackLevel: StackLevel | null = null) {
      const project = yield* projectOf(task.project_id)
      const profile = yield* profiles.get(task.profile_id).pipe(Effect.orDie)
      const parent = task.kind === "review" && task.parent_id !== null ? yield* taskRepo.get(task.parent_id) : null
      const target = task.merges_into !== null ? yield* taskRepo.get(task.merges_into) : null
      const group =
        task.kind === "task" && project === null && task.group_name !== null
          ? (yield* projectRepo.list(task.profile_id)).filter((p) => p.group_name === task.group_name && p.archived_at === null)
          : []
      const tools = yield* agentTools.preview(task)
      const forProject = kind._tag === "Assistant" ? (task.assistant_project_id ?? null) : null
      const context: PromptContext = {
        ...OFF,
        tmp: run.tmp ?? null,
        desktopHost: run.desktopHost ?? null,
        spacesHost: run.spacesHost ?? null,
        browserTools: run.browserTools ?? false,
        a2ui: (yield* settings.get).experiments?.includes("a2ui") === true,
        memory: run.memory ?? "",
        task,
        project,
        parent:
          parent === null
            ? null
            : {
                number: parent.number,
                title: parent.title,
                worktree_path: parent.worktree_path,
                branch: parent.branch,
                worktree_ready: parent.worktree_state === "ready",
              },
        group,
        docs: documentsOf(dataDir.documents(task.id), task),
        target: target !== null && target.status !== "done" ? target : null,
        codex: run.codex,
        acp: run.acp === true,
        plan: run.permission_mode === "plan",
        profile,
        profiles: yield* profiles.list,
        githubAccount: set(project?.github_account) ?? set(profile.github_account),
        pen: kind._tag === "Pen" ? yield* penOf(task, kind) : "",
        stackBrief: kind._tag === "Stack" ? yield* stackBriefFor(task) : "",
        stackLevel,
        builder: kind._tag === "Learning" && !run.codex ? yield* taskRepo.learningBuildModel(task.id) : null,
        learningProjects: kind._tag === "Learning" ? yield* taskRepo.learningProjects(task.id) : [],
        assistantProject: forProject === null ? null : yield* assistantProjectOf(forProject),
        github: yield* githubOf(task, project),
        ghTools: usesServer(tools, GH_SERVER, true),
        docsTools: usesServer(tools, DOCS_SERVER, run.docsServer === true),
        boardPr: yield* workflowFacts.boardOpensPr(task),
      }
      return context
    })

    const asTold = Effect.fnUntraced(function* (task: Task) {
      if ((task.start_from?.type !== "task" && task.merges_into === null) || task.branch === null) return task
      const project = yield* projectOf(task.project_id)
      const base = yield* taskBase((id) => taskRepo.get(id), task, project)
      const below = task.start_from?.type === "task" ? yield* taskRepo.get(task.start_from.task_id) : null
      return base !== task.base_branch || (below !== null && isMerged(below)) ? Object.assign({}, task, { base_branch: base, start_from: null }) : task
    })

    const system = Effect.fn("Prompts.system")(function* (id: TaskId, run: RunTold) {
      const now = yield* tasks.get(id)
      const task = yield* asTold(now)
      const kind = threadKindOf(task)
      const stackLevel = kind._tag === "Code" ? yield* stackLevelFor(now) : null
      const context = yield* contextOf(task, kind, run, stackLevel)
      return systemPrompt(kind, kind._tag === "Code" ? { ...context, set: yield* setFor(now, run) } : context)
    })

    const mentionBoard = Effect.fnUntraced(function* (text: string) {
      const keys = mentionKeys(text)
      if (keys.length === 0) return { profiles: [], projects: [], tasks: [] }
      const all = yield* profiles.list
      const allProjects = (yield* Effect.forEach(all, (p) => projectRepo.list(p.id), { concurrency: 1 })).flat()
      const found: Array<MentionTask> = []
      for (const key of keys) {
        if (key.number === null) continue
        for (const p of allProjects.filter((x) => x.key === key.key)) {
          const t = yield* taskRepo.byNumber(p.id, key.number)
          if (t !== null) found.push(t)
        }
        if (key.key !== "S") continue
        for (const p of all) {
          const t = yield* taskRepo.projectlessByNumber(p.id, "scratch", key.number)
          if (t !== null) found.push(t)
        }
      }
      return { profiles: all, projects: allProjects, tasks: found }
    })

    const start = Effect.fn("Prompts.start")(function* (id: TaskId, text: string, lost: ReadonlyArray<LostWork> = []) {
      const task = yield* tasks.get(id)
      const kind = threadKindOf(task)
      const project = yield* projectOf(task.project_id)
      const c = {
        ...OFF,
        task,
        project,
        docs: documentsOf(dataDir.documents(task.id), task),
        workflowStart: yield* workflowFacts.startInstructions(task, project),
      }
      const board = task.kind === "task" ? yield* mentionBoard(mentionsScanned(c, text)) : { profiles: [], projects: [], tasks: [] }
      return runPrompt(kind, c, { text, lost, mentions: (scanned) => mentionsNote(task, scanned, board) })
    })

    const steer = Effect.fn("Prompts.steer")(function* (id: TaskId, text: string) {
      const task = yield* tasks.get(id)
      const planFile = documentsOf(dataDir.documents(task.id), task).find(([label]) => label === "plan")
      const plan = task.kind === "task" ? planRest(text) : null
      const sent = plan !== null && planFile !== undefined ? planCommand(planFile[1], plan, false) : text
      if (task.kind !== "task") return sent
      const note = mentionsNote(task, text, yield* mentionBoard(text))
      return note === "" ? sent : sent.trimEnd() + note
    })

    const runtimeOf = Effect.fnUntraced(function* (
      project: PromptProject & { readonly claude_config_ids: ReadonlyArray<string> | null },
      ids: ReadonlyArray<string>,
    ) {
      const own = project.claude_config_ids !== null && project.claude_config_ids.length > 0 ? project.claude_config_ids : ids
      const known = yield* configs.list
      return own.flatMap((id) => known.filter((c) => c.id === id))[0]?.agent ?? "claude"
    })

    const preview = Effect.fn("Prompts.preview")(function* (id: ProjectId, o: PreviewOptions) {
      const project = yield* projects.get(id)
      const profile = yield* profiles.get(project.profile_id).pipe(Effect.orDie)
      const scratchTask = o.type === "scratch"
      const number = yield* projectRepo.nextNumber(project.id)
      const useWorktree = (scratchTask ? false : (o.worktree ?? project.use_worktrees)) && project.is_git
      const name = `${number}-task-title`
      const baseBranch = useWorktree ? (set(project.base_branch) ?? (yield* git.currentBranch(project.repo_path))) : null
      const task: ContextTask = {
        id: TaskId.make("<task id>"),
        profile_id: profile.id,
        project_id: project.id,
        kind: "task",
        parent_id: null,
        task_type: scratchTask ? "scratch" : null,
        labels: DocumentLabel.literals.filter((l) => o.labels?.includes(l) === true),
        group_name: null,
        pen_id: null,
        work_dir: null,
        number,
        title: "Task title",
        description: "",
        external_links: [],
        session_id: null,
        use_worktree: useWorktree,
        worktree_path: useWorktree ? `${project.worktrees_root}/${name}` : null,
        branch: useWorktree ? `ia/${project.key.toLowerCase()}-${name}` : null,
        base_branch: baseBranch,
        start_from: null,
        merges_into: null,
        github_stack: null,
      }
      const runtime = o.runtime ?? (yield* runtimeOf(project, profile.claude_config_ids))
      const permission_mode = o.permission_mode ?? project.permission_mode ?? (yield* settings.get).default_permission_mode ?? "default"
      const kind = threadKindOf(task)
      const context = yield* contextOf(task, kind, { codex: runtime !== "claude", acp: runtime === "acp", permission_mode })
      return { text: systemPrompt(kind, context), runtime, permission_mode } satisfies PromptPreview
    })

    return { system, start, steer, preview }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
