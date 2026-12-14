import { Effect, Option, Schema } from "effect"
import { DocumentLabel } from "@huntaway/contracts"
import type { ProjectId, StartFrom, Task } from "@huntaway/contracts"
import { toJson } from "../../platform/columns.ts"
import { DataDir } from "../../platform/DataDir.ts"
import { AgentConfigRepo } from "../../profiles/AgentConfigRepo.ts"
import { isMerged } from "../../tasks/checks.ts"
import { PenRepo } from "../../tasks/PenRepo.ts"
import { TaskRepo } from "../../tasks/TaskRepo.ts"
import { ThreadReaders } from "../../threads/ThreadReaders.ts"
import { WorkflowEngine } from "../../workflows/WorkflowEngine.ts"
import type { Reach } from "../resolve.ts"
import { ToolError } from "../tool.ts"
import type { McpCaller } from "../tool.ts"
import type { JsonObject } from "./common.ts"

export const TASK_FIELD_DEFAULT_LIMIT = 2000
export const TASK_FIELD_MAX_LIMIT = 4000

const PrettyJson = Schema.fromJsonString(Schema.Unknown, { space: 2 })
const chars = (s: string) => Array.from(s)
const sorted = (v: unknown): unknown =>
  Array.isArray(v)
    ? v.map(sorted)
    : typeof v === "object" && v !== null
      ? Object.fromEntries(
          Object.entries(v)
            .filter(([, val]) => val !== undefined)
            .toSorted(([a], [b]) => a.localeCompare(b))
            .map(([k, val]) => [k, sorted(val)]),
        )
      : (v ?? null)
const pretty = (v: unknown) => Schema.encodeEffect(PrettyJson)(sorted(v)).pipe(Effect.orDie)
const fieldText = (v: unknown) => (typeof v === "string" ? Effect.succeed(v) : pretty(v))
const bytes = (s: string) => new TextEncoder().encode(s).length

export const overview = Effect.fnUntraced(function* (details: JsonObject) {
  const out: JsonObject = {}
  const lengths: Record<string, number> = {}
  const omitted: Array<string> = []
  let budget = 6000
  for (const name of Object.keys(details).toSorted()) {
    const value = details[name] ?? null
    lengths[name] = chars(yield* fieldText(value)).length
    const size = bytes(yield* pretty(value))
    if (size <= 1000 && size <= budget) {
      budget -= size
      out[name] = value
    } else omitted.push(name)
  }
  out["field_lengths"] = lengths
  out["omitted_fields"] = omitted
  return out
})

export const field = Effect.fnUntraced(function* (details: JsonObject, name: string, offset: number, limit: number): Effect.fn.Return<JsonObject, ToolError> {
  if (!Object.hasOwn(details, name)) {
    return yield* ToolError.other(
      `unknown task field ${yield* toJson(name)}; available fields: ${Object.keys(details).toSorted().join(", ")} (see get_task's field_lengths)`,
    )
  }
  if (limit === 0 || limit > TASK_FIELD_MAX_LIMIT) return yield* ToolError.other(`limit must be between 1 and ${TASK_FIELD_MAX_LIMIT}`)
  const value = details[name] ?? null
  const text = chars(yield* fieldText(value))
  const content = offset >= text.length ? "" : text.slice(offset, offset + limit).join("")
  const length = chars(content).length
  const next = offset + length
  return {
    task_id: details["id"] ?? null,
    field: name,
    format: typeof value === "string" ? "text" : "json",
    offset,
    limit,
    length,
    total_length: text.length,
    next_offset: next < text.length ? next : null,
    content,
  }
})

const documentFile: { readonly [L in DocumentLabel]: string } = { plan: "plan.html", artifact: "artifact.html", diagram: "diagram.mmd" }
const STACK_SAID = {
  open: "waits for the task it lands after to be merged before it merges",
  conflict: "it couldn't be restacked onto where the task it lands after went: its agent rebases it",
  merged: null,
  closed: "the task it lands after was closed without being merged: ask the user where it merges now",
  deleted: "the task it landed after was deleted: ask the user where it merges now",
} as const

const brief = (t: Task) => ({ key: t.key, title: t.title, status: t.status, merged: isMerged(t) })
const stackedBelow = (t: Task, all: ReadonlyMap<string, Task>) =>
  t.kind !== "task" || t.merges_into !== null || t.start_from?.type !== "task"
    ? undefined
    : { id: t.start_from.task_id, task: all.get(t.start_from.task_id) ?? null }

