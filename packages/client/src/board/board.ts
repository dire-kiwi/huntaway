import { DateTime, Effect, Option, Stream } from "effect"
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity"
import { HostId, knownExperiments, TaskId, Timestamp, type ExperimentId, type Host, type HostSettings, type Task, type TaskPatch } from "@huntaway/contracts"
import { callRpc, type CallError } from "../rpc.ts"
import type { SessionView } from "../session/HostSession.ts"
import { hostSessionAtom, hubHostListAtom, hubHostsAtom, localHostIdAtom, tokenPendingAtom } from "../session/sessions.ts"
import {
  sameJson,
  type HostAgentConfig,
  type HostApproval,
  type HostBoard,
  type HostPen,
  type HostProfile,
  type HostProject,
  type HostTask,
  type HostUsage,
  type RestartState,
} from "./hostBoard.ts"
import { hostBoardAtom } from "./watch.ts"

export interface Board {
  readonly authed: boolean | null
  readonly connected: boolean
  readonly loaded: boolean
  readonly hosts: ReadonlyArray<Host>
  readonly localHostId: HostId | null
  readonly profiles: ReadonlyArray<HostProfile>
  readonly claudeConfigs: ReadonlyArray<HostAgentConfig>
  readonly projects: ReadonlyArray<HostProject>
  readonly archived: ReadonlyArray<HostProject>
  readonly tasks: Readonly<Record<string, HostTask>>
  readonly hostSettings: Readonly<Record<string, HostSettings>>
  readonly usage: Readonly<Record<string, HostUsage>>
  readonly approvals: ReadonlyArray<HostApproval>
  readonly pens: ReadonlyArray<HostPen>
  readonly restart: RestartState | null
}

export const emptyBoard: Board = {
  authed: null,
  connected: false,
  loaded: false,
  hosts: [],
  localHostId: null,
  profiles: [],
  claudeConfigs: [],
  projects: [],
  archived: [],
  tasks: {},
  hostSettings: {},
  usage: {},
  approvals: [],
  pens: [],
  restart: null,
}

export const usageKey = (host: string, configId: string): string => `${host}:${configId}`

const byName = (a: string, b: string): number => a.localeCompare(b, undefined, { sensitivity: "base", numeric: true })
const sortProjects = <P extends HostProject>(projects: ReadonlyArray<P>): Array<P> =>
  projects.toSorted((a, b) => byName(a.name, b.name) || a.name.localeCompare(b.name) || `${a.host_id}:${a.id}`.localeCompare(`${b.host_id}:${b.id}`))

export interface HostPart {
  readonly host_id: HostId
  readonly session: SessionView
  readonly board: HostBoard | undefined
  readonly entry?: Host | undefined
}

const ownHost = (id: HostId, view: SessionView, local: boolean): Host => ({
  id,
  name: view.info?.host_name ?? id,
  local,
  connected: view.state._tag === "live",
  mode: local ? "local" : "outbound",
  agents: view.info?.agents ?? null,
  url: null,
  version: view.info?.version ?? null,
  protocol: view.info?.protocol ?? null,
  capabilities: view.info?.capabilities ?? [],
  commit: view.info?.commit ?? null,
  updates_from: view.info?.updates_from ?? null,
  last_seen: null,
  last_message_at: null,
  uplink: false,
  ...(view.info?.role !== undefined && { role: view.info.role }),
})

const keepList = <T>(prev: ReadonlyArray<T>, next: ReadonlyArray<T>): ReadonlyArray<T> =>
  prev.length === next.length && prev.every((x, i) => x === next[i]) ? prev : next

const keepRecord = <T>(prev: Readonly<Record<string, T>>, next: Readonly<Record<string, T>>): Readonly<Record<string, T>> => {
  const keys = Object.keys(next)
  return keys.length === Object.keys(prev).length && keys.every((k) => Object.hasOwn(prev, k) && prev[k] === next[k]) ? prev : next
}

const awaitingBoard = (p: HostPart): boolean =>
  p.board === undefined && p.entry?.connected === true && (p.session.state._tag === "connecting" || p.session.state._tag === "live")

