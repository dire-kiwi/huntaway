import { Context, Effect, Layer, Option, Schema } from "effect"
import {
  ActionInput,
  ActiveHours,
  AutomationId,
  AutomationRunStatus,
  DocumentLabel,
  ProfileId,
  ProjectId,
  RunOutcome,
  RunSource,
  TaskId,
  Timestamp,
  TriggerInput,
} from "@huntaway/contracts"
import type { Action, AutomationRun, Trigger, Weekday } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Bit, encodeColumns, NullableJsonColumn, rowsOf } from "../platform/columns.ts"
import { KEEP_PAYLOADS, KEEP_RECENT, KEEP_RUNS } from "./model.ts"

export interface StoredAutomation {
  readonly id: AutomationId
  readonly profile_id: ProfileId
  readonly project_id: ProjectId | null
  readonly name: string
  readonly enabled: boolean
  readonly trigger: Trigger
  readonly action: Action
  readonly token: string
  readonly secret: string | null
  readonly next_run_at: string | null
  readonly last_run_at: string | null
  readonly active_hours: ActiveHours | null
  readonly precheck: string | null
  readonly budget_usd: number | null
  readonly created_at: Timestamp
  readonly updated_at: Timestamp
}

export interface StoredRun extends Omit<AutomationRun, "task"> {
  readonly agent_run_id: string | null
  readonly batch_key: string | null
  readonly payload: string | null
}

const isWeekday = (d: string): d is Weekday => ["mon", "tue", "wed", "thu", "fri", "sat", "sun"].includes(d)

const storedTrigger = (t: TriggerInput): Trigger =>
  t.kind === "daily"
    ? { kind: "daily", time: t.time, weekdays: (t.weekdays ?? []).map((d) => d.toLowerCase()).filter(isWeekday) }
    : t.kind === "webhook"
      ? {
          kind: "webhook",
          filters: (t.filters ?? []).map((f) => ({ path: f.path, op: f.op, value: f.value ?? null })),
          coalesce_seconds: t.coalesce_seconds ?? 0,
          coalesce_key: t.coalesce_key ?? "",
        }
      : t

const storedAction = (a: ActionInput): Action => {
  if (a.kind === "message_assistant") return { kind: "message_assistant", message: a.message, mode: a.mode ?? "fresh" }
  if (a.kind !== "create_task") return a
  const label = DocumentLabel.literals.find((l) => l === a.task_type)
  const labels = DocumentLabel.literals.filter((l) => l === label || (a.labels ?? []).includes(l))
  return {
    kind: "create_task",
    title: a.title,
    description: a.description ?? "",
    task_type: a.task_type === "scratch" ? "scratch" : null,
    ...(labels.length > 0 ? { labels } : {}),
    claude_config_id: a.claude_config_id ?? null,
    model: a.model ?? null,
    effort: a.effort ?? null,
    status: a.status === "backlog" ? "backlog" : "todo",
    start: a.start ?? false,
  }
}

export const AutomationRow = Schema.Struct({
  id: AutomationId,
  profile_id: ProfileId,
  project_id: Schema.NullOr(ProjectId),
  name: Schema.String,
  enabled: Bit,
  trigger: Schema.fromJsonString(TriggerInput),
  action: Schema.fromJsonString(ActionInput),
  token: Schema.String,
  secret: Schema.NullOr(Schema.String),
  next_run_at: Schema.NullOr(Schema.String),
  last_run_at: Schema.NullOr(Schema.String),
  active_hours: NullableJsonColumn(ActiveHours),
  precheck: Schema.NullOr(Schema.String),
  budget_usd: Schema.NullOr(Schema.Finite),
  created_at: Timestamp,
  updated_at: Timestamp,
})
const AutomationRowOrNot = Schema.Union([AutomationRow, Schema.Unknown])
const isAutomationRow = Schema.is(AutomationRow)
const toAutomation = (r: typeof AutomationRow.Type): StoredAutomation => ({ ...r, trigger: storedTrigger(r.trigger), action: storedAction(r.action) })

export const RunRow = Schema.Struct({
  id: Schema.String,
  automation_id: AutomationId,
  source: RunSource,
  status: AutomationRunStatus,
  detail: Schema.NullOr(Schema.String),
  outcome: Schema.NullOr(RunOutcome),
  cost_usd: Schema.NullOr(Schema.Finite),
  task_id: Schema.NullOr(TaskId),
  delivery_id: Schema.NullOr(Schema.String),
  event: Schema.NullOr(Schema.String),
  count: Schema.Int,
  batch_id: Schema.NullOr(Schema.String),
  due_at: Schema.NullOr(Schema.String),
  created_at: Timestamp,
  finished_at: Schema.NullOr(Schema.String),
  agent_run_id: Schema.NullOr(Schema.String),
  batch_key: Schema.NullOr(Schema.String),
  payload: Schema.NullOr(Schema.String),
})

