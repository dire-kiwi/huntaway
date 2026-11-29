import { Effect } from "effect"
import { SqlClient } from "effect/sql"
import { migration } from "../src/platform/migration.ts"

// A subject's guide on the board (HE-137; docs/plan/16-learning.md, "The guide"): its pages as its agent published them
// (`guide_publish`, from the thread's folder), and the questions asked on them with their answers. `guide_at` on the
// subject says when it was last published. Guides were Docs documents before: `guide` still names one a subject refers to.
// After HE-135's migration, which makes `learning_subjects` again from a list of its columns (and so would leave
// `guide_at` out, and the new tables pointing at a table that was dropped).
export default migration({
  after: ["2026-12-01-learning-without-project"],
  run: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    yield* sql`ALTER TABLE learning_subjects ADD COLUMN guide_at TEXT`
    // The number of the last question asked on its guide (`C<n>`): it only grows, so a question deleted leaves its
    // number unused, and an answer the agent gives it later can't land under another.
    yield* sql`ALTER TABLE learning_subjects ADD COLUMN guide_comment_seq INTEGER NOT NULL DEFAULT 0`
    yield* sql`CREATE TABLE learning_guide_pages (
      subject_id TEXT NOT NULL REFERENCES learning_subjects(id) ON DELETE CASCADE,
      path TEXT NOT NULL,
      title TEXT NOT NULL,
      position INTEGER NOT NULL,
      content TEXT NOT NULL,
      updated_at TEXT NOT NULL,
      PRIMARY KEY (subject_id, path)
    ) STRICT`
    yield* sql`CREATE TABLE learning_guide_comments (
      id TEXT PRIMARY KEY,
      subject_id TEXT NOT NULL REFERENCES learning_subjects(id) ON DELETE CASCADE,
      number INTEGER NOT NULL,
      page TEXT NOT NULL,
      quote TEXT NOT NULL DEFAULT '',
      anchor TEXT NOT NULL DEFAULT '{}',
      messages TEXT NOT NULL DEFAULT '[]',
      resolved INTEGER NOT NULL DEFAULT 0,
      created_at TEXT NOT NULL,
      updated_at TEXT NOT NULL,
      UNIQUE (subject_id, number)
    ) STRICT`
  }),
})
