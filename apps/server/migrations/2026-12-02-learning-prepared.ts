import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { migration } from "../src/platform/migration.ts"

// HE-134 (docs/plan/16-learning.md, "Two models"): the questions a subject's builder prepared and handed to the board
// (`quiz_prepare`), each with its answer key, until its thread asks one (`quiz_ask`'s `prepared`). So a prepared
// question's answer is never in what the builder returns to the thread, which a client is sent. One asked keeps its row,
// with the question it became, so `P<n>` is never used again.
export default migration({
  run: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    yield* sql`CREATE TABLE learning_prepared (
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
      question_id TEXT,
      created_at TEXT NOT NULL,
      UNIQUE (subject_id, number)
    ) STRICT`
  }),
})
