import { Context, Effect, Layer, Option, Result } from "effect"
import { SecureRandom } from "effect/crypto"
import { Conflict, Effort, Invalid, NotFound, WorkflowId } from "@huntaway/contracts"
import type { Profile, Project, ProjectId, Reviewer, Workflow, WorkflowEdge, WorkflowGraph, WorkflowNode, WorkflowPatch } from "@huntaway/contracts"
import { Permissions } from "../permissions/Permissions.ts"
import { nowTimestamp } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { ProfileRepo } from "../profiles/ProfileRepo.ts"
import { ProjectRepo } from "../projects/ProjectRepo.ts"
import { reviewersFor, summarizersFor } from "../review/model.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { checkGraph, checkName, cutBytes, MAX_SKILLS, modelOk, skillName } from "./check.ts"
import { agentWorks, columnNode, MAX_AGENTS, MAX_ROUNDS, MAX_TEXT, statusLabel } from "./graph.ts"
import { WorkflowEngine } from "./WorkflowEngine.ts"
import { WorkflowStore } from "./WorkflowStore.ts"

export interface NewWorkflowInput {
  readonly project_id: ProjectId
  readonly name: string
  readonly graph: WorkflowGraph
  readonly enabled?: boolean | undefined
}

const SUMMARY_PROMPT =
  "Summarise what the work on {{task.key}} changed, for someone deciding whether to merge it: what it does and how, what was tested, and anything to check or decide before it's merged. Keep it short, with headings and lists where they help."
const EFFORTS: ReadonlySet<string> = new Set(Effort.literals)

const reviewSettingsGraph = (
  p: Pick<Project, "auto_review" | "auto_summary" | "review_rounds" | "reviewers" | "summarizers">,
  profile: Pick<Profile, "reviewers" | "summarizers"> | null,
  configs: ReadonlyArray<string>,
): WorkflowGraph | null => {
  if (!p.auto_review) return null
  const reviewers = reviewersFor(p, profile).slice(0, MAX_AGENTS)
  const summarizers = p.auto_summary ? summarizersFor(p, profile).slice(0, MAX_AGENTS - reviewers.length) : []
  const agent = (r: Reviewer) => {
    const model = r.model?.trim()
    const effort = r.effort?.trim()
    const skills = (r.skills ?? []).map(skillName).filter(Boolean).slice(0, MAX_SKILLS)
    return {
      ...(r.claude_config_id !== null && configs.includes(r.claude_config_id) ? { claude_config_id: r.claude_config_id } : {}),
      ...(model && modelOk(model) ? { model } : {}),
      ...(effort && EFFORTS.has(effort) ? { effort } : {}),
      ...(skills.length > 0 ? { skills } : {}),
    }
  }
  const several = reviewers.length > 1
  const reviewerId = (i: number) => (several ? `reviewer${i + 1}` : "reviewer")
  const nodes: Array<WorkflowNode> = [
    { id: "start", kind: "column", status: "in_review", prompt: "", x: 20, y: 120 },
    { id: "changed", kind: "condition", check: "changed", x: 220, y: 120 },
  ]
  const edges: Array<WorkflowEdge> = [{ from: "start", port: "done", to: "changed" }]
  reviewers.forEach((r, i) => {
    const id = reviewerId(i)
    nodes.push({
      id,
      kind: "agent",
      name: several ? `Reviewer ${i + 1}` : "Reviewer",
      prompt: cutBytes(r.prompt ?? "", MAX_TEXT),
      output: "verdict",
      tab: "Review",
      ...agent(r),
      x: 420,
      y: 40 + i * 120,
    })
    edges.push({ from: "changed", port: "yes", to: id }, { from: id, port: "issues", to: "fix" })
  })
  nodes.push({ id: "fix", kind: "send_to_task", message: "", max_rounds: Math.max(0, Math.min(MAX_ROUNDS, p.review_rounds)), x: 640, y: 30 })
  summarizers.forEach((r, i) => {
    const id = summarizers.length > 1 ? `summary${i + 1}` : "summary"
    const name = Array.from(r.name?.trim() ?? "")
      .slice(0, 60)
      .join("")
    nodes.push({
      id,
      kind: "agent",
      name: name || "Summary",
      prompt: cutBytes(r.prompt || SUMMARY_PROMPT, MAX_TEXT),
      output: "text",
      tab: "Summary",
      ...agent(r),
      ...(several ? { join: "all" as const } : {}),
      x: 640,
      y: 190 + i * 110,
    })
    reviewers.forEach((_, k) => edges.push({ from: reviewerId(k), port: "pass", to: id }))
  })
  return { nodes, edges }
}

const hasReviewStep = (workflows: ReadonlyArray<{ readonly enabled: boolean; readonly graph: WorkflowGraph }>): boolean =>
  workflows.some((w) => {
    const n = w.enabled ? columnNode(w.graph, "in_review") : undefined
    return n !== undefined && (agentWorks(n, w.graph) || w.graph.edges.some((e) => e.from === n.id && e.input === undefined))
  })