const automationRows = rowsOf(AutomationRowOrNot)
const runRows = rowsOf(RunRow)
const archivedRows = rowsOf(Schema.Struct({ id: AutomationId, archived: Bit }))
const idRows = rowsOf(Schema.Struct({ id: Schema.String }))
const costRows = rowsOf(Schema.Struct({ cost: Schema.NullOr(Schema.Finite) }))
const countRows = rowsOf(Schema.Struct({ n: Schema.Int }))
const payloadRows = rowsOf(Schema.Struct({ payload: Schema.String }))
const automationIdRows = rowsOf(Schema.Struct({ automation_id: AutomationId }))

const automations = <E>(statement: Effect.Effect<ReadonlyArray<unknown>, E>) =>
  Effect.map(automationRows(statement), (rows) => rows.filter(isAutomationRow).map(toAutomation))
const firstOf = <A>(found: Effect.Effect<ReadonlyArray<A>>) => Effect.map(found, (list) => list[0] ?? null)
const encodeActive = Schema.encodeUnknownOption(Schema.fromJsonString(ActiveHours))
const activeHoursJson = (h: ActiveHours): string => Option.getOrElse(encodeActive(h), () => "null")

const COST = `COALESCE(SUM(COALESCE(r.cost_usd, t.cost_usd, x.cost_usd / (SELECT COUNT(*) FROM automation_runs y WHERE y.agent_run_id = r.agent_run_id), 0)), 0) AS cost
  FROM automation_runs r
    LEFT JOIN tasks t ON t.id = r.task_id AND t.task_type = 'routine'
    LEFT JOIN runs x ON x.id = r.agent_run_id`
const RUN = `id, automation_id, source, status, detail, outcome, cost_usd, task_id, delivery_id, event, count, batch_id, due_at, created_at,
  finished_at, agent_run_id, batch_key, payload`

export interface AutomationColumns {
  readonly name?: string
  readonly enabled?: boolean
  readonly trigger?: string
  readonly action?: string
  readonly token?: string
  readonly secret?: string | null
  readonly next_run_at?: string | null
  readonly last_run_at?: string | null
  readonly active_hours?: string | null
  readonly precheck?: string | null
  readonly budget_usd?: number | null
}

export type AutomationRepoShape = Context.Service.Shape<typeof AutomationRepo>

