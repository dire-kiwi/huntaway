import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { migration } from "../src/platform/migration.ts"

// HE-148: the images agents generated, each project's gallery (docs/plan/07-agents.md, Generated images). `id` is the
// image's attachment, whose file it is. An image stays in the gallery when the task that generated it is deleted.
export default migration({
  run: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    yield* sql`CREATE TABLE project_images (
      id TEXT PRIMARY KEY,
      project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
      task_id TEXT REFERENCES tasks(id) ON DELETE SET NULL,
      attached INTEGER NOT NULL,
      title TEXT NOT NULL,
      prompt TEXT NOT NULL,
      aspect_ratio TEXT,
      name TEXT NOT NULL,
      size INTEGER NOT NULL,
      created_at TEXT NOT NULL
    ) STRICT`
    yield* sql`CREATE INDEX project_images_project ON project_images (project_id, created_at)`
    yield* sql`CREATE INDEX project_images_task ON project_images (task_id)`
  }),
})
