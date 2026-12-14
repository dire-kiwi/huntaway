import { Context, Effect, Layer, Schema } from "effect"
import type { TaskId, Timestamp } from "@huntaway/contracts"
import { countOf, exec, firstOrNull, rowsOf, toJson } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { Checkpoint } from "./checkpoints/model.ts"

const COLUMNS = "n, kind, sha, tree, head, before_n, run_id, turn, write_no, status, session, agent_at, stats, stale, created_at"
const readRows = rowsOf(Checkpoint)
const readFirst = firstOrNull(Checkpoint)
const readNums = rowsOf(Schema.Struct({ n: Schema.Int }))

export class CheckpointRepo extends Context.Service<CheckpointRepo>()("huntaway-server/git/CheckpointRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    return {
      list: (task: TaskId) => readRows(sql.unsafe(`SELECT ${COLUMNS} FROM checkpoints WHERE task_id = ? ORDER BY n`, [task])),
      latest: (task: TaskId) => readFirst(sql.unsafe(`SELECT ${COLUMNS} FROM checkpoints WHERE task_id = ? AND stale = 0 ORDER BY n DESC LIMIT 1`, [task])),
      nextN: (task: TaskId) => countOf(sql`SELECT COALESCE(MAX(n), -1) + 1 AS n FROM checkpoints WHERE task_id = ${task}`),
      nextTurn: (task: TaskId) => countOf(sql`SELECT COALESCE(MAX(turn), 0) + 1 AS n FROM checkpoints WHERE task_id = ${task}`),
      insert: (task: TaskId, c: Checkpoint) =>
        Effect.gen(function* () {
          const stats = c.stats === null ? null : yield* toJson(c.stats)
          yield* sql`INSERT INTO checkpoints (task_id, n, kind, sha, tree, head, before_n, run_id, turn, write_no, status, session, agent_at, stats, stale, created_at)
            VALUES (${task}, ${c.n}, ${c.kind}, ${c.sha}, ${c.tree}, ${c.head}, ${c.before_n}, ${c.run_id}, ${c.turn}, ${c.write_no}, ${c.status}, ${c.session},
              ${c.agent_at}, ${stats}, ${c.stale}, ${c.created_at})`
        }).pipe(Effect.orDie),
      beyond: (task: TaskId, keep: number) =>
        Effect.map(readNums(sql`SELECT n FROM checkpoints WHERE task_id = ${task} ORDER BY n DESC LIMIT -1 OFFSET ${keep}`), (rows) => rows.map((r) => r.n)),
      remove: (task: TaskId, ns: ReadonlyArray<number>) =>
        Effect.forEach(ns, (n) => sql`DELETE FROM checkpoints WHERE task_id = ${task} AND n = ${n}`, { concurrency: 1, discard: true }).pipe(Effect.orDie),
      removeAll: (task: TaskId) => exec(sql`DELETE FROM checkpoints WHERE task_id = ${task}`),
      markStale: (task: TaskId, after: number, level: 1 | 2, except: number) =>
        exec(sql`UPDATE checkpoints SET stale = MAX(stale, ${level}) WHERE task_id = ${task} AND n > ${after} AND n <> ${except}`),
      publishedSince: (task: TaskId, since: Timestamp) =>
        Effect.map(
          countOf(
            sql`SELECT COUNT(*) AS n FROM mcp_calls WHERE task_id = ${task} AND tool = 'publish_document' AND status = 'done' AND error IS NULL AND created_at >= ${since}`,
          ),
          (n) => n > 0,
        ),
      createdTasksSince: (task: TaskId, since: Timestamp) =>
        Effect.map(countOf(sql`SELECT COUNT(*) AS n FROM tasks WHERE created_by = ${task} AND created_at >= ${since}`), (n) => n > 0),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
