import { Context, Effect, Layer } from "effect"
import type { TaskId } from "@huntaway/contracts"
import { firstField } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"

const readConfigDir = firstField("config_dir")

export class RelocationRepo extends Context.Service<RelocationRepo>()("huntaway-server/git/RelocationRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    const tasks = yield* TaskRepo
    const ids = (rows: ReadonlyArray<{ readonly id: string }>) => tasks.getMany(rows.map((r) => r.id))
    return {
      threads: (project: string) =>
        sql<{ readonly id: string }>`SELECT id FROM tasks WHERE project_id = ${project} AND kind IN ('task', 'review') ORDER BY rowid`.pipe(
          Effect.orDie,
          Effect.flatMap(ids),
        ),
      inWorkDir: (dir: string) =>
        sql<{ readonly id: string }>`SELECT id FROM tasks WHERE work_dir = ${dir} ORDER BY rowid`.pipe(Effect.orDie, Effect.flatMap(ids)),
      sessionConfigDir: (task: TaskId, session: string) =>
        readConfigDir(
          sql<{ readonly config_dir: string | null }>`SELECT config_dir FROM runs WHERE task_id = ${task} AND session_id = ${session} ORDER BY seq LIMIT 1`,
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
