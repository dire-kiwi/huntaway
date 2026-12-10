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

// One host's board, folded from its `board.watch` stream (docs/plan/09-frontend.md, The board). `applyBoardEvent` is
// pure and keeps every object that did not change identical, so a component that selects one task does not draw again
// when another changes. Everything is kept tagged with the host it came from, so the merged board (board.ts) can hand
// the same objects on.

/** A wire type tagged with the host it came from: the old API's `Host*` names, so components change one import. */
export type OnHost<T> = T & { readonly host_id: HostId }
export type HostTask = OnHost<Task>
export type HostProfile = OnHost<Profile>
export type HostProject = OnHost<Project>
export type HostAgentConfig = OnHost<AgentConfig>
export type HostPen = OnHost<Pen>
export type HostUsage = OnHost<Usage>
export type HostApproval = OnHost<Approval>

/** A host's restart or update in progress, as its events tell it (from M6; always null before). */
export interface RestartState {
  readonly phase: string
  readonly error: string | null
  readonly log: ReadonlyArray<string>
  /** The release download it follows, from the host's `release_download` events while it runs (HE-44). */
  readonly download?: { readonly bytes: number; readonly total: number | null } | null | undefined
}

/** Everything one host's board stream has said so far. */
export interface HostBoard {
  readonly host_id: HostId
  /** The boot of the host the stream came from, and the last event applied: where a resubscription continues from. */
  readonly boot: string
  readonly seq: number
  readonly profiles: ReadonlyArray<HostProfile>
  readonly configs: ReadonlyArray<HostAgentConfig>
  readonly projects: ReadonlyArray<HostProject>
  readonly archived: ReadonlyArray<HostProject>
  /** Every task of the host, those of archived projects too (the merged board leaves those out). */
  readonly tasks: ReadonlyMap<TaskId, HostTask>
  readonly pens: ReadonlyArray<HostPen>
  readonly settings: HostSettings
  /** By agent config id. */
  readonly usage: ReadonlyMap<string, HostUsage>
  /** The board's own approvals waiting for the user, oldest first. */
  readonly approvals: ReadonlyArray<HostApproval>
  readonly restart: RestartState | null
  /**
   * By task: the number of the latest `checkpoints` event about it (a turn's checkpoint was taken, or it was rewound),
   * which what shows its turns reads them again on.
   */
  readonly checkpoints: ReadonlyMap<TaskId, number>
  /**
   * 6.5: by owner (a project's id, or a profile's for its routines) and by automation, the number of the latest
   * `automations_changed` event about it, which what shows them reads them again on.
   */
  readonly automations: ReadonlyMap<string, number>
  /** HE-46: the number of the latest `agent_tools_changed` event, which the host's Skills and MCP settings read again on. */
  readonly agentTools: number
  /**
   * 6.7: the number of the latest `approval_rules` and `approval_log` event about a profile (`rules <profile>`,
   * `log <profile>`), which the assistant's rules and action log read them again on.
   */
  readonly approvalRules: ReadonlyMap<string, number>
  /** 6.6: by project, the number of the latest `workflows_changed` about it, which its workflows are read again on. */
  readonly workflows: ReadonlyMap<ProjectId, number>
  /** 6.6: by task, the number of the latest `workflow_runs_changed` about it, which its workflow runs are read again on. */
  readonly workflowRuns: ReadonlyMap<TaskId, number>
  /**
   * HE-34: by plugin, its latest event (what its frames are given) and the number of its latest event with `reload`
   * (what its pages are rendered again on).
   */
  readonly plugins: ReadonlyMap<string, PluginEventState>
  /**
   * HE-127: by subject, by project and by profile, the number of the latest `learning` event about it, which a subject,
   * a project's subjects and a profile's are read again on.
   */
  readonly learning: ReadonlyMap<string, number>
  /** HE-148: by project, the number of the latest `images` event about it, which its generated images are read again on. */
  readonly images: ReadonlyMap<ProjectId, number>
}

