import { Context, Effect, Layer, Option, Schema } from "effect"
import { SqlSchema } from "effect/sql"
import { RunId, TaskId } from "@huntaway/contracts"
import type { Timestamp } from "@huntaway/contracts"
import { encodeColumns } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Run } from "./Run.ts"
import type { RunKind, RunPhase, StopState } from "./Run.ts"

const COLUMNS = Object.keys(Run.fields)
  .map((name) => (name === "phase" ? "status AS phase" : name))
  .join(", ")

export interface RunColumns {
  readonly stop?: StopState | undefined
  readonly stop_id?: string | null | undefined
  readonly between_turns?: boolean | undefined
  readonly saw_result?: boolean | undefined
  readonly result_error?: string | null | undefined
  readonly attention?: string | null | undefined
  readonly finished?: boolean | undefined
  readonly session_id?: string | null | undefined
  readonly config_dir?: string | null | undefined
  readonly effort?: string | null | undefined
  readonly board_tools?: boolean | undefined
  readonly code_mode?: boolean | undefined
  readonly agent_at?: string | null | undefined
  readonly write_no?: number | null | undefined
  readonly turn_start_tokens?: number | null | undefined
  readonly turn_tokens?: number | null | undefined
  readonly out_offset?: number | undefined
  readonly hops?: number | undefined
}

interface Found {
  readonly found: number
}
const found = (rows: ReadonlyArray<Found>) => (rows[0]?.found ?? 0) !== 0

export interface NewRun {
  readonly id: RunId
  readonly task_id: TaskId
  readonly kind: RunKind
  readonly hops?: number | undefined
  readonly created_at: Timestamp
}