const targetState = (t: Task, all: ReadonlyMap<string, Task>) => {
  if (t.merges_into === null) return "none"
  for (let at = t, i = 0; i < 16 && at.merges_into !== null; i++) {
    const target = all.get(at.merges_into)
    if (target === undefined) return "deleted"
    if (!isMerged(target)) return target.status === "done" ? "closed" : "open"
    at = target
  }
  return "merged"
}

const stackState = (t: Task, all: ReadonlyMap<string, Task>) => {
  if (t.status !== "done" && (t.restack === "due" || t.restack === "conflict")) return t.restack === "due" ? "restack" : "conflict"
  const below = stackedBelow(t, all)
  if (below === undefined) return "none"
  if (below.task === null) return "deleted"
  return isMerged(below.task) ? "merged" : below.task.status === "done" ? "closed" : "open"
}

const describe = (sf: StartFrom, all: ReadonlyMap<string, Task>): string =>
  sf.type === "branch"
    ? `branch ${sf.branch}`
    : sf.type === "task"
      ? (() => {
          const t = all.get(sf.task_id)
          return t === undefined ? "a deleted task" : `task ${t.key}`
        })()
      : sf.type === "pull_request"
        ? `pull request ${sf.repo ?? ""}#${sf.number}`
        : `commit ${chars(sf.commit).slice(0, 12).join("")}`

const stackBottom = (t: Task, siblings: ReadonlyArray<Task>) => {
  const all = new Map(siblings.map((x) => [x.id, x]))
  const belowOf = (x: Task) => {
    const b = stackedBelow(x, all)?.task ?? null
    return b !== null && b.kind === "task" && b.project_id === x.project_id && b.profile_id === x.profile_id ? b : null
  }
  let bottom = t
  const down = new Set<string>([t.id])
  for (let b = belowOf(t); b !== null && !down.has(b.id); b = belowOf(b)) {
    down.add(b.id)
    bottom = b
  }
  return bottom.kind === "task" && (bottom.id !== t.id || siblings.some((x) => belowOf(x)?.id === bottom.id)) ? bottom : null
}

const SUMMARY_KEYS = ["id", "key", "title", "status", "resolution", "running", "attention_reason", "branch", "preview_url", "pr_url", "project_id"] as const

export interface TaskJson {
  readonly summary: (t: Task) => Effect.Effect<JsonObject>
  readonly summarize: (t: Task) => Effect.Effect<JsonObject>
  readonly details: (caller: McpCaller, t: Task) => Effect.Effect<JsonObject>
}

