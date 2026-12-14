import { Context, Effect, Layer, Result, Schema } from "effect"
import type { AgentConfigId, ProfileId, ProjectId, RunId, TaskId, Timestamp } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"

export interface NewThread {
  readonly profile_id: ProfileId
  readonly project_id: ProjectId
  readonly parent_id: TaskId
  readonly task_type: "summary" | "workflow" | null
  readonly title: string
  readonly description: string
  readonly model: string | null
  readonly effort: string | null
  readonly claude_config_id: AgentConfigId | null
}

export interface StatRow {
  readonly task_id: TaskId
  readonly thread_id: TaskId
  readonly round: Timestamp
  readonly run_id: RunId
  readonly verdict: "pass" | "issues"
  readonly serious: number
  readonly minor: number | null
  readonly minor_noted: boolean
  readonly label: string | null
}

const jsonText = Schema.encodeResult(Schema.fromJsonString(Schema.Array(Schema.String)))
const decodeFound = Schema.decodeUnknownEffect(Schema.Array(Schema.Struct({ found: Schema.Finite })))
const found = (rows: ReadonlyArray<unknown>) => Effect.map(decodeFound(rows), (r) => (r[0]?.found ?? 0) > 0)
const blank = (s: string | null | undefined) => s?.trim() || null

export type ReviewRepoShape = Context.Service.Shape<typeof ReviewRepo>

export class ReviewRepo extends Context.Service<ReviewRepo>()("huntaway-server/review/ReviewRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db

    const workEffort = (task: TaskId, at: Timestamp) =>
      Effect.gen(function* () {
        const run = (yield* sql<{ readonly effort: string }>`
          SELECT effort FROM runs WHERE task_id = ${task} AND kind = 'prompt' AND effort IS NOT NULL AND created_at < ${at}
          ORDER BY created_at DESC, seq DESC LIMIT 1`)[0]
        if (run !== undefined) return blank(run.effort)
        const own = blank((yield* sql<{ readonly effort: string | null }>`SELECT effort FROM tasks WHERE id = ${task}`)[0]?.effort)
        if (own !== null) return own
        return blank((yield* sql<{ readonly value: string }>`SELECT value FROM settings WHERE key = 'default_effort'`)[0]?.value)
      }).pipe(Effect.orDie)

    return {
      insertThread: (id: TaskId, row: NewThread, at: Timestamp) =>
        sql`INSERT INTO tasks ${sql.insert({
          id,
          ...row,
          kind: "review",
          status: "todo",
          use_worktree: 0,
          number: 0,
          last_activity_at: at,
          created_at: at,
          updated_at: at,
        })}`.pipe(Effect.asVoid, Effect.orDie),
      setSkills: (thread: TaskId, skills: ReadonlyArray<string>) =>
        (skills.length === 0
          ? sql`UPDATE thread_tools SET skills = '[]' WHERE task_id = ${thread}`
          : sql`INSERT INTO thread_tools (task_id, skills) VALUES (${thread}, ${Result.getOrElse(jsonText(skills), () => "[]")})
              ON CONFLICT(task_id) DO UPDATE SET skills = excluded.skills`
        ).pipe(Effect.asVoid, Effect.orDie),
      skills: (thread: TaskId) =>
        sql<{ readonly skills: string }>`SELECT skills FROM thread_tools WHERE task_id = ${thread}`.pipe(
          Effect.map((rows) => {
            const text = rows[0]?.skills
            if (text === undefined) return []
            const decoded = Schema.decodeOption(Schema.fromJsonString(Schema.Array(Schema.String)))(text)
            return decoded._tag === "Some" ? decoded.value : []
          }),
          Effect.orDie,
        ),
      addStat: (row: StatRow, at: Timestamp) =>
        Effect.gen(function* () {
          yield* sql`DELETE FROM review_stats WHERE thread_id = ${row.thread_id} AND run_id = ${row.run_id}`
          const effort = yield* workEffort(row.task_id, at)
          yield* sql`INSERT INTO review_stats ${sql.insert({
            ...row,
            at,
            minor_noted: row.minor_noted ? 1 : 0,
            label: row.label === "" ? null : row.label,
            effort,
          })}`
          return effort
        }).pipe(Effect.orDie),
      workEffort,
      runAfter: (thread: TaskId, run: RunId, after: RunId | undefined) =>
        after === undefined
          ? Effect.succeed(true)
          : sql`SELECT EXISTS(SELECT 1 FROM runs WHERE id = ${run} AND task_id = ${thread}
              AND seq > COALESCE((SELECT seq FROM runs WHERE id = ${after}), -1)) AS found`.pipe(Effect.flatMap(found), Effect.orDie),
      latestRun: (thread: TaskId) =>
        sql<{ readonly id: RunId }>`SELECT id FROM runs WHERE task_id = ${thread} ORDER BY seq DESC LIMIT 1`.pipe(
          Effect.map((rows) => rows[0]?.id ?? null),
          Effect.orDie,
        ),
      laterRun: (task: TaskId, after: RunId | null) =>
        sql`SELECT EXISTS(SELECT 1 FROM runs WHERE task_id = ${task}
              AND seq > COALESCE((SELECT seq FROM runs WHERE id = ${after ?? ""}), -1)) AS found`.pipe(Effect.flatMap(found), Effect.orDie),
      unsettled: sql<{ readonly id: TaskId }>`SELECT id FROM tasks WHERE json_extract(review, '$.state') = 'running'
          OR EXISTS (SELECT 1 FROM json_each(tasks.summaries) WHERE json_extract(value, '$.state') = 'running')
          ORDER BY created_at`.pipe(
        Effect.map((rows) => rows.map((r) => r.id)),
        Effect.orDie,
      ),
    }
  }),
}) {
  static readonly layer = Layer.effect(ReviewRepo, ReviewRepo.make)
}