export class RunRepo extends Context.Service<RunRepo>()("huntaway-server/runs/RunRepo", {
  make: Effect.gen(function* () {
    const { sql, tx } = yield* Db
    const findOne = SqlSchema.findOneOption({ Request: RunId, Result: Run, execute: (id) => sql.unsafe(`SELECT ${COLUMNS} FROM runs WHERE id = ?`, [id]) })
    const findActive = SqlSchema.findAll({
      Request: Schema.Void,
      Result: Run,
      execute: () => sql.unsafe(`SELECT ${COLUMNS} FROM runs WHERE status != 'exited' ORDER BY seq`),
    })
    const findLatest = SqlSchema.findOneOption({
      Request: Schema.Struct({ task: TaskId, kind: Schema.NullOr(Schema.String) }),
      Result: Run,
      execute: ({ task, kind }) =>
        sql.unsafe(`SELECT ${COLUMNS} FROM runs WHERE task_id = ? AND (? IS NULL OR kind = ?) ORDER BY seq DESC LIMIT 1`, [task, kind, kind]),
    })

    const get = (id: RunId) => findOne(id).pipe(Effect.orDie)

    const firstOfSession = (task: TaskId, session: string) =>
      sql<{ readonly config_dir: string | null; readonly board_tools: number; readonly code_mode: number }>`
        SELECT config_dir, board_tools, code_mode FROM runs WHERE task_id = ${task} AND session_id = ${session} ORDER BY seq LIMIT 1`.pipe(
        Effect.map((rows) => Option.fromNullishOr(rows[0])),
        Effect.orDie,
      )

    const update = (run: RunId, columns: RunColumns) =>
      Effect.gen(function* () {
        const row = yield* encodeColumns({ ...columns })
        if (Object.keys(row).length === 0) return
        yield* sql`UPDATE runs SET ${sql.update(row)} WHERE id = ${run}`
      }).pipe(Effect.orDie)

    return {
      insert: (run: NewRun) =>
        Effect.gen(function* () {
          yield* sql`INSERT INTO runs (id, task_id, kind, status, hops, created_at)
            VALUES (${run.id}, ${run.task_id}, ${run.kind}, 'preparing', ${run.hops ?? 0}, ${run.created_at})`
          const row = yield* get(run.id)
          if (Option.isNone(row)) return yield* Effect.die(`run ${run.id} was not inserted`)
          return row.value
        }).pipe(Effect.orDie),
      get,
      active: findActive(undefined).pipe(Effect.orDie),
      hasActive: (task: TaskId) =>
        sql<Found>`SELECT EXISTS(SELECT 1 FROM runs WHERE task_id = ${task} AND status != 'exited') AS found`.pipe(Effect.map(found), Effect.orDie),
      latest: (task: TaskId, kind?: RunKind) => findLatest({ task, kind: kind ?? null }).pipe(Effect.orDie),
      laterThan: (run: Run) =>
        sql<Found>`SELECT EXISTS(SELECT 1 FROM runs WHERE task_id = ${run.task_id} AND seq > ${run.seq}) AS found`.pipe(Effect.map(found), Effect.orDie),
      sessionConfigDir: (task: TaskId, session: string) =>
        firstOfSession(task, session).pipe(Effect.map(Option.flatMap((row) => Option.fromNullishOr(row.config_dir)))),
      sessionStartedBy: (task: TaskId, session: string) =>
        sql<{ readonly id: RunId }>`SELECT id FROM runs WHERE task_id = ${task} AND session_id = ${session} ORDER BY seq LIMIT 1`.pipe(
          Effect.map((rows) => Option.fromNullishOr(rows[0]?.id)),
          Effect.orDie,
        ),
      sessionCodeMode: (task: TaskId, session: string) =>
        firstOfSession(task, session).pipe(Effect.map(Option.match({ onNone: () => false, onSome: (row) => row.code_mode === 1 }))),
      sessionBoardTools: (task: TaskId, session: string) =>
        firstOfSession(task, session).pipe(Effect.map(Option.match({ onNone: () => false, onSome: (row) => row.board_tools === 1 }))),
      addCost: (run: RunId, session: string | null, total: number, counted: boolean) =>
        tx(
          Effect.gen(function* () {
            const rows = yield* sql<{ readonly session_cost: number }>`
              SELECT o.session_cost FROM runs r JOIN runs o ON o.task_id = r.task_id AND o.seq <= r.seq
              WHERE r.id = ${run} AND o.session_cost IS NOT NULL AND (o.session_id = ${session} OR (o.id = r.id AND ${session} IS NULL))
              ORDER BY o.seq DESC LIMIT 1`
            const before = rows[0]?.session_cost
            if (before !== undefined && before > total && !counted) return 0
            const cost = before !== undefined && before <= total ? total - before : total
            yield* sql`UPDATE runs SET cost_usd = cost_usd + ${cost}, session_id = COALESCE(${session}, session_id), session_cost = ${total} WHERE id = ${run}`
            return cost
          }),
        ).pipe(Effect.orDie),
      saveOffset: (run: RunId, offset: number, columns?: RunColumns) =>
        columns === undefined
          ? sql`UPDATE runs SET out_offset = ${offset} WHERE id = ${run}`.pipe(Effect.as(offset), Effect.orDie)
          : Effect.as(update(run, { ...columns, out_offset: offset }), offset),
      setPhase: (run: RunId, phase: RunPhase) => sql`UPDATE runs SET status = ${phase} WHERE id = ${run}`.pipe(Effect.asVoid, Effect.orDie),
      update,
      idleSessions: (idleSince: Timestamp, notBefore: Timestamp) =>
        sql<{ readonly id: TaskId }>`SELECT t.id FROM tasks t JOIN runs r ON r.id = (SELECT id FROM runs WHERE task_id = t.id ORDER BY seq DESC LIMIT 1)
          WHERE t.session_id IS NOT NULL AND t.running = 0 AND t.status != 'done' AND t.last_activity_at <= ${idleSince}
            AND NOT (t.merging = 1 AND t.status = 'ready_for_merge')
            AND (t.review IS NULL OR json_extract(t.review, '$.state') IS NOT 'running')
            AND (t.project_id IS NULL OR t.project_id NOT IN (SELECT id FROM projects WHERE archived_at IS NOT NULL))
            AND r.kind = 'prompt' AND r.status = 'exited' AND r.ended_at <= ${idleSince} AND r.ended_at > ${notBefore}`.pipe(
          Effect.map((rows) => rows.map((r) => r.id)),
          Effect.orDie,
        ),
      idleRunning: sql<{ readonly id: TaskId }>`SELECT t.id FROM tasks t WHERE t.running = 1
        AND NOT EXISTS (SELECT 1 FROM runs r WHERE r.task_id = t.id AND r.status != 'exited') ORDER BY t.created_at`.pipe(
        Effect.map((rows) => rows.map((r) => r.id)),
        Effect.orDie,
      ),
      startTurn: (run: RunId) =>
        sql<{ readonly id: string }>`UPDATE runs SET between_turns = 0 WHERE id = ${run} AND between_turns = 1 AND status != 'exited' RETURNING id`.pipe(
          Effect.map((rows) => rows.length > 0),
          Effect.orDie,
        ),
      end: (run: RunId, at: Timestamp) =>
        sql<{ readonly id: string }>`UPDATE runs SET status = 'exited', ended_at = ${at} WHERE id = ${run} AND status != 'exited' RETURNING id`.pipe(
          Effect.map((rows) => rows.length > 0),
          Effect.orDie,
        ),
      chargeAutomationRuns: (run: RunId, automationRuns: ReadonlyArray<string>) =>
        automationRuns.length === 0
          ? Effect.void
          : sql`UPDATE automation_runs SET agent_run_id = ${run} WHERE ${sql.in("id", automationRuns)}`.pipe(Effect.asVoid, Effect.orDie),
      grant: (run: RunId, task: TaskId) => sql`INSERT OR IGNORE INTO run_grants (run_id, task_id) VALUES (${run}, ${task})`.pipe(Effect.asVoid, Effect.orDie),
      granted: (run: RunId) =>
        sql<{ readonly task_id: TaskId }>`SELECT task_id FROM run_grants WHERE run_id = ${run} ORDER BY rowid`.pipe(
          Effect.map((rows) => rows.map((r) => r.task_id)),
          Effect.orDie,
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