export function mergeBoards(prev: Board, parts: ReadonlyArray<HostPart>, localHostId: HostId | null, listed = true): Board {
  const local = parts.find((p) => p.host_id === localHostId)
  const boards = parts.flatMap((p) => (p.board ? [p.board] : []))
  const hosts = parts.map((p) => {
    const isLocal = p.host_id === localHostId
    const host: Host =
      p.entry && !isLocal ? changed(p.entry, { local: false, connected: p.session.state._tag === "live" }) : ownHost(p.host_id, p.session, isLocal)
    const before = prev.hosts.find((h) => h.id === host.id)
    return before && sameJson(before, host) ? before : host
  })
  const archived = new Set(boards.flatMap((b) => b.archived.map((p) => `${b.host_id}:${p.id}`)))
  const tasks: Record<string, HostTask> = {}
  for (const b of boards) {
    for (const t of b.tasks.values()) {
      if (!Object.hasOwn(tasks, t.id) && !(t.project_id && archived.has(`${b.host_id}:${t.project_id}`))) tasks[t.id] = t
    }
  }
  const usage: Record<string, HostUsage> = {}
  for (const b of boards) for (const u of b.usage.values()) usage[usageKey(b.host_id, u.config_id)] = u
  const state = local?.session.state._tag
  return {
    authed: state === "unauthorized" ? false : state === "live" || local?.board ? true : null,
    connected: state === "live",
    loaded: prev.loaded || (!!local?.board && listed && !parts.some((p) => p !== local && awaitingBoard(p))),
    hosts: keepList(prev.hosts, hosts),
    localHostId,
    profiles: keepList(
      prev.profiles,
      boards.flatMap((b) => b.profiles),
    ),
    claudeConfigs: keepList(
      prev.claudeConfigs,
      boards.flatMap((b) => b.configs),
    ),
    projects: keepList(prev.projects, sortProjects(boards.flatMap((b) => b.projects))),
    archived: keepList(
      prev.archived,
      boards.flatMap((b) => b.archived),
    ),
    tasks: keepRecord(prev.tasks, tasks),
    hostSettings: keepRecord(prev.hostSettings, Object.fromEntries(boards.map((b) => [b.host_id, b.settings]))),
    usage: keepRecord(prev.usage, usage),
    approvals: keepList(
      prev.approvals,
      boards.flatMap((b) => b.approvals),
    ),
    pens: keepList(
      prev.pens,
      boards.flatMap((b) => b.pens),
    ),
    restart: local?.board?.restart ?? null,
  }
}

const boardHostIdsAtom: Atom.Atom<ReadonlyArray<HostId>> = Atom.make((get) => {
  if (get(tokenPendingAtom)) return []
  const local = get(localHostIdAtom)
  return local ? [local, ...get(hubHostListAtom).flatMap((h) => (h.local || h.id === local ? [] : [h.id]))] : []
})

const serverBoardAtom: Atom.Atom<Board> = Atom.make((get) => {
  const local = get(localHostIdAtom)
  const listed = get(hubHostListAtom)
  const parts = get(boardHostIdsAtom).map((host): HostPart => {
    const session = get(hostSessionAtom(host))
    return {
      host_id: host,
      session,
      entry: listed.find((h) => h.id === host),
      board: host !== local && session.state._tag === "needs_update" ? undefined : Option.getOrUndefined(AsyncResult.value(get(hostBoardAtom(host)))),
    }
  })
  const hubHosts = get(hubHostsAtom)
  return mergeBoards(
    Option.getOrElse(get.self<Board>(), () => emptyBoard),
    parts,
    local,
    Option.isSome(AsyncResult.value(hubHosts)) || AsyncResult.isFailure(hubHosts),
  )
}).pipe(Atom.keepAlive)

const movesBoardAtom: Atom.Writable<Board, Atom.Atom<AsyncResult.AsyncResult<Board, unknown>>> = Atom.optimistic(serverBoardAtom).pipe(Atom.keepAlive)

export type Marks = Pick<TaskPatch, "starred" | "remind_at" | "reminder" | "settled">

export interface PendingMarks {
  readonly host_id: string
  readonly id: string
  readonly patch: Marks
  readonly at?: Timestamp | undefined
}

const pendingMarksAtom: Atom.Writable<ReadonlyArray<PendingMarks>> = Atom.make<ReadonlyArray<PendingMarks>>([]).pipe(Atom.keepAlive)

const changed = <T extends object>(x: T, changes: Partial<T>): T => ({ ...x, ...changes })

const withMarks = (task: HostTask, patch: Marks, at?: Timestamp): HostTask => {
  const cleared = patch.remind_at !== undefined && (patch.remind_at === null || patch.remind_at.trim() === "")
  return changed(task, {
    ...(patch.starred !== undefined ? { starred: patch.starred } : {}),
    ...(patch.remind_at !== undefined ? { remind_at: cleared || patch.remind_at === null ? null : Timestamp.make(patch.remind_at) } : {}),
    ...(cleared ? { reminder: null } : patch.reminder !== undefined ? { reminder: patch.reminder } : {}),
    ...(patch.settled !== undefined ? { settled_at: patch.settled ? (task.settled_at ?? at ?? task.updated_at) : null } : {}),
  })
}

