import { Cause, Effect, Option, Predicate } from "effect"
import { AsyncResult, Atom } from "effect/reactivity"
import {
  AgentConfigId,
  AutomationId,
  DocumentLabel,
  HostId,
  ProfileId,
  ProjectId,
  TaskId,
  type AgentModel,
  type AutomationList,
  type AutomationRuns,
  type BoardEvent,
  type TaskDocument,
  type TaskWorkflowRuns,
  type Turns,
  type Workflow,
} from "@huntaway/contracts"
import { type PluginPeer, pluginPeers } from "../logic.ts"
import { query, type QueryResult } from "../queries.ts"
import { callRpc, type Methods } from "../rpc.ts"
import { boardAtom } from "./board.ts"
import { sameJson } from "./hostBoard.ts"
import { hostBoardAtom } from "./watch.ts"

const SEP = "\u0000"

export interface ListView<A> {
  readonly data: A | null
  readonly failed: string | null
}
export type QueryView<A> = ListView<A>
export type TurnsView = ListView<Turns>

export interface TaskDocumentView {
  readonly doc: TaskDocument | null
  readonly failed: string | null
}

const dataView = <A>(result: AsyncResult.AsyncResult<A, unknown>, onFail: (cause: Cause.Cause<unknown>) => string): ListView<A> =>
  AsyncResult.isSuccess(result)
    ? { data: result.value, failed: null }
    : AsyncResult.isFailure(result)
      ? { data: Option.getOrNull(AsyncResult.value(result)), failed: onFail(result.cause) }
      : { data: null, failed: null }

const queryView = <M extends keyof Methods, V>(toAtom: (key: string) => Atom.Atom<QueryResult<M>>, map: (result: QueryResult<M>) => V) =>
  Atom.family((key: string) => Atom.make((get): V => map(get(toAtom(key)))))

const causeError = (cause: Cause.Cause<unknown>): unknown => Option.getOrUndefined(Cause.findErrorOption(cause))

const automationFail = (cause: Cause.Cause<unknown>): string => {
  const error = Cause.squash(cause)
  for (const k of ["reason", "detail"]) if (Predicate.hasProperty(error, k) && typeof error[k] === "string" && error[k] !== "") return error[k]
  return Predicate.isTagged(error, "NotFound") ? "it isn't on its host" : "its host can't be reached"
}

const workflowFail = (cause: Cause.Cause<unknown>): string =>
  Predicate.isTagged(causeError(cause), "NotFound") ? "it isn't on its host" : "its host can't be reached"

const documentFail = (cause: Cause.Cause<unknown>): string => {
  const error = causeError(cause)
  if (Predicate.isTagged(error, "NotFound") && Predicate.hasProperty(error, "what") && error.what === "version") return "That version isn't there"
  if (Predicate.isTagged(error, "NotFound")) return "The task isn't on its host"
  if (Predicate.isTagged(error, "Unavailable") && Predicate.hasProperty(error, "reason") && typeof error.reason === "string") return error.reason
  return "Its host can't be reached"
}

const turnsFail = (cause: Cause.Cause<unknown>): string => {
  const error = causeError(cause)
  if (Predicate.isTagged(error, "Unavailable") && Predicate.hasProperty(error, "reason") && typeof error.reason === "string") return error.reason
  return Predicate.isTagged(error, "NotFound") ? "the task isn't on its host" : "its host can't be reached"
}

// --- Automations ---

export type AutomationsRef = { readonly host_id: string; readonly project_id: string } | { readonly host_id: string; readonly profile_id: string }
export interface AutomationRunsRef {
  readonly host_id: string
  readonly automation_id: string
}

const automationsViews = queryView(
  (k) => {
    const [host = "", kind = "", id = ""] = k.split(SEP)
    return query("automations.list", host, kind === "profile" ? { profile_id: ProfileId.make(id) } : { project_id: ProjectId.make(id) })
  },
  (r): QueryView<AutomationList> => dataView(r, automationFail),
)

const automationRunsViews = queryView(
  (k) => {
    const [host = "", id = ""] = k.split(SEP)
    return query("automations.runs", host, { id: AutomationId.make(id) })
  },
  (r): QueryView<AutomationRuns> => dataView(r, automationFail),
)

export const automationsAtom = (ref: AutomationsRef): Atom.Atom<QueryView<AutomationList>> =>
  automationsViews("project_id" in ref ? `${ref.host_id}${SEP}project${SEP}${ref.project_id}` : `${ref.host_id}${SEP}profile${SEP}${ref.profile_id}`)

export const automationRunsAtom = (ref: AutomationRunsRef): Atom.Atom<QueryView<AutomationRuns>> =>
  automationRunsViews(`${ref.host_id}${SEP}${ref.automation_id}`)

// --- Workflows ---

const workflowsViews = queryView(
  (k) => {
    const [host = "", project = ""] = k.split(SEP)
    return query("workflows.list", host, { project_id: ProjectId.make(project) })
  },
  (r): ListView<ReadonlyArray<Workflow>> => dataView(r, workflowFail),
)

