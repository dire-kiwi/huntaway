import { Context, Effect, Layer, Option, Result, Schema } from "effect"
import { AgentConfigId, Invalid, ProjectId, WorkflowGraph } from "@huntaway/contracts"
import type { Project, Workflow } from "@huntaway/contracts"
import { deletedMeanwhileMessage, isSafeMutation, makeApprovalContext, readApproved } from "../permissions/approvalFlow.ts"
import { NotApproved, sameJson } from "../permissions/Approvals.ts"
import type { Asker } from "../permissions/Permissions.ts"
import { AgentConfigRepo } from "../profiles/AgentConfigRepo.ts"
import { checkName } from "./check.ts"
import { Workflows } from "./Workflows.ts"

export interface CreateRequest {
  readonly project: Project
  readonly name: string
  readonly graph: WorkflowGraph
  readonly enabled: boolean
  readonly reason: string | null
}

export interface UpdateRequest {
  readonly workflow: Workflow
  readonly project: Project
  readonly name: string | null
  readonly graph: WorkflowGraph | null
  readonly enabled: boolean | null
  readonly reason: string | null
}

export interface DeleteRequest {
  readonly workflow: Workflow
  readonly project: Project
  readonly reason: string | null
}

export interface Deleted {
  readonly deleted: true
  readonly id: string
  readonly name: string
}

const Saved = Schema.Struct({
  op: Schema.Literals(["create", "update", "delete"]),
  project: Schema.Struct({ id: ProjectId }),
  workflow: Schema.Struct({ id: Schema.String, name: Schema.String }),
  apply: Schema.optional(
    Schema.Struct({ name: Schema.optional(Schema.String), graph: Schema.optional(WorkflowGraph), enabled: Schema.optional(Schema.Boolean) }),
  ),
})

const VERB = { create: "creating", update: "changing", delete: "deleting" } as const
const NOTHING = { create: "created", update: "changed", delete: "changed" } as const
const notApproved = (message: string) => new NotApproved({ message })