/** A plugin's latest event on a host's board, and the number of its latest that reloads its pages. */
export interface PluginEventState {
  readonly last: Extract<BoardEvent, { readonly type: "plugin" }> | null
  readonly reload: number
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

/** A host's board before its first snapshot: what a stream folds into. */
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

// ---- identity -----------------------------------------------------------------------------------------------------

/** Whether two plain JSON values are the same, deeply. */
export function sameJson(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true
  if (typeof a !== "object" || typeof b !== "object" || a === null || b === null) return false
  if (Array.isArray(a)) return Array.isArray(b) && a.length === b.length && a.every((x, i) => sameJson(x, b[i]))
  if (Array.isArray(b)) return false
  const ka = Object.keys(a)
  if (ka.length !== Object.keys(b).length) return false
  return ka.every((k) => Object.hasOwn(b, k) && sameJson(Reflect.get(a, k), Reflect.get(b, k)))
}

/** `next`, or `prev` when it is the same, so an unchanged object keeps its identity. */
const keep = <T>(prev: T | undefined, next: T): T => (prev !== undefined && sameJson(prev, next) ? prev : next)

/** `next`, or `prev` when every element is the same object in the same place. */
const keepArray = <T>(prev: ReadonlyArray<T>, next: ReadonlyArray<T>): ReadonlyArray<T> =>
  prev.length === next.length && prev.every((x, i) => x === next[i]) ? prev : next

const tag = <T extends object>(host_id: HostId, x: T): OnHost<T> => ({ ...x, host_id })

/** A list as received, tagged, with the objects of `prev` that did not change kept as they were. */
function reuse<T extends { readonly id: string }>(host_id: HostId, prev: ReadonlyArray<OnHost<T>>, next: ReadonlyArray<T>): ReadonlyArray<OnHost<T>> {
  const before = new Map(prev.map((x) => [x.id, x]))
  return keepArray(
    prev,
    next.map((x) => keep(before.get(x.id), tag(host_id, x))),
  )
}

/** `list` with `item` in its place (by id), or at the end. */
function upsert<T extends { readonly id: string }>(list: ReadonlyArray<T>, item: T): ReadonlyArray<T> {
  const i = list.findIndex((x) => x.id === item.id)
  if (i < 0) return [...list, item]
  if (list[i] === item) return list
  return list.map((x, j) => (j === i ? item : x))
}

const without = <T extends { readonly id: string }>(list: ReadonlyArray<T>, id: string): ReadonlyArray<T> =>
  list.some((x) => x.id === id) ? list.filter((x) => x.id !== id) : list

// ---- the reducer ----------------------------------------------------------------------------------------------------

/**
 * Applies one message of `board.watch` to a host's board. A snapshot replaces everything (keeping what did not change);
 * an event at or below the board's `seq` is one it has already (a late one, or one a replay repeats) and changes
 * nothing. `hello` and `resync` are the stream's own: `hello` says which boot the stream is from, `resync` changes
 * nothing (the subscriber subscribes again without `since`). A kind this version does not know is ignored.
 */
export function applyBoardEvent(board: HostBoard, message: BoardMessage): HostBoard {
  if (message.type === "hello")
    return message.host_id === board.host_id && message.boot === board.boot ? board : { ...board, host_id: message.host_id, boot: message.boot }
  if (message.type === "resync") return board
  if (message.type === "snapshot") return fromSnapshot(board, message)
  return applyEvent(board, message)
}

/** The board as a snapshot (full or compact) has it, with the objects it repeats kept. */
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
    approvals: reuseApprovals(h, board.approvals, message.approvals),
  }
}

/** Approvals as received, tagged, with the unchanged ones of `prev` kept as they were. */
function reuseApprovals(h: HostId, prev: ReadonlyArray<HostApproval>, next: ReadonlyArray<Approval>): ReadonlyArray<HostApproval> {
  const before = new Map(prev.map((a) => [a.request_id, a]))
  return keepArray(
    prev,
    next.map((a) => keep(before.get(a.request_id), tag(h, a))),
  )
}

