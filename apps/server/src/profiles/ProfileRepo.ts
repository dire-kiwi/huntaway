import { Context, Effect, Layer, Redacted, Schema } from "effect"
import { AgentConfigId, Effort, LinkId, ProfileId, Reviewer, Timestamp } from "@huntaway/contracts"
import type { Profile, ProjectId, TaskId } from "@huntaway/contracts"
import { Bit, countOf, encodeColumns, exec, firstField, firstRow, JsonColumn, NullableText, rowsOf } from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"

export const ProfileRow = Schema.Struct({
  id: ProfileId,
  name: Schema.String,
  claude_config_ids: JsonColumn(Schema.Array(AgentConfigId), []),
  default_model: NullableText,
  default_output_style: NullableText,
  agent_access: JsonColumn(Schema.Array(Schema.String), []),
  github_account: NullableText,
  clone_dir: NullableText,
  asana_user: NullableText,
  asana_enabled: Bit,
  limit_wait: Bit,
  limit_switch: Bit,
  reviewers: JsonColumn(Schema.Array(Reviewer), []),
  summarizers: JsonColumn(Schema.Array(Reviewer), []),
  merge_approval: Bit,
  require_pr_approval: Bit,
  assistant_host: Schema.NullOr(LinkId),
  assistant_config_id: Schema.NullOr(AgentConfigId),
  assistant_model: NullableText,
  assistant_effort: Schema.NullOr(Effort),
  threads_config_id: Schema.NullOr(AgentConfigId),
  telemetry: Bit,
  telemetry_titles: Bit,
  tint: NullableText,
  created_at: Timestamp,
})

const COLUMNS = Object.keys(ProfileRow.fields).join(", ")
const readRows = rowsOf(ProfileRow)
const readOne = firstRow(ProfileRow)
const ids = <A>(rows: ReadonlyArray<{ readonly id: A }>) => rows.map((r) => r.id)

type Writable = Omit<Profile, "id" | "created_at" | "reviewers" | "summarizers"> & {
  readonly reviewers: ReadonlyArray<Reviewer> | null
  readonly summarizers: ReadonlyArray<Reviewer> | null
  readonly asana_token: string | null
}
export type ProfileColumns = { readonly [K in keyof Writable]?: Writable[K] | undefined }
export interface DeletedProfile {
  readonly projects: ReadonlyArray<ProjectId>
  readonly tasks: ReadonlyArray<TaskId>
}

export class ProfileRepo extends Context.Service<ProfileRepo>()("huntaway-server/profiles/ProfileRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    return {
      list: readRows(sql.unsafe(`SELECT ${COLUMNS} FROM profiles ORDER BY created_at, rowid`)),
      get: (id: ProfileId) => readOne(sql.unsafe(`SELECT ${COLUMNS} FROM profiles WHERE id = ?`, [id])),
      insert: (id: ProfileId, createdAt: Timestamp, columns: ProfileColumns) =>
        Effect.gen(function* () {
          yield* sql`INSERT INTO profiles ${sql.insert(yield* encodeColumns({ ...columns, id, created_at: createdAt }))}`
          if (columns.name !== undefined) yield* sql`DELETE FROM profile_former_names WHERE name = ${columns.name}`
        }).pipe(Effect.orDie),
      update: (id: ProfileId, columns: ProfileColumns) =>
        Effect.gen(function* () {
          const row = yield* encodeColumns(columns)
          if (Object.keys(row).length === 0) return
          yield* sql`UPDATE profiles SET ${sql.update(row)} WHERE id = ${id}`
          if (columns.name !== undefined) yield* sql`DELETE FROM profile_former_names WHERE name = ${columns.name}`
        }).pipe(Effect.orDie),
      asanaToken: (id: ProfileId) =>
        Effect.map(firstField("asana_token")(sql<{ readonly asana_token: string | null }>`SELECT asana_token FROM profiles WHERE id = ${id}`), (t) =>
          t === null ? null : Redacted.make(t),
        ),
      running: (id: ProfileId) => countOf(sql`SELECT COUNT(*) AS n FROM tasks WHERE profile_id = ${id} AND running = 1`),
      holds: (id: ProfileId) =>
        countOf(sql`SELECT
          (SELECT COUNT(*) FROM projects WHERE profile_id = ${id}) + (SELECT COUNT(*) FROM tasks WHERE profile_id = ${id})
          + (SELECT COUNT(*) FROM automations WHERE profile_id = ${id}) + (SELECT COUNT(*) FROM pens WHERE profile_id = ${id})
          + (SELECT COUNT(*) FROM docs WHERE profile_id = ${id}) + (SELECT COUNT(*) FROM doc_images WHERE profile_id = ${id})
          + (SELECT COUNT(*) FROM docs_site_connections WHERE profile_id = ${id}) AS n`),
      renamed: (id: ProfileId, from: string) =>
        exec(
          sql`INSERT INTO profile_former_names (name, profile_id) VALUES (${from}, ${id}) ON CONFLICT (name) DO UPDATE SET profile_id = excluded.profile_id`,
        ),
      formerly: (name: string) => firstField("id")(sql<{ readonly id: ProfileId }>`SELECT profile_id AS id FROM profile_former_names WHERE name = ${name}`),
      delete: (id: ProfileId): Effect.Effect<DeletedProfile> =>
        Effect.gen(function* () {
          const projects = ids(yield* sql<{ readonly id: ProjectId }>`SELECT id FROM projects WHERE profile_id = ${id}`)
          const tasks = ids(yield* sql<{ readonly id: TaskId }>`SELECT id FROM tasks WHERE profile_id = ${id} AND project_id IS NULL AND kind = 'task'`)
          yield* sql`DELETE FROM tasks WHERE profile_id = ${id} AND kind = 'review'`
          yield* sql`DELETE FROM tasks WHERE profile_id = ${id}`
          yield* sql`DELETE FROM projects WHERE profile_id = ${id}`
          yield* sql`DELETE FROM profiles WHERE id = ${id}`
          return { projects, tasks }
        }).pipe(Effect.orDie),
      usedPaths: sql<{ readonly p: string }>`
        SELECT repo_path AS p FROM projects UNION SELECT scratch_path FROM projects UNION SELECT worktrees_root FROM projects
        UNION SELECT worktree_path FROM tasks WHERE worktree_path IS NOT NULL UNION SELECT work_dir FROM tasks WHERE work_dir IS NOT NULL`.pipe(
        Effect.map((rows) => rows.map((r) => r.p)),
        Effect.orDie,
      ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}

export type ProfileRepoShape = (typeof ProfileRepo)["Service"]