export class Workflows extends Context.Service<Workflows>()("huntaway-server/workflows/Workflows", {
  make: Effect.gen(function* () {
    const db = yield* Db
    const store = yield* WorkflowStore
    const events = yield* Events
    const projects = yield* ProjectRepo
    const profiles = yield* ProfileRepo
    const taskRepo = yield* TaskRepo
    const engine = yield* WorkflowEngine
    const permissions = yield* Permissions
    const random = yield* SecureRandom.SecureRandom

    const projectOf = Effect.fnUntraced(function* (id: ProjectId) {
      const p = yield* projects.get(id)
      return Option.isSome(p) ? p.value : yield* new NotFound({ what: "project", id })
    })

    const load = Effect.fnUntraced(function* (id: string) {
      const w = yield* store.get(id)
      return w !== null ? w : yield* new NotFound({ what: "workflow", id })
    })

    const check = Effect.fn("Workflows.check")(function* (p: Project, name: string, graph: WorkflowGraph) {
      const n = checkName(name)
      if (Result.isFailure(n)) return yield* new Invalid({ field: "name", reason: n.failure })
      const configs = yield* taskRepo.configs(p.profile_id, yield* taskRepo.project(p.id))
      const g = checkGraph(graph, configs)
      if (Result.isFailure(g)) return yield* new Invalid({ field: "graph", reason: g.failure })
      return { name: n.success, graph: g.success }
    })

    const checkColumns = Effect.fnUntraced(function* (project: ProjectId, except: string | null, graph: WorkflowGraph) {
      for (const w of yield* store.list(project)) {
        if (w.id === except || !w.enabled) continue
        for (const n of graph.nodes) {
          if (n.kind !== "column") continue
          const other = columnNode(w.graph, n.status)
          if (other !== undefined && (agentWorks(n, graph) || agentWorks(other, w.graph))) {
            return yield* new Conflict({
              reason: "in_use",
              detail: `the workflow "${w.name}" has the column ${statusLabel(n.status)} already, where the task's agent works: a column with the agent's work belongs to one workflow that's on`,
            })
          }
        }
      }
      return true
    })

    const changed = (project: ProjectId, id: WorkflowId) => events.emit({ type: "workflows_changed", project_id: project, workflow_id: id })

    const create = Effect.fn("Workflows.create")(function* (input: NewWorkflowInput) {
      const p = yield* projectOf(input.project_id)
      const { name, graph } = yield* check(p, input.name, input.graph)
      const enabled = input.enabled ?? true
      const at = yield* nowTimestamp
      const w: Workflow = { id: WorkflowId.make(yield* random.uuidV4()), project_id: p.id, name, enabled, graph, created_at: at, updated_at: at }
      yield* db.tx(
        Effect.gen(function* () {
          if (enabled) yield* checkColumns(p.id, null, graph)
          yield* store.insert(w)
          yield* changed(p.id, w.id)
        }),
      )
      return w
    })

    const update = Effect.fn("Workflows.update")(function* (id: string, patch: WorkflowPatch) {
      const before = yield* load(id)
      const p = yield* projectOf(before.project_id)
      const checked = yield* check(p, patch.name ?? before.name, patch.graph ?? before.graph)
      const enabled = patch.enabled ?? before.enabled
      const after: Workflow = {
        ...before,
        name: patch.name === undefined ? before.name : checked.name,
        graph: patch.graph === undefined ? before.graph : checked.graph,
        enabled,
        updated_at: yield* nowTimestamp,
      }
      yield* db.tx(
        Effect.gen(function* () {
          if (enabled && (patch.graph !== undefined || !before.enabled)) yield* checkColumns(p.id, before.id, after.graph)
          yield* store.update(before.id, after)
          yield* changed(p.id, before.id)
        }),
      )
      if (!enabled && before.enabled) yield* engine.stopWaiting(before.id, "Stopped because the workflow was turned off.")
      return after
    })

    const remove = Effect.fn("Workflows.delete")(function* (id: string) {
      const w = yield* load(id)
      const tasks = yield* engine.stopWorkflow(w.id, "Stopped because the workflow was deleted.")
      yield* db.tx(
        Effect.gen(function* () {
          yield* store.delete(w.id)
          yield* changed(w.project_id, w.id)
          for (const t of tasks) yield* events.emit({ type: "workflow_runs_changed", task_id: t })
        }),
      )
      yield* permissions.expireFor({ _tag: "Workflow", workflow: w.id })
      return w
    })

    const moveReviewSettings = Effect.fn("Workflows.moveReviewSettings")(function* (p: Project) {
      const configs = yield* taskRepo.configs(p.profile_id, yield* taskRepo.project(p.id))
      const graph = reviewSettingsGraph(p, Option.getOrNull(yield* profiles.get(p.profile_id)), configs)
      if (graph === null || hasReviewStep(yield* store.list(p.id))) return null
      const made = yield* Effect.result(create({ project_id: p.id, name: p.auto_summary ? "Review and summarise" : "Review", graph, enabled: true }))
      if (Result.isFailure(made)) {
        yield* Effect.logWarning(`project ${p.id}: moving the Review tab's reviews into a workflow: ${made.failure._tag}`)
        return null
      }
      yield* Effect.logInfo(`project ${p.key}: moved the Review tab's reviews into the workflow "${made.success.name}"`)
      return made.success
    })

    return {
      list: Effect.fn("Workflows.list")(function* (project: ProjectId) {
        yield* projectOf(project)
        return yield* store.list(project)
      }),
      get: Effect.fn("Workflows.get")(function* (id: string) {
        return yield* load(id)
      }),
      check,
      create,
      update,
      delete: remove,
      moveReviewSettings,
    }
  }),
}) {
  static readonly layer = Layer.effect(Workflows, Workflows.make)
}