export class AutomationRepo extends Context.Service<AutomationRepo>()("huntaway-server/automations/AutomationRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    const run = sql.literal(RUN)
    const cost = sql.literal(COST)

    return {
      get: (id: string) => firstOf(automations(sql`SELECT * FROM automations WHERE id = ${id}`)),
      list: (project: ProjectId) => automations(sql`SELECT * FROM automations WHERE project_id = ${project} ORDER BY created_at, id`),
      listRoutines: (profile: ProfileId) =>
        automations(sql`SELECT * FROM automations WHERE profile_id = ${profile} AND project_id IS NULL ORDER BY created_at, id`),
      scheduled: Effect.gen(function* () {
        const all = yield* automations(sql`SELECT * FROM automations WHERE enabled = 1 AND next_run_at IS NOT NULL ORDER BY created_at, id`)
        const archived = yield* archivedRows(
          sql`SELECT a.id AS id, p.archived_at IS NOT NULL AS archived FROM automations a JOIN projects p ON p.id = a.project_id
            WHERE a.enabled = 1 AND a.next_run_at IS NOT NULL`,
        )
        return all.map((automation) => ({ automation, archived: archived.some((r) => r.id === automation.id && r.archived) }))
      }),
      insert: (a: StoredAutomation, trigger: string, action: string) =>
        sql`INSERT INTO automations ${sql.insert({
          ...a,
          enabled: a.enabled ? 1 : 0,
          trigger,
          action,
          active_hours: a.active_hours === null ? null : activeHoursJson(a.active_hours),
        })}`.pipe(Effect.asVoid, Effect.orDie),
      update: (id: AutomationId, columns: AutomationColumns, now: Timestamp) =>
        encodeColumns({ ...columns, updated_at: now }).pipe(
          Effect.flatMap((values) => sql`UPDATE automations SET ${sql.update(values)} WHERE id = ${id}`),
          Effect.asVoid,
          Effect.orDie,
        ),
      delete: (id: AutomationId) => sql`DELETE FROM automations WHERE id = ${id}`.pipe(Effect.asVoid, Effect.orDie),
      setLastRun: (id: AutomationId, at: Timestamp) => sql`UPDATE automations SET last_run_at = ${at} WHERE id = ${id}`.pipe(Effect.asVoid, Effect.orDie),
      claim: (id: AutomationId, due: string, next: string | null, once: boolean) =>
        idRows(
          sql`UPDATE automations SET next_run_at = ${next}, enabled = CASE WHEN ${once ? 1 : 0} = 1 THEN 0 ELSE enabled END
            WHERE id = ${id} AND next_run_at = ${due} AND enabled = 1 RETURNING id`,
        ).pipe(Effect.map((rows) => rows.length > 0)),

      insertRun: (r: StoredRun) => sql`INSERT INTO automation_runs ${sql.insert({ ...r })}`.pipe(Effect.asVoid, Effect.orDie),
      getRun: (id: string) => firstOf(runRows(sql`SELECT ${run} FROM automation_runs WHERE id = ${id}`)),
      runs: (automation: AutomationId, limit: number) =>
        runRows(sql`SELECT ${run} FROM automation_runs WHERE automation_id = ${automation} ORDER BY created_at DESC, rowid DESC LIMIT ${limit}`),
      finishRun: (id: string, status: AutomationRun["status"], task: TaskId | null, detail: string | null, at: Timestamp) =>
        sql`UPDATE automation_runs SET status = ${status}, task_id = COALESCE(${task}, task_id), detail = ${detail}, finished_at = ${at}
          WHERE id = ${id}`.pipe(Effect.asVoid, Effect.orDie),
      setRunTask: (id: string, task: TaskId | null) => sql`UPDATE automation_runs SET task_id = ${task} WHERE id = ${id}`.pipe(Effect.asVoid, Effect.orDie),
      setOutcome: (id: string, outcome: AutomationRun["outcome"], c: number | null) =>
        sql`UPDATE automation_runs SET outcome = ${outcome}, cost_usd = ${c} WHERE id = ${id}`.pipe(Effect.asVoid, Effect.orDie),
      markInterrupted: (at: Timestamp) =>
        idRows(
          sql`UPDATE automation_runs SET status = 'failed', finished_at = ${at},
            detail = 'Interrupted: the server stopped while this ran, so it may or may not have taken effect. It is not run again.'
            WHERE status = 'running' RETURNING id`,
        ).pipe(Effect.map((rows) => rows.length)),
      prune: (cutoff: Timestamp, costsSince: Timestamp) =>
        Effect.gen(function* () {
          for (const { id } of yield* idRows(sql`SELECT id FROM automations`)) {
            const newest = (limit: number) =>
              sql`SELECT id FROM automation_runs WHERE automation_id = ${id} ORDER BY created_at DESC, rowid DESC LIMIT ${limit}`
            const kept = sql`(created_at >= ${costsSince} AND (COALESCE(cost_usd, 0) > 0 OR (status = 'ok' AND task_id IS NOT NULL)))`
            yield* sql`DELETE FROM automation_runs WHERE automation_id = ${id} AND status NOT IN ('pending', 'running') AND id NOT IN (${newest(KEEP_RUNS)}) AND NOT ${kept}`
            yield* sql`DELETE FROM automation_runs WHERE automation_id = ${id} AND status NOT IN ('pending', 'running') AND created_at < ${cutoff} AND id NOT IN (${newest(KEEP_RECENT)}) AND NOT ${kept}`
            yield* sql`UPDATE automation_runs SET payload = NULL WHERE automation_id = ${id} AND payload IS NOT NULL AND status NOT IN ('pending', 'running') AND id NOT IN
              (SELECT id FROM automation_runs WHERE automation_id = ${id} AND payload IS NOT NULL ORDER BY created_at DESC, rowid DESC LIMIT ${KEEP_PAYLOADS})`
          }
        }).pipe(Effect.orDie),

      seenDelivery: (automation: AutomationId, delivery: string, since: Timestamp) =>
        firstOf(
          idRows(
            sql`SELECT id FROM automation_runs WHERE automation_id = ${automation} AND delivery_id = ${delivery} AND created_at >= ${since}
              AND status IN ('pending', 'coalesced', 'running', 'ok') ORDER BY created_at LIMIT 1`,
          ),
        ).pipe(Effect.map((r) => r?.id ?? null)),
      pendingBatch: (automation: AutomationId, key: string) =>
        firstOf(
          idRows(sql`SELECT id FROM automation_runs WHERE automation_id = ${automation} AND status = 'pending' AND COALESCE(batch_key, '') = ${key} LIMIT 1`),
        ).pipe(Effect.map((r) => r?.id ?? null)),
      joinBatch: (batch: string, payload: string, delivery: string | null, event: string | null) =>
        sql`UPDATE automation_runs SET count = count + 1, payload = ${payload}, delivery_id = COALESCE(delivery_id, ${delivery}), event = ${event}
          WHERE id = ${batch}`.pipe(Effect.asVoid, Effect.orDie),
      pendingCount: (automation: AutomationId) =>
        Effect.map(
          countRows(sql`SELECT COUNT(*) AS n FROM automation_runs WHERE automation_id = ${automation} AND status = 'pending'`),
          (rows) => rows[0]?.n ?? 0,
        ),
      pendingDue: (at: Timestamp) => runRows(sql`SELECT ${run} FROM automation_runs WHERE status = 'pending' AND due_at <= ${at} ORDER BY due_at`),
      claimPending: (id: string, status: "running" | "skipped", detail: string | null, at: Timestamp) =>
        firstOf(
          runRows(
            sql`UPDATE automation_runs SET status = ${status}, detail = ${detail}, finished_at = ${status === "skipped" ? at : null}
              WHERE id = ${id} AND status = 'pending' RETURNING ${run}`,
          ),
        ),
      latestPayload: (automation: AutomationId) =>
        firstOf(
          payloadRows(
            sql`SELECT payload FROM automation_runs WHERE automation_id = ${automation} AND payload IS NOT NULL ORDER BY created_at DESC, rowid DESC LIMIT 1`,
          ),
        ).pipe(Effect.map((r) => r?.payload ?? null)),

      spent: (automation: AutomationId, since: Timestamp | null) =>
        firstOf(
          costRows(
            since === null
              ? sql`SELECT ${cost} WHERE r.automation_id = ${automation}`
              : sql`SELECT ${cost} WHERE r.automation_id = ${automation} AND r.created_at >= ${since}`,
          ),
        ).pipe(Effect.map((r) => r?.cost ?? 0)),
      shareSoFar: (id: string) =>
        firstOf(
          costRows(
            sql`SELECT x.cost_usd / (SELECT COUNT(*) FROM automation_runs y WHERE y.agent_run_id = x.id) AS cost
              FROM automation_runs r JOIN runs x ON x.id = r.agent_run_id WHERE r.id = ${id}`,
          ),
        ).pipe(Effect.map((r) => r?.cost ?? null)),
      stillRunning: (automation: AutomationId) =>
        firstOf(
          idRows(
            sql`SELECT t.id AS id FROM automation_runs r JOIN tasks t ON t.id = r.task_id
              WHERE r.automation_id = ${automation} AND t.task_type = 'routine' AND (t.running = 1 OR t.waiting = 1) ORDER BY r.created_at DESC LIMIT 1`,
          ),
        ).pipe(Effect.map((r) => (r === null ? null : TaskId.make(r.id)))),
      runOfTask: (task: TaskId) =>
        firstOf(runRows(sql`SELECT ${run} FROM automation_runs WHERE task_id = ${task} ORDER BY created_at DESC, rowid DESC LIMIT 1`)),
      agentRunEnded: (agentRun: string) =>
        Effect.gen(function* () {
          yield* sql`UPDATE automation_runs SET cost_usd = (SELECT cost_usd FROM runs WHERE id = ${agentRun})
            / (SELECT COUNT(*) FROM automation_runs WHERE agent_run_id = ${agentRun}) WHERE agent_run_id = ${agentRun}`
          return (yield* automationIdRows(sql`SELECT DISTINCT automation_id FROM automation_runs WHERE agent_run_id = ${agentRun}`)).map((r) => r.automation_id)
        }).pipe(Effect.orDie),
      oldRoutineThreads: (cutoff: Timestamp) =>
        idRows(sql`SELECT id FROM tasks WHERE task_type = 'routine' AND running = 0 AND waiting = 0 AND last_activity_at < ${cutoff} ORDER BY created_at`).pipe(
          Effect.map((rows) => rows.map((r) => TaskId.make(r.id))),
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(AutomationRepo, AutomationRepo.make)
}