export const withPendingMarks = (tasks: Readonly<Record<string, HostTask>>, pending: ReadonlyArray<PendingMarks>): Readonly<Record<string, HostTask>> => {
  if (pending.length === 0) return tasks
  const out: Record<string, HostTask> = { ...tasks }
  for (const p of pending) {
    const task = out[p.id]
    if (task?.host_id === p.host_id) out[p.id] = withMarks(task, p.patch, p.at)
  }
  return out
}

export const boardAtom: Atom.Atom<Board> = Atom.make((get) => {
  const board = get(movesBoardAtom)
  const tasks = withPendingMarks(board.tasks, get(pendingMarksAtom))
  return tasks === board.tasks ? board : { ...board, tasks }
}).pipe(Atom.keepAlive)

export const experimentsAtom: Atom.Atom<ReadonlyArray<ExperimentId>> = Atom.make((get) => {
  const board = get(boardAtom)
  return knownExperiments(board.hostSettings[board.localHostId ?? ""]?.experiments)
})

export const hostHasExperiment = (board: Pick<Board, "hostSettings">, host: string, id: ExperimentId): boolean =>
  knownExperiments(board.hostSettings[host]?.experiments).includes(id)

export interface TaskRef {
  readonly host_id: string
  readonly id: string
}

const taskKeyOf = (ref: TaskRef): string => `${ref.host_id}\u0000${ref.id}`

const taskByKey = Atom.family((key: string) => {
  const [host = "", id = ""] = key.split("\u0000")
  return Atom.make((get): HostTask | undefined => {
    const shown = get(boardAtom).tasks[id]
    if (shown?.host_id === host) return shown
    const own = AsyncResult.value(get(hostBoardAtom(HostId.make(host))))
    return Option.isSome(own) ? own.value.tasks.get(TaskId.make(id)) : undefined
  })
})

export const taskAtom = (ref: TaskRef): Atom.Atom<HostTask | undefined> => taskByKey(taskKeyOf(ref))

export const withPatch = (board: Board, ref: TaskRef, patch: TaskPatch): Board => {
  const task = board.tasks[ref.id]
  if (task?.host_id !== ref.host_id) return board
  return {
    ...board,
    tasks: {
      ...board.tasks,
      [ref.id]: changed(task, {
        ...(patch.status !== undefined ? { status: patch.status } : {}),
        ...(patch.position !== undefined ? { position: patch.position } : {}),
        ...(patch.starred !== undefined ? { starred: patch.starred } : {}),
        ...(patch.pen_id !== undefined ? { pen_id: patch.pen_id } : {}),
      }),
    },
  }
}

const waitForTaskEvent = <E>(stream: Stream.Stream<HostBoard, E>, task: Task) =>
  stream.pipe(
    Stream.filter((b) => (b.tasks.get(task.id)?.updated_at ?? task.updated_at) >= task.updated_at),
    Stream.runHead,
    Effect.timeoutOption("5 seconds"),
    Effect.ignore,
  )

const moveByKey = Atom.family((key: string) => {
  const [host_id = "", id = ""] = key.split("\u0000")
  const ref = { host_id, id }
  return Atom.optimisticFn(movesBoardAtom, {
    reducer: (board: Board, patch: TaskPatch) => withPatch(board, ref, patch),
    fn: Atom.fn<TaskPatch>()(
      Effect.fn("optimisticMove")(function* (patch, get) {
        const task: Task = yield* callRpc(ref.host_id, "tasks.update", { id: TaskId.make(ref.id), patch })
        yield* waitForTaskEvent(get.streamResult(hostBoardAtom(HostId.make(ref.host_id))), task)
        return task
      }),
    ),
  })
})

export const optimisticMove = (ref: TaskRef): Atom.AtomResultFn<TaskPatch, Task, CallError<"tasks.update">> => moveByKey(taskKeyOf(ref))

export const saveMarks = Effect.fn("saveMarks")(function* (ref: TaskRef, patch: Marks) {
  const registry = yield* AtomRegistry.AtomRegistry
  const at = patch.settled === true ? Timestamp.make(DateTime.formatIso(yield* DateTime.now)) : undefined
  const pending: PendingMarks = { host_id: ref.host_id, id: ref.id, patch, at }
  registry.update(pendingMarksAtom, (all) => [...all, pending])
  const done = Effect.sync(() => registry.update(pendingMarksAtom, (all) => all.filter((p) => p !== pending)))
  return yield* Effect.gen(function* () {
    const task: Task = yield* callRpc(ref.host_id, "tasks.update", { id: TaskId.make(ref.id), patch })
    yield* waitForTaskEvent(AtomRegistry.toStreamResult(registry, hostBoardAtom(HostId.make(ref.host_id))), task)
    return task
  }).pipe(Effect.ensuring(done))
})