const workflowRunsViews = queryView(
  (k) => {
    const [host = "", task = ""] = k.split(SEP)
    return query("workflows.runsOfTask", host, { task_id: TaskId.make(task) })
  },
  (r): ListView<TaskWorkflowRuns> => dataView(r, workflowFail),
)

export const workflowsAtom = (ref: { readonly host_id: string; readonly project_id: string }): Atom.Atom<ListView<ReadonlyArray<Workflow>>> =>
  workflowsViews(`${ref.host_id}${SEP}${ref.project_id}`)

export const workflowRunsAtom = (ref: { readonly host_id: string; readonly task_id: string }): Atom.Atom<ListView<TaskWorkflowRuns>> =>
  workflowRunsViews(`${ref.host_id}${SEP}${ref.task_id}`)

// --- Task document ---

export interface TaskDocumentRef {
  readonly host_id: string
  readonly task_id: string
  readonly label: DocumentLabel
  readonly version: number | null
}

const isLabel = (s: string): s is DocumentLabel => DocumentLabel.literals.some((l) => l === s)

const taskDocumentViews = queryView(
  (k) => {
    const [host = "", task = "", label = "", version = ""] = k.split(SEP)
    return query("tasks.document", host, {
      id: TaskId.make(task),
      label: isLabel(label) ? label : ("plan" as const),
      ...(version === "" ? {} : { version: Number(version) }),
    })
  },
  (r): TaskDocumentView => {
    const v = dataView(r, documentFail)
    return { doc: v.data, failed: v.failed }
  },
)

export const taskDocumentAtom = (ref: TaskDocumentRef): Atom.Atom<TaskDocumentView> =>
  taskDocumentViews([ref.host_id, ref.task_id, ref.label, ref.version ?? ""].join(SEP))

// --- Turns ---

export interface TurnsRef {
  readonly host_id: string
  readonly task_id: string
}

const turnsViews = queryView(
  (k) => {
    const [host = "", task = ""] = k.split(SEP)
    return query("checkpoints.turns", host, { task_id: TaskId.make(task) })
  },
  (r): TurnsView => dataView(r, turnsFail),
)

export const turnsAtom = (ref: TurnsRef): Atom.Atom<TurnsView> => turnsViews(`${ref.host_id}${SEP}${ref.task_id}`)
export const noTurnsAtom: Atom.Atom<TurnsView> = Atom.make<TurnsView>({ data: null, failed: null })

// --- Plugins ---

export type PluginEvent = Extract<BoardEvent, { readonly type: "plugin" }>

const pluginLastByKey = Atom.family((key: string) =>
  Atom.make((get): PluginEvent | null => {
    const [host = "", plugin = ""] = key.split(SEP)
    return Option.getOrUndefined(AsyncResult.value(get(hostBoardAtom(HostId.make(host)))))?.plugins.get(plugin)?.last ?? null
  }),
)

export const pluginEventAtom = (host: string, plugin: string): Atom.Atom<PluginEvent | null> => pluginLastByKey(`${host}${SEP}${plugin}`)
export const pluginCall = (host: string, plugin: string, method: string, payload: unknown) => callRpc(host, "plugins.call", { plugin, method, payload })

const pluginPeersByKey = Atom.family((key: string) =>
  Atom.make((get): ReadonlyArray<PluginPeer> => {
    const [self = "", plugin = ""] = key.split(SEP)
    const runs = (host: string): boolean =>
      Option.getOrUndefined(AsyncResult.value(get(query("plugins.list", host, undefined))))?.some((p) => p.id === plugin && p.error === null) ?? false
    const peers = pluginPeers(get(boardAtom), self, runs)
    const prev = Option.getOrUndefined(get.self<ReadonlyArray<PluginPeer>>())
    return prev !== undefined && sameJson(prev, peers) ? prev : peers
  }),
)

export const pluginPeersAtom = (self: string, plugin: string): Atom.Atom<ReadonlyArray<PluginPeer>> => pluginPeersByKey(`${self}${SEP}${plugin}`)

// --- Config models ---

export interface ConfigModels {
  readonly models: Readonly<Record<string, ReadonlyArray<AgentModel>>>
  readonly failed: Readonly<Record<string, string>>
}

const configModelsByKey = Atom.family((key: string) => {
  const [host = "", ...ids] = key.split(SEP)
  return Atom.make(
    Effect.gen(function* () {
      const models: Record<string, ReadonlyArray<AgentModel>> = {}
      const failed: Record<string, string> = {}
      for (const id of ids) {
        const listed = yield* Effect.result(callRpc(host, "configs.models", { id: AgentConfigId.make(id) }))
        if (listed._tag === "Success") models[id] = listed.success
        else failed[id] = "reason" in listed.failure && typeof listed.failure.reason === "string" ? listed.failure.reason : listed.failure._tag
      }
      const out: ConfigModels = { models, failed }
      return out
    }),
  )
})

export const configModelsAtom = (host: string, configIds: ReadonlyArray<string>): Atom.Atom<AsyncResult.AsyncResult<ConfigModels>> =>
  configModelsByKey([host, ...[...configIds].toSorted()].join(SEP))