export const makeTaskJson = (reach: Reach) =>
  Effect.gen(function* () {
    const repo = yield* TaskRepo
    const configs = yield* AgentConfigRepo
    const pens = yield* PenRepo
    const readers = yield* ThreadReaders
    const dataDir = yield* DataDir
    const engine = yield* WorkflowEngine
    const projectTasks = (project: ProjectId | null) => (project === null ? Effect.succeed([]) : repo.projectTasks(project))

    const summary = Effect.fnUntraced(function* (t: Task): Effect.fn.Return<JsonObject> {
      const profile = yield* reach.profile(t.profile_id)
      const cfg = t.claude_config_id === null ? null : Option.getOrNull(yield* configs.get(t.claude_config_id))
      return {
        ...Object.fromEntries(SUMMARY_KEYS.map((k) => [k, t[k]])),
        review: t.review === null ? null : { state: t.review.state, summary: t.review.summary, issues: t.review.issues },
        profile: profile?.name ?? null,
        host: reach.hostName,
        ...(t.external_links.length > 0 ? { external_links: t.external_links } : {}),
        ...(t.starred ? { starred: true } : {}),
        ...(cfg !== null ? { agent: cfg.agent, claude_config_id: cfg.id } : t.claude_config_id !== null ? { claude_config_id: t.claude_config_id } : {}),
        ...(t.model !== null && t.model !== "" ? { model: t.model } : {}),
        ...(t.effort !== null ? { effort: t.effort } : {}),
        ...(t.remind_at !== null ? { remind_at: t.remind_at, reminder: t.reminder } : {}),
      }
    })

    const summarizeIn = Effect.fnUntraced(function* (t: Task, siblings: ReadonlyArray<Task>) {
      const v = yield* summary(t)
      const all = new Map(siblings.map((x) => [x.id, x]))
      if (t.depends_on.length > 0) {
        const deps = (yield* repo.getMany(t.depends_on)).filter((d) => d.project_id !== null && d.project_id === t.project_id).map(brief)
        if (deps.length > 0) v["depends_on"] = deps
      }
      if (t.start_from !== null) {
        v["start_from"] = describe(t.start_from, all)
        if (t.branch !== null) v["base_branch"] = t.base_branch
      }
      if (t.merges_into !== null) {
        const target = all.get(t.merges_into)
        v["merges_into"] = target === undefined ? { key: null, title: null, status: "deleted", merged: false } : brief(target)
        const st = targetState(t, all)
        if (st === "closed" || st === "deleted")
          v["merge_held"] = "the task it merges into was closed without being merged, or deleted: ask the user where it merges now"
      }
      const stack = stackState(t, all)
      if (stack !== "none" && t.status !== "done") {
        const said =
          stack === "restack"
            ? `${t.github_stack !== null ? "GitHub is" : "the board is"} restacking it onto where the task it lands after went`
            : STACK_SAID[stack]
        if (said !== null) v["stack"] = said
        if (said !== null && stack !== "closed" && stack !== "deleted")
          v["github_stack"] = t.github_stack !== null ? `its pull request is in stack #${t.github_stack} on GitHub, with the one below's` : null
        if (stack === "closed" || stack === "deleted") v["merge_held"] = said
      }
      if (t.stack_run !== null && t.status !== "done")
        v["stack_merge"] = "merging with its stack as one run: its levels merge bottom first, and nothing else merges between them"
      if (t.carries !== null && t.status !== "done")
        v["carries"] =
          `its branch may still have the commits of ${t.carries.key ?? "a deleted task"}, which was closed without being merged: its merge asks the user whether to keep them`
      if (t.kind === "task") {
        const incoming = siblings
          .filter((x) => x.merges_into === t.id && x.kind === "task")
          .toSorted((a, b) => a.position - b.position || a.created_at.localeCompare(b.created_at))
        if (incoming.length > 0) v["merging_into_it"] = incoming.map(brief)
      }
      if (t.waiting) v["queued_for_dependencies"] = true
      if (t.project_id === null && t.group_name !== null) v["group_task"] = t.group_name
      const labels = t.kind === "task" ? DocumentLabel.literals.filter((l) => t.labels.includes(l)) : []
      if (labels.length > 0) {
        v["labels"] = labels
        if (t.document_at !== null) v["documents"] = Object.fromEntries(labels.map((l) => [l, `${dataDir.documents(t.id)}/${documentFile[l]}`]))
      }
      if (t.kind === "task" && t.task_type !== null) v["type"] = t.task_type
      if (t.kind === "task" && t.task_type === "pen") {
        const pen = (yield* pens.all).find((p) => p.thread_id === t.id)
        if (pen !== undefined) v["thread_of_pen"] = pen.name
      }
      if (t.pen_id !== null) {
        const pen = yield* pens.get(t.pen_id)
        if (pen !== null) v["pen"] = pen.name
      }
      const set = t.kind === "task" ? yield* repo.inSet(t.lead_id ?? t.id) : []
      if (t.branch === null && typeof t.set_branch === "string") v["set_branch"] = t.set_branch
      if (set.length > 1) v["set"] = set.map((x) => Object.assign(brief(x), { project_id: x.project_id, lead: x.lead_id == null }))
      return v
    })

    const summarize = Effect.fnUntraced(function* (t: Task) {
      return yield* summarizeIn(t, yield* projectTasks(t.project_id))
    })

    const details = Effect.fnUntraced(function* (caller: McpCaller, t: Task) {
      const siblings = yield* projectTasks(t.project_id)
      const out = yield* summarizeIn(t, siblings)
      out["description"] = t.description
      out["worktree_path"] = t.worktree_path
      out["last_message"] = yield* readers.lastAssistantText(t.id)
      const bottom = stackBottom(t, siblings)
      if (bottom !== null) {
        out["stack_title"] = bottom.stack_title
        out["stack_description"] = bottom.stack_description
      }
      const readable = new Set((yield* reach.boards(caller)).map((b) => b.id))
      const created = (yield* repo.all)
        .filter((c) => c.created_by === t.id && c.kind === "task" && readable.has(c.profile_id))
        .toSorted((a, b) => a.created_at.localeCompare(b.created_at))
      if (created.length > 0) out["created_tasks"] = yield* Effect.forEach(created, summary, { concurrency: 1 })
      const workflows = (yield* engine.latestRuns(t.id)).map((r) => ({
        workflow: r.workflow_name,
        state: r.state,
        started_at: r.created_at,
        steps: r.graph.nodes
          .filter((n) => n.kind === "agent")
          .map((n) => {
            const nr = r.nodes[n.id] ?? { state: "pending" }
            return { name: n.kind === "agent" ? n.name : n.id, state: nr.state, port: nr.port ?? null, text: nr.text ?? null, issues: nr.issues ?? [] }
          }),
      }))
      if (workflows.length > 0) out["workflows"] = workflows
      return out
    })

    return { summary, summarize, details } satisfies TaskJson
  })
