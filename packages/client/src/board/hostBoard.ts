import { applyTaskDelta, expandTask, isCompactSnapshot } from "@huntaway/contracts"
import type {
  AgentConfig,
  Approval,
  BoardEvent,
  BoardMessage,
  BoardSnapshot,
  CompactBoardSnapshot,
  HostId,
  HostSettings,
  Pen,
  Profile,
  Project,
  ProfileId,
  ProjectId,
  Task,
  TaskId,
  Usage,
} from "@huntaway/contracts"

export type OnHost<T> = T & { readonly host_id: HostId }
export type HostTask = OnHost<Task>
export type HostProfile = OnHost<Profile>
export type HostProject = OnHost<Project>
export type HostAgentConfig = OnHost<AgentConfig>
export type HostPen = OnHost<Pen>
export type HostUsage = OnHost<Usage>
export type HostApproval = OnHost<Approval>

export interface RestartState {
  readonly phase: string
  readonly error: string | null
  readonly log: ReadonlyArray<string>
  readonly download?: { readonly bytes: number; readonly total: number | null } | null | undefined
}

export interface PluginEventState {
  readonly last: Extract<BoardEvent, { readonly type: "plugin" }> | null
  readonly reload: number
}

export interface HostBoard {
  readonly host_id: HostId
  readonly boot: string
  readonly seq: number
  readonly profiles: ReadonlyArray<HostProfile>
  readonly configs: ReadonlyArray<HostAgentConfig>
  readonly projects: ReadonlyArray<HostProject>
  readonly archived: ReadonlyArray<HostProject>
  readonly tasks: ReadonlyMap<TaskId, HostTask>
  readonly pens: ReadonlyArray<HostPen>
  readonly settings: HostSettings
  readonly usage: ReadonlyMap<string, HostUsage>
  readonly approvals: ReadonlyArray<HostApproval>
  readonly restart: RestartState | null
  readonly checkpoints: ReadonlyMap<TaskId, number>
  readonly automations: ReadonlyMap<string, number>
  readonly agentTools: number
  readonly approvalRules: ReadonlyMap<string, number>
  readonly workflows: ReadonlyMap<ProjectId, number>
  readonly workflowRuns: ReadonlyMap<TaskId, number>
  readonly plugins: ReadonlyMap<string, PluginEventState>
  readonly learning: ReadonlyMap<string, number>
  readonly images: ReadonlyMap<ProjectId, number>
}

const noSettings: HostSettings = {
  default_model: null,
  default_effort: null,
  default_permission_mode: null,
  scratch_host: null,
  terminal_tools: [],
  public_url: null,
  release_prereleases: false,
  settings_sync: false,
  experiments: [],
}

export const emptyHostBoard = (host_id: HostId): HostBoard => ({
  host_id,
  boot: "",
  seq: 0,
  profiles: [],
  configs: [],
  projects: [],
  archived: [],
  tasks: new Map(),
  pens: [],
  settings: noSettings,
  usage: new Map(),
  approvals: [],
  restart: null,
  checkpoints: new Map(),
  automations: new Map(),
  agentTools: 0,
  approvalRules: new Map(),
  workflows: new Map(),
  workflowRuns: new Map(),
  plugins: new Map(),
  learning: new Map(),
  images: new Map(),
})

export function sameJson(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false
  if (Array.isArray(a)) return Array.isArray(b) && a.length === b.length && a.every((x, i) => sameJson(x, b[i]))
  if (Array.isArray(b)) return false
  const ka = Object.keys(a)
  return ka.length === Object.keys(b).length && ka.every((k) => Object.hasOwn(b, k) && sameJson(Reflect.get(a, k), Reflect.get(b, k)))
}

const keep = <T>(prev: T | undefined, next: T): T => (prev !== undefined && sameJson(prev, next) ? prev : next)
const keepArray = <T>(prev: ReadonlyArray<T>, next: ReadonlyArray<T>): ReadonlyArray<T> =>
  prev.length === next.length && prev.every((x, i) => x === next[i]) ? prev : next
const tag = <T extends object>(host_id: HostId, x: T): OnHost<T> => ({ ...x, host_id })
const setMap = <K, V>(map: ReadonlyMap<K, V>, key: K, value: V): Map<K, V> => new Map(map).set(key, value)

