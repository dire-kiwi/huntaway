import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { migration } from "../src/platform/migration.ts"

// Learning (HE-127; docs/plan/16-learning.md): a project's subjects, each with its objectives and the record of every
// question asked on it, and on `tasks` the subject a learning thread is for. Levels aren't stored: the board works them
// out from the questions (`learning/decide.ts`), so the rule's numbers can change without touching a row.
export default migration({
  run: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    yield* sql`CREATE TABLE learning_subjects (
      id TEXT PRIMARY KEY,
      profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
      project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
      name TEXT NOT NULL,
      scope TEXT NOT NULL DEFAULT '',
      guide TEXT,
      task_id TEXT,
      commit_sha TEXT,
      status TEXT NOT NULL DEFAULT 'learning',
      known_at TEXT,
      created_at TEXT NOT NULL,
      updated_at TEXT NOT NULL
    ) STRICT`
    yield* sql`CREATE UNIQUE INDEX learning_subjects_name ON learning_subjects(profile_id, project_id, name COLLATE NOCASE)`
    yield* sql`CREATE INDEX learning_subjects_project ON learning_subjects(project_id)`
    yield* sql`CREATE TABLE learning_objectives (
      id TEXT PRIMARY KEY,
      subject_id TEXT NOT NULL REFERENCES learning_subjects(id) ON DELETE CASCADE,
      number INTEGER NOT NULL,
      text TEXT NOT NULL,
      core INTEGER NOT NULL DEFAULT 1,
      refs TEXT NOT NULL DEFAULT '[]',
      kinds TEXT NOT NULL DEFAULT '[]',
      check_command TEXT,
      retired INTEGER NOT NULL DEFAULT 0,
      created_at TEXT NOT NULL,
      updated_at TEXT NOT NULL,
      UNIQUE (subject_id, number)
    ) STRICT`
    yield* sql`CREATE TABLE learning_questions (
      id TEXT PRIMARY KEY,
      subject_id TEXT NOT NULL REFERENCES learning_subjects(id) ON DELETE CASCADE,
      number INTEGER NOT NULL,
      objectives TEXT NOT NULL DEFAULT '[]',
      kind TEXT NOT NULL,
      final INTEGER NOT NULL DEFAULT 0,
      prompt TEXT NOT NULL,
      options TEXT,
      starter TEXT,
      language TEXT,
      expected TEXT NOT NULL,
      check_command TEXT,
      commit_sha TEXT,
      request_id TEXT,
      asked_at TEXT NOT NULL,
      answer TEXT,
      answered_at TEXT,
      mark TEXT,
      hinted INTEGER NOT NULL DEFAULT 0,
      feedback TEXT,
      marked_at TEXT,
      UNIQUE (subject_id, number)
    ) STRICT`
    yield* sql`ALTER TABLE tasks ADD COLUMN learning_subject_id TEXT`
    yield* sql`CREATE INDEX tasks_learning_subject ON tasks(learning_subject_id) WHERE learning_subject_id IS NOT NULL`
  }),
})
