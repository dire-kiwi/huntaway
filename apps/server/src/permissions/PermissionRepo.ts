import { Context, Effect, Layer, Option, Schema } from "effect"
import type { ProfileId } from "@huntaway/contracts"
import { RequestId, RunId, TaskId, Timestamp } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Bit, rowsOf } from "../platform/columns.ts"

export const PromptStatus = Schema.Literals(["pending", "allowed", "denied", "expired", "skipped"])
export type PromptStatus = typeof PromptStatus.Type

export const PromptRow = Schema.Struct({
  id: RequestId,
  task_id: TaskId,
  write_no: Schema.Int,
  tool_name: Schema.String,
  input: Schema.String,
  status: PromptStatus,
  kind: Schema.String,
  call_id: Schema.NullOr(Schema.String),
  note: Schema.NullOr(Schema.String),
  expires_at: Schema.NullOr(Timestamp),
  rule: Schema.NullOr(Schema.String),
  created_at: Timestamp,
  run_id: Schema.NullOr(RunId),
  control_id: Schema.NullOr(Schema.String),
  answered: Bit,
})
export type PromptRow = typeof PromptRow.Type
export type NewPrompt = Omit<PromptRow, "status" | "note" | "answered">

export type ExpireScope =
  | { readonly _tag: "Task"; readonly task: TaskId }
  | { readonly _tag: "Run"; readonly run: RunId }
  | { readonly _tag: "Call"; readonly call: string }
  | { readonly _tag: "Project"; readonly project: string }
  | { readonly _tag: "DeletionsOf"; readonly task: TaskId }
  | { readonly _tag: "Automation"; readonly automation: string }
  | { readonly _tag: "Workflow"; readonly workflow: string }

const COLUMNS = Object.keys(PromptRow.fields).join(", ")
const readPrompts = rowsOf(PromptRow)
const BY_AGE = " ORDER BY created_at, rowid"
const PENDING = "status = 'pending'"

const SCOPE_WHERE: { readonly [K in ExpireScope["_tag"]]: string } = {
  Task: "task_id = ?",
  Run: "run_id = ?",
  Call: "call_id = ?",
  Project: "kind IN ('project','delete_task','automation') AND json_extract(input, '$.project.id') = ?",
  DeletionsOf: "kind = 'delete_task' AND json_extract(input, '$.delete.id') = ?",
  Automation: "kind = 'automation' AND json_extract(input, '$.automation.id') = ?",
  Workflow: "kind = 'automation' AND json_extract(input, '$.workflow.id') = ?",
}

const scopeWhere = (scope: ExpireScope): readonly [string, string] => [
  SCOPE_WHERE[scope._tag],
  "task" in scope
    ? scope.task
    : "run" in scope
      ? scope.run
      : "call" in scope
        ? scope.call
        : "project" in scope
          ? scope.project
          : "automation" in scope
            ? scope.automation
            : scope.workflow,
]

export class PermissionRepo extends Context.Service<PermissionRepo>()("huntaway-server/permissions/PermissionRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    const select = (where: string, params: ReadonlyArray<unknown>, order = "") =>
      readPrompts(sql.unsafe(`SELECT ${COLUMNS} FROM permission_requests WHERE ${where}${order}`, params))
    const one = (where: string, params: ReadonlyArray<unknown>) => Effect.map(select(where, params), (found) => Option.fromNullishOr(found[0]))

    return {
      get: (id: RequestId) => one("id = ?", [id]),
      byCall: (call: string, tool: string) => one("call_id = ? AND tool_name = ?", [call, tool]),
      insert: (p: NewPrompt) =>
        sql`INSERT INTO permission_requests ${sql.insert({
          id: p.id,
          task_id: p.task_id,
          write_no: p.write_no,
          tool_name: p.tool_name,
          input: p.input,
          status: "pending",
          kind: p.kind,
          call_id: p.call_id,
          expires_at: p.expires_at,
          rule: p.rule,
          created_at: p.created_at,
          run_id: p.run_id,
          control_id: p.control_id,
        })}`.pipe(Effect.asVoid, Effect.orDie),
      settle: (id: RequestId, from: PromptStatus, to: { readonly status: PromptStatus; readonly note: string | null; readonly input: string }) =>
        sql<{ readonly id: string }>`UPDATE permission_requests SET status = ${to.status}, note = ${to.note}, input = ${to.input}
          WHERE id = ${id} AND status = ${from} RETURNING id`.pipe(
          Effect.map((changed) => changed.length > 0),
          Effect.orDie,
        ),
      markAnswered: (id: RequestId) => sql`UPDATE permission_requests SET answered = 1 WHERE id = ${id}`.pipe(Effect.asVoid, Effect.orDie),
      pending: (filter: { readonly task?: TaskId | undefined; readonly profile?: ProfileId | undefined }) =>
        select(
          `${PENDING} AND (? IS NULL OR task_id = ?) AND (? IS NULL OR task_id IN (SELECT id FROM tasks WHERE profile_id = ?))`,
          [filter.task ?? null, filter.task ?? null, filter.profile ?? null, filter.profile ?? null],
          BY_AGE,
        ),
      anyPending: (task: TaskId) =>
        sql<{ readonly found: number }>`SELECT EXISTS(SELECT 1 FROM permission_requests WHERE task_id = ${task} AND status = 'pending') AS found`.pipe(
          Effect.map((found) => (found[0]?.found ?? 0) !== 0),
          Effect.orDie,
        ),
      pendingIn: (scope: ExpireScope) => {
        const [where, value] = scopeWhere(scope)
        return select(`${PENDING} AND ${where}`, [value], BY_AGE)
      },
      due: (at: Timestamp) => select(`${PENDING} AND expires_at IS NOT NULL AND expires_at <= ?`, [at], BY_AGE),
      orphans: select(`${PENDING} AND (run_id IS NULL OR NOT EXISTS (SELECT 1 FROM runs r WHERE r.id = run_id AND r.status != 'exited'))`, [], BY_AGE),
      unanswered: (run: RunId) => select("run_id = ? AND control_id IS NOT NULL AND answered = 0", [run], BY_AGE),
      approvals: select(`kind != 'tool' AND ${PENDING}`, [], BY_AGE),
      asked: (call: string) => one("call_id = ? AND kind IN ('project','delete_task','automation')", [call]),
    }
  }),
}) {
  static readonly layer = Layer.effect(PermissionRepo, PermissionRepo.make)
}
