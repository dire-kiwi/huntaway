import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { migration } from "../src/platform/migration.ts"

// HE-135 (docs/plan/16-learning.md, Subjects): a learning subject needn't be of a project ("rocket engines" isn't one's),
// so `learning_subjects.project_id` may be null: the subject is then its profile's alone, and its thread is in no
// project. SQLite can't drop a NOT NULL, so the table is made again with its rows. Its name is still unique among its
// profile's subjects of the same project, and among those of no project (a unique index takes every NULL for
// different, so those have an index of their own).
export default migration({
  after: ["2026-11-30-learning-summary"],
  foreignKeys: false,
  run: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    yield* sql`CREATE TABLE learning_subjects_new (
      id TEXT PRIMARY KEY,
      profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
      project_id TEXT REFERENCES projects(id) ON DELETE CASCADE,
      name TEXT NOT NULL,
      scope TEXT NOT NULL DEFAULT '',
      guide TEXT,
      task_id TEXT,
      commit_sha TEXT,
      status TEXT NOT NULL DEFAULT 'learning',
      known_at TEXT,
      created_at TEXT NOT NULL,
      updated_at TEXT NOT NULL,
      summary TEXT
    ) STRICT`
    yield* sql`INSERT INTO learning_subjects_new
      (id, profile_id, project_id, name, scope, guide, task_id, commit_sha, status, known_at, created_at, updated_at, summary)
      SELECT id, profile_id, project_id, name, scope, guide, task_id, commit_sha, status, known_at, created_at, updated_at, summary
      FROM learning_subjects`
    yield* sql`DROP TABLE learning_subjects`
    yield* sql`ALTER TABLE learning_subjects_new RENAME TO learning_subjects`
    yield* sql`CREATE UNIQUE INDEX learning_subjects_name ON learning_subjects(profile_id, project_id, name COLLATE NOCASE)
      WHERE project_id IS NOT NULL`
    yield* sql`CREATE UNIQUE INDEX learning_subjects_name_no_project ON learning_subjects(profile_id, name COLLATE NOCASE)
      WHERE project_id IS NULL`
    yield* sql`CREATE INDEX learning_subjects_project ON learning_subjects(project_id)`
    yield* sql`CREATE INDEX learning_subjects_profile ON learning_subjects(profile_id)`
  }),
})
