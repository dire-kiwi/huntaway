import { Context, Effect, Hash } from "effect"
import { Atom, type AtomRegistry, Reactivity } from "effect/reactivity"
import { TaskId } from "@huntaway/contracts"
import type { HostBoard } from "./board/hostBoard.ts"
import { isAssistant } from "./logic.ts"
import type { Methods } from "./rpc.ts"

type GroupOf<M extends string> = M extends `${infer G}.${string}` ? G : never

const invalidates: { readonly [M in keyof Methods]?: ReadonlyArray<GroupOf<keyof Methods>> } = {
  "checkpoints.rewind": ["git"],
  "checkpoints.cancelRewind": ["git"],
  "projects.removeMergedWorktrees": ["analytics"],
  "tasks.pickFanout": ["git"],
  "host.updateSettings": ["admin", "settingsSync"],
  "spaces.signIn": ["signIns"],
}

type BoardTrigger<M extends keyof Methods> = (board: HostBoard, payload: Methods[M]["payload"]) => string | number

const taskState = (board: HostBoard, id: string): string => {
  const t = board.tasks.get(TaskId.make(id))
  return t ? `${t.running}:${t.worktree_state}` : ""
}

const taskBranch = (board: HostBoard, id: string): string => {
  const t = board.tasks.get(TaskId.make(id))
  return t ? `${t.running}:${t.worktree_state}:${t.status}:${t.branch ?? ""}` : ""
}

const fanoutState = (board: HostBoard, id: string): string => {
  const fanout = board.tasks.get(TaskId.make(id))?.fanout_id
  if (!fanout) return ""
  return [...board.tasks.values()]
    .filter((t) => t.fanout_id === fanout)
    .map((t) => `${t.id}:${t.status}:${t.running}:${t.worktree_state}`)
    .join(",")
}

const assistantRunning = (board: HostBoard, profile: string, project?: string): string => {
  for (const t of board.tasks.values())
    if (t.profile_id === profile && isAssistant(t) && (t.assistant_project_id ?? undefined) === project) return String(t.running)
  return ""
}

export const triggers: { readonly [M in keyof Methods]?: BoardTrigger<M> } = {
  "git.status": (board, p) => taskState(board, p.id),
  "git.taskDiff": (board, p) => taskBranch(board, p.id),
  "git.mergeWork": (board, p) => taskBranch(board, p.id),
  "git.diff": (board, p) => taskState(board, p.id),
  "git.files": (board, p) => taskState(board, p.id),
  "git.readFile": (board, p) => taskState(board, p.id),
  "git.symbol": (board, p) => taskState(board, p.id),
  "plugins.page": (board, p) => board.plugins.get(p.plugin)?.reload ?? 0,
  "tasks.skills": (board, p) => board.tasks.get(p.id)?.claude_config_id ?? "",
  "tasks.fanout": (board, p) => fanoutState(board, p.id),
  "tasks.document": (board, p) => board.tasks.get(p.id)?.document_at ?? "",
  "projects.systemPrompt": (board, p) => {
    const project = board.projects.find((x) => x.id === p.id)
    return `${project ? Hash.hash(project) : ""}:${board.settings.default_permission_mode ?? ""}`
  },
  "admin.status": (board) => board.boot,
  "agentTools.get": (board) => board.agentTools,
  "settingsSync.get": (board) => Hash.hash(board.settings),
  "approvalRules.get": (board, p) => board.approvalRules.get(`rules ${p.profile_id}`) ?? 0,
  "approvalRules.log": (board, p) => board.approvalRules.get(`log ${p.profile_id}`) ?? 0,
  "assistant.memory": (board, p) => assistantRunning(board, p.profile_id, p.project_id),
  "assistant.memoryFile": (board, p) => assistantRunning(board, p.profile_id, p.project_id),
  "assistant.memoryHistory": (board, p) => assistantRunning(board, p.profile_id, p.project_id),
  "learning.subjects": (board, p) => board.learning.get(p.project_id ?? p.profile_id ?? "") ?? 0,
  "learning.subject": (board, p) => board.learning.get(p.id) ?? 0,
  "learning.guide": (board, p) => board.learning.get(p.id) ?? 0,
  "images.list": (board, p) => board.images.get(p.project_id) ?? 0,
  "images.ofTask": (board, p) => {
    const project = board.tasks.get(p.task_id)?.project_id
    return project ? (board.images.get(project) ?? 0) : 0
  },
  "automations.list": (board, p) => board.automations.get(p.project_id ?? p.profile_id ?? "") ?? 0,
  "automations.runs": (board, p) => board.automations.get(p.id) ?? 0,
  "workflows.list": (board, p) => `${board.boot}:${board.workflows.get(p.project_id) ?? 0}`,
  "workflows.runsOfTask": (board, p) => {
    const project = board.tasks.get(p.task_id)?.project_id ?? null
    return `${board.boot}:${board.workflowRuns.get(p.task_id) ?? 0}:${project === null ? 0 : (board.workflows.get(project) ?? 0)}`
  },
  "checkpoints.turns": (board, p) => {
    const t = board.tasks.get(p.task_id)
    return `${board.checkpoints.get(p.task_id) ?? 0}:${t?.running === true}:${t?.worktree_state ?? ""}:${t?.session_id ?? ""}`
  },
}

export const groupKey = (host: string, group: string): string => `${host}\u0000${group}`

const reactivityRuntime = Atom.runtime(Reactivity.layer)

export const invalidateGroups = (host: string, groups: ReadonlyArray<string>): Effect.Effect<void, never, AtomRegistry.AtomRegistry> =>
  Effect.flatMap(Atom.getResult(reactivityRuntime), (context) =>
    Effect.sync(() => Context.get(context, Reactivity.Reactivity).invalidateUnsafe(groups.map((g) => groupKey(host, g)))),
  ).pipe(Effect.ignore)

export const groupsInvalidatedBy = (method: keyof Methods): ReadonlyArray<string> => [method.slice(0, method.indexOf(".")), ...(invalidates[method] ?? [])]