export class WorkflowApprovals extends Context.Service<WorkflowApprovals>()("huntaway-server/workflows/WorkflowApprovals", {
  make: Effect.gen(function* () {
    const flow = yield* makeApprovalContext
    const workflows = yield* Workflows
    const configs = yield* AgentConfigRepo

    const view = Effect.fnUntraced(function* (id: string, name: string, enabled: boolean, graph: WorkflowGraph) {
      const found: Array<{ readonly node: string; readonly id: string; readonly name: string; readonly agent: string }> = []
      for (const n of graph.nodes) {
        if (n.kind !== "agent" || n.claude_config_id === undefined) continue
        const c = yield* configs.get(AgentConfigId.make(n.claude_config_id))
        if (Option.isSome(c)) found.push({ node: n.id, id: c.value.id, name: c.value.name, agent: c.value.agent })
      }
      return { id, name, enabled, graph, configs: found }
    })

    const ask = Effect.fnUntraced(function* (asker: Asker, op: "create" | "update" | "delete", input: unknown, name: string) {
      const asked = yield* Effect.result(
        flow.ask({
          asker,
          kind: "automation",
          tool: `${op}_workflow`,
          input,
          what: `${VERB[op]} the workflow "${name}"`,
          nothing: NOTHING[op],
          onDeny: notApproved,
        }),
      )
      if (Result.isSuccess(asked)) return asked.success
      if (op !== "create") {
        const parsed = yield* Effect.option(readApproved(Saved, input))
        if (Option.isSome(parsed) && Result.isFailure(yield* Effect.result(workflows.get(parsed.value.workflow.id)))) {
          return yield* notApproved(deletedMeanwhileMessage("workflow", name))
        }
      }
      return yield* asked.failure
    })

    const apply = Effect.fnUntraced(function* (input: unknown) {
      const saved = yield* readApproved(Saved, input)
      const a = saved.apply ?? {}
      return saved.op === "create"
        ? yield* workflows.create({ project_id: saved.project.id, name: a.name ?? "", graph: a.graph ?? { nodes: [], edges: [] }, enabled: a.enabled })
        : yield* workflows.update(saved.workflow.id, a)
    })

    const again = Effect.fnUntraced(function* (asker: Asker, op: "create" | "update", input: unknown) {
      const s = yield* readApproved(Saved, input)
      return yield* apply(yield* ask(asker, op, input, s.workflow.name))
    })

    const create = Effect.fn("WorkflowApprovals.create")(function* <E>(asker: Asker, request: Effect.Effect<CreateRequest, E>) {
      const before = yield* flow.saved(asker)
      if (Option.isSome(before)) return yield* again(asker, "create", before.value)
      const r = yield* request
      const checked = yield* workflows.check(r.project, r.name, r.graph)
      const input = {
        op: "create",
        project: flow.projectRef(r.project),
        task: yield* flow.askedBy(asker, true),
        workflow: yield* view("", checked.name, r.enabled, checked.graph),
        before: null,
        changes: null,
        apply: { name: checked.name, enabled: r.enabled, graph: checked.graph },
        reason: r.reason,
      }
      return yield* apply(yield* ask(asker, "create", input, checked.name))
    })

    const update = Effect.fn("WorkflowApprovals.update")(function* <E>(asker: Asker, request: Effect.Effect<UpdateRequest, E>) {
      const before = yield* flow.saved(asker)
      if (Option.isSome(before)) return yield* again(asker, "update", before.value)
      const r = yield* request
      const w = r.workflow
      const changes: Record<string, unknown> = {}
      let name = w.name
      if (r.name !== null) {
        const n = checkName(r.name)
        if (Result.isFailure(n)) return yield* new Invalid({ field: "name", reason: n.failure })
        name = n.success
      }
      if (name !== w.name) changes["name"] = name
      const graph = r.graph === null ? w.graph : (yield* workflows.check(r.project, name, r.graph)).graph
      if (!sameJson(graph, w.graph)) changes["graph"] = graph
      const enabled = r.enabled ?? w.enabled
      if (enabled !== w.enabled) changes["enabled"] = enabled
      const keys = Object.keys(changes).toSorted()
      if (keys.length === 0) return yield* new Invalid({ field: "workflow", reason: "nothing to change" })
      if (isSafeMutation(keys, enabled, w.enabled)) return yield* workflows.update(w.id, changes)
      const input = {
        op: "update",
        project: flow.projectRef(r.project),
        task: yield* flow.askedBy(asker, true),
        workflow: yield* view(w.id, name, enabled, graph),
        before: yield* view(w.id, w.name, w.enabled, w.graph),
        changes: keys,
        apply: changes,
        reason: r.reason,
      }
      return yield* apply(yield* ask(asker, "update", input, name))
    })

    const remove = Effect.fn("WorkflowApprovals.delete")(function* <E>(asker: Asker, request: Effect.Effect<DeleteRequest, E>) {
      const before = yield* flow.saved(asker)
      let input: unknown = Option.getOrNull(before)
      if (input === null) {
        const r = yield* request
        input = {
          op: "delete",
          project: flow.projectRef(r.project),
          task: yield* flow.askedBy(asker, true),
          workflow: yield* view(r.workflow.id, r.workflow.name, r.workflow.enabled, r.workflow.graph),
          before: null,
          changes: null,
          reason: r.reason,
        }
      }
      const target = yield* readApproved(Saved, input)
      yield* ask(asker, "delete", input, target.workflow.name)
      const w = yield* workflows.delete(target.workflow.id)
      return { deleted: true, id: w.id, name: w.name } satisfies Deleted
    })

    return { create, update, delete: remove }
  }),
}) {
  static readonly layer = Layer.effect(WorkflowApprovals, WorkflowApprovals.make)
}