function reuseBy<T extends object>(host_id: HostId, prev: ReadonlyArray<OnHost<T>>, next: ReadonlyArray<T>, key: (x: T) => string): ReadonlyArray<OnHost<T>> {
  const before = new Map(prev.map((x) => [key(x), x]))
  return keepArray(
    prev,
    next.map((x) => keep(before.get(key(x)), tag(host_id, x))),
  )
}

const reuse = <T extends { readonly id: string }>(h: HostId, prev: ReadonlyArray<OnHost<T>>, next: ReadonlyArray<T>) => reuseBy(h, prev, next, (x) => x.id)

function upsert<T extends { readonly id: string }>(list: ReadonlyArray<T>, item: T): ReadonlyArray<T> {
  const i = list.findIndex((x) => x.id === item.id)
  if (i < 0) return [...list, item]
  return list[i] === item ? list : list.map((x, j) => (j === i ? item : x))
}

const without = <T extends { readonly id: string }>(list: ReadonlyArray<T>, id: string): ReadonlyArray<T> =>
  list.some((x) => x.id === id) ? list.filter((x) => x.id !== id) : list

function sameMap<K, V>(a: ReadonlyMap<K, V>, b: ReadonlyMap<K, V>): boolean {
  if (a.size !== b.size) return false
  const bs = [...b]
  return [...a].every(([k, v], i) => bs[i]?.[0] === k && bs[i]?.[1] === v)
}

function replacePens(all: ReadonlyArray<HostPen>, h: HostId, profile: ProfileId, pens: ReadonlyArray<Pen>): ReadonlyArray<HostPen> {
  const theirs = all.filter((p) => p.profile_id === profile)
  const kept = reuse(h, theirs, pens)
  return kept === theirs ? all : [...all.filter((p) => p.profile_id !== profile), ...kept]
}

function fromSnapshot(board: HostBoard, message: BoardSnapshot | CompactBoardSnapshot): HostBoard {
  const h = board.host_id
  const usage = new Map(message.usage.map((u) => [u.config_id, keep(board.usage.get(u.config_id), tag(h, u))]))
  const fullTasks: ReadonlyArray<Task> = isCompactSnapshot(message) ? message.tasks.map(expandTask) : message.tasks
  const tasks = new Map(fullTasks.map((t) => [t.id, keep(board.tasks.get(t.id), tag(h, t))]))
  return {
    ...board,
    seq: message.seq,
    profiles: reuse(h, board.profiles, message.profiles),
    configs: reuse(h, board.configs, message.configs),
    projects: reuse(h, board.projects, message.projects),
    archived: reuse(h, board.archived, message.archived_projects),
    tasks: sameMap(board.tasks, tasks) ? board.tasks : tasks,
    pens: reuse(h, board.pens, message.pens),
    settings: keep(board.settings, message.settings),
    usage: sameMap(board.usage, usage) ? board.usage : usage,
    approvals: reuseBy(h, board.approvals, message.approvals, (a) => a.request_id),
  }
}

