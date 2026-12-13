import { Context, Effect, Layer } from "effect"
import type { ProfileId, TaskId, Timestamp } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"

export class FanoutRepo extends Context.Service<FanoutRepo>()("huntaway-server/review/FanoutRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    return {
      siblings: (profile: ProfileId, fanout: string) =>
        sql<{ readonly id: TaskId }>`SELECT id FROM tasks WHERE profile_id = ${profile} AND fanout_id = ${fanout} AND kind = 'task'
          ORDER BY created_at, number`.pipe(
          Effect.map((rows) => rows.map((r) => r.id)),
          Effect.orDie,
        ),
      runTime: (task: TaskId, now: Timestamp) =>
        sql<{ readonly secs: number; readonly runs: number }>`SELECT
            COALESCE(SUM(MAX(0, julianday(COALESCE(ended_at, ${now})) - julianday(created_at))), 0) * 86400 AS secs, COUNT(*) AS runs
          FROM runs WHERE task_id = ${task}`.pipe(
          Effect.map((rows) => ({ secs: rows[0]?.secs ?? 0, runs: rows[0]?.runs ?? 0 })),
          Effect.orDie,
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(FanoutRepo, FanoutRepo.make)
}