/** A numbered event, applied unless the board has it already. */
function applyEvent(board: HostBoard, message: Exclude<BoardEvent, { readonly type: "hello" | "resync" }>): HostBoard {
  const h = board.host_id
  if (typeof message.seq !== "number" || message.seq <= board.seq) return board
  const next = { ...board, seq: message.seq }
  switch (message.type) {
    case "task": {
      const task = keep(board.tasks.get(message.task.id), tag(h, message.task))
      if (board.tasks.get(task.id) === task) return next
      return { ...next, tasks: new Map(board.tasks).set(task.id, task) }
    }
    case "task_patch": {
      const prev = board.tasks.get(message.id)
      if (prev === undefined) return next
      const patched = applyTaskDelta(prev, message.patch)
      const task = keep(prev, tag(h, patched))
      if (prev === task) return next
      return { ...next, tasks: new Map(board.tasks).set(task.id, task) }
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
      // An archived project goes off the board; its tasks stay in the host's board, and the merged board leaves them out.
      return project.archived_at
        ? { ...next, projects: without(board.projects, project.id), archived: upsert(board.archived, project) }
        : { ...next, archived: without(board.archived, project.id), projects: upsert(board.projects, project) }
    }
    case "project_deleted": {
      // Its tasks go with it.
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
      if (board.usage.get(usage.config_id) === usage) return next
      return { ...next, usage: new Map(board.usage).set(usage.config_id, usage) }
    }
    case "approval": {
      // Asked (in its place, or at the end), or no longer waiting.
      const others = board.approvals.filter((a) => a.request_id !== message.request_id)
      if (message.approval === null) return others.length === board.approvals.length ? next : { ...next, approvals: others }
      const at = board.approvals.findIndex((a) => a.request_id === message.request_id)
      const approval = keep(board.approvals[at], tag(h, message.approval))
      if (board.approvals[at] === approval) return next
      const approvals = at < 0 ? [...board.approvals, approval] : board.approvals.map((a, i) => (i === at ? approval : a))
      return { ...next, approvals }
    }
    case "restart":
      // A new job starts its log afresh.
      return {
        ...next,
        restart: {
          phase: message.phase,
          error: message.error,
          log: message.phase === "starting" ? [] : (board.restart?.log ?? []),
          download: message.phase === "starting" ? null : (board.restart?.download ?? null),
        },
      }
    case "restart_log": {
      const log = [...(board.restart?.log ?? []), message.line]
      return {
        ...next,
        restart: {
          phase: board.restart?.phase ?? "starting",
          error: board.restart?.error ?? null,
          log: log.slice(-500),
          download: board.restart?.download ?? null,
        },
      }
    }
    case "release_download":
      // A restart that follows the download (an Update to a release that isn't staged yet) shows how far it has got.
      if (board.restart !== null && board.restart.phase !== "failed")
        return { ...next, restart: { ...board.restart, download: message.download && { bytes: message.download.bytes, total: message.download.total } } }
      return next
    case "release_checked":
      // What a release check found is read where Settings shows it (`admin.status`).
      return next
    case "checkpoints":
      return { ...next, checkpoints: new Map(board.checkpoints).set(message.task_id, message.seq) }
    case "automations_changed": {
      const automations = new Map(board.automations)
      automations.set(message.project_id ?? message.profile_id, message.seq)
      automations.set(message.automation_id, message.seq)
      return { ...next, automations }
    }
    // 6.3: from hosts before HE-42, whose documents were built in; the docs plugin's pages follow its `plugin` events.
    case "docs":
    case "doc_comments":
    case "docs_site":
      return next
    // 6.7
    // 6.6
    case "workflows_changed":
      return { ...next, workflows: new Map(board.workflows).set(message.project_id, message.seq) }
    case "workflow_runs_changed":
      return { ...next, workflowRuns: new Map(board.workflowRuns).set(message.task_id, message.seq) }
    case "approval_rules":
      return { ...next, approvalRules: new Map(board.approvalRules).set(`rules ${message.profile_id}`, message.seq) }
    case "approval_log":
      return { ...next, approvalRules: new Map(board.approvalRules).set(`log ${message.profile_id}`, message.seq) }
    // HE-34
    case "plugin": {
      const was = board.plugins.get(message.plugin)
      const state: PluginEventState = { last: message, reload: message.reload ? message.seq : (was?.reload ?? 0) }
      return { ...next, plugins: new Map(board.plugins).set(message.plugin, state) }
    }
    // HE-127
    case "learning": {
      const learning = new Map(board.learning)
      // A subject of no project (HE-135) is its profile's alone.
      for (const key of [message.subject_id, message.project_id, message.profile_id]) if (key !== null) learning.set(key, message.seq)
      return { ...next, learning }
    }
    // HE-148
    case "images":
      return { ...next, images: new Map(board.images).set(message.project_id, message.seq) }
    // 6.8: for push; the board has nothing of them.
    case "assistant_reply":
    case "routine_report":
      return next
    default:
      // A kind this version does not know (a newer host's): its number is taken, as nothing in it applies.
      return next
  }
}

/** A profile's pens replaced by `pens`, keeping the others and the unchanged ones. */
function replacePens(all: ReadonlyArray<HostPen>, h: HostId, profile: ProfileId, pens: ReadonlyArray<Pen>): ReadonlyArray<HostPen> {
  const theirs = all.filter((p) => p.profile_id === profile)
  const others = all.filter((p) => p.profile_id !== profile)
  const kept = reuse(h, theirs, pens)
  return kept === theirs ? all : [...others, ...kept]
}

/** Whether two maps hold the same objects under the same keys, in the same order. */
function sameMap<K, V>(a: ReadonlyMap<K, V>, b: ReadonlyMap<K, V>): boolean {
  if (a.size !== b.size) return false
  const bs = [...b]
  return [...a].every(([k, v], i) => bs[i]?.[0] === k && bs[i]?.[1] === v)
}