export function applyBoardEvent(board: HostBoard, message: BoardMessage): HostBoard {
  if (message.type === "hello")
    return message.host_id === board.host_id && message.boot === board.boot ? board : { ...board, host_id: message.host_id, boot: message.boot }
  if (message.type === "resync") return board
  if (message.type === "snapshot") return fromSnapshot(board, message)
  const h = board.host_id
  if (typeof message.seq !== "number" || message.seq <= board.seq) return board
  const next = { ...board, seq: message.seq }
  switch (message.type) {
    case "task": {
      const task = keep(board.tasks.get(message.task.id), tag(h, message.task))
      return board.tasks.get(task.id) === task ? next : { ...next, tasks: setMap(board.tasks, task.id, task) }
    }
    case "task_patch": {
      const prev = board.tasks.get(message.id)
      if (prev === undefined) return next
      const task = keep(prev, tag(h, applyTaskDelta(prev, message.patch)))
      return prev === task ? next : { ...next, tasks: setMap(board.tasks, task.id, task) }
    }
    case "task_deleted": {
      if (!board.tasks.has(message.id)) return next
      const tasks = new Map(board.tasks)
      tasks.delete(message.id)
      return { ...next, tasks }
    }
    case "project": {
      const prev = [...board.projects, ...board.archived].find((p) => p.id === message.project.id)
      const project = keep(prev, tag(h, message.project))
      return project.archived_at
        ? { ...next, projects: without(board.projects, project.id), archived: upsert(board.archived, project) }
        : { ...next, archived: without(board.archived, project.id), projects: upsert(board.projects, project) }
    }
    case "project_deleted": {
      const theirs = [...board.tasks.values()].some((t) => t.project_id === message.id)
      const tasks = theirs ? new Map([...board.tasks].filter(([, t]) => t.project_id !== message.id)) : board.tasks
      return { ...next, projects: without(board.projects, message.id), archived: without(board.archived, message.id), tasks }
    }
    case "profiles_changed":
      return { ...next, profiles: reuse(h, board.profiles, message.profiles), configs: reuse(h, board.configs, message.configs) }
    case "settings_changed":
      return { ...next, settings: keep(board.settings, message.settings) }
    case "agent_tools_changed":
      return { ...next, agentTools: message.seq }
    case "pens":
      return { ...next, pens: replacePens(board.pens, h, message.profile_id, message.pens) }
    case "usage": {
      const usage = keep(board.usage.get(message.usage.config_id), tag(h, message.usage))
      return board.usage.get(usage.config_id) === usage ? next : { ...next, usage: setMap(board.usage, usage.config_id, usage) }
    }
    case "approval": {
      const others = board.approvals.filter((a) => a.request_id !== message.request_id)
      if (message.approval === null) return others.length === board.approvals.length ? next : { ...next, approvals: others }
      const at = board.approvals.findIndex((a) => a.request_id === message.request_id)
      const approval = keep(board.approvals[at], tag(h, message.approval))
      if (board.approvals[at] === approval) return next
      return { ...next, approvals: at < 0 ? [...board.approvals, approval] : board.approvals.map((a, i) => (i === at ? approval : a)) }
    }
    case "restart":
      return {
        ...next,
        restart: {
          phase: message.phase,
          error: message.error,
          log: message.phase === "starting" ? [] : (board.restart?.log ?? []),
          download: message.phase === "starting" ? null : (board.restart?.download ?? null),
        },
      }
    case "restart_log":
      return {
        ...next,
        restart: {
          phase: board.restart?.phase ?? "starting",
          error: board.restart?.error ?? null,
          log: [...(board.restart?.log ?? []), message.line].slice(-500),
          download: board.restart?.download ?? null,
        },
      }
    case "release_download":
      return board.restart !== null && board.restart.phase !== "failed"
        ? { ...next, restart: { ...board.restart, download: message.download && { bytes: message.download.bytes, total: message.download.total } } }
        : next
    case "checkpoints":
      return { ...next, checkpoints: setMap(board.checkpoints, message.task_id, message.seq) }
    case "automations_changed":
      return { ...next, automations: setMap(board.automations, message.project_id ?? message.profile_id, message.seq).set(message.automation_id, message.seq) }
    case "workflows_changed":
      return { ...next, workflows: setMap(board.workflows, message.project_id, message.seq) }
    case "workflow_runs_changed":
      return { ...next, workflowRuns: setMap(board.workflowRuns, message.task_id, message.seq) }
    case "approval_rules":
      return { ...next, approvalRules: setMap(board.approvalRules, `rules ${message.profile_id}`, message.seq) }
    case "approval_log":
      return { ...next, approvalRules: setMap(board.approvalRules, `log ${message.profile_id}`, message.seq) }
    case "plugin": {
      const was = board.plugins.get(message.plugin)
      return { ...next, plugins: setMap(board.plugins, message.plugin, { last: message, reload: message.reload ? message.seq : (was?.reload ?? 0) }) }
    }
    case "learning": {
      const learning = new Map(board.learning)
      for (const key of [message.subject_id, message.project_id, message.profile_id]) if (key !== null) learning.set(key, message.seq)
      return { ...next, learning }
    }
    case "images":
      return { ...next, images: setMap(board.images, message.project_id, message.seq) }
    case "release_checked":
    case "docs":
    case "doc_comments":
    case "docs_site":
    case "assistant_reply":
    case "routine_report":
    default:
      return next
  }
}
