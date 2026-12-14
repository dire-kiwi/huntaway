import type { Option } from "effect"
import { Context, Effect, Layer, Schema } from "effect"
import { AgentConfigId, PermissionMode, ProfileId, ProjectId, Reviewer, StatusScripts, TaskId, Timestamp, WatchPullRequests } from "@huntaway/contracts"
import type { Project } from "@huntaway/contracts"
import {
  Bit,
  countOf,
  encodeColumns,
  exec,
  firstField,
  firstRow,
  idList,
  JsonColumn,
  NullableBit,
  NullableJsonColumn,
  NullableText,
  NullableTime,
  rowsOf,
} from "../platform/columns.ts"
import { Db } from "../platform/Db.ts"

export const ProjectRow = Schema.Struct({
  id: ProjectId,
  profile_id: ProfileId,
  name: Schema.String,
  key: Schema.String,
  former_keys: JsonColumn(Schema.Array(Schema.String), []),
  repo_path: Schema.String,
  scratch_path: Schema.String,
  worktrees_root: Schema.String,
  base_branch: NullableText,
  setup_script: Schema.String,
  teardown_script: Schema.String,
  copy_files: Schema.String,
  link_folders: Schema.String,
  status_script: Schema.String,
  status_scripts: JsonColumn(StatusScripts, {}),
  use_worktrees: Bit,
  is_git: Bit,
  has_commits: Bit,
  setup_task_id: Schema.NullOr(TaskId),
  permission_mode: Schema.NullOr(PermissionMode),
  model: NullableText,
  output_style: NullableText,
  unlimited_agent_messages: Bit,
  claude_config_ids: NullableJsonColumn(Schema.Array(AgentConfigId)),
  auto_review: Bit,
  done_when_merged: Bit,
  use_workflows: Bit,
  pull_requests: Bit,
  review_rounds: Schema.Int,
  reviewers: JsonColumn(Schema.Array(Reviewer), []),
  auto_summary: Bit,
  summarizers: JsonColumn(Schema.Array(Reviewer), []),
  merge_approval: NullableBit,
  require_pr_approval: NullableBit,
  start_prompt: NullableText,
  review_prompt: NullableText,
  merge_prompt: NullableText,
  group_name: NullableText,
  archived_at: NullableTime,
  github_account: NullableText,
  watch_pull_requests: WatchPullRequests,
  pr_preview_url: NullableText,
  created_at: Timestamp,
})

const COLUMNS = Object.keys(ProjectRow.fields).join(", ")
const readRows = rowsOf(ProjectRow)
const readOne = firstRow(ProjectRow)
const readIds = idList(ProjectId)

type Writable = Omit<Project, "id" | "created_at" | "reviewers" | "summarizers" | "claude_config_ids"> & {
  readonly reviewers: ReadonlyArray<Reviewer> | null
  readonly summarizers: ReadonlyArray<Reviewer> | null
  readonly claude_config_ids: ReadonlyArray<AgentConfigId> | null
  readonly repo_root: string | null
}
export type ProjectColumns = { readonly [K in keyof Writable]?: Writable[K] | undefined }

export class ProjectRepo extends Context.Service<ProjectRepo>()("huntaway-server/projects/ProjectRepo", {
  make: Effect.gen(function* () {
    const { sql } = yield* Db
    return {
      list: (profileId: ProfileId): Effect.Effect<ReadonlyArray<Project>> =>
        readRows(sql.unsafe(`SELECT ${COLUMNS} FROM projects WHERE profile_id = ? ORDER BY name COLLATE NOCASE, rowid`, [profileId])),
      get: (id: ProjectId): Effect.Effect<Option.Option<Project>> => readOne(sql.unsafe(`SELECT ${COLUMNS} FROM projects WHERE id = ?`, [id])),
      insert: (id: ProjectId, createdAt: Timestamp, columns: ProjectColumns) =>
        Effect.flatMap(encodeColumns({ ...columns, id, created_at: createdAt }), (row) => exec(sql`INSERT INTO projects ${sql.insert(row)}`)),
      update: (id: ProjectId, columns: ProjectColumns) =>
        Effect.flatMap(encodeColumns(columns), (row) =>
          Object.keys(row).length === 0 ? Effect.void : exec(sql`UPDATE projects SET ${sql.update(row)} WHERE id = ${id}`),
        ),
      running: (id: ProjectId) => countOf(sql`SELECT COUNT(*) AS n FROM tasks WHERE (project_id = ${id} OR assistant_project_id = ${id}) AND running = 1`),
      nextNumber: (id: ProjectId) =>
        Effect.map(firstField("n")(sql<{ readonly n: number }>`SELECT next_number AS n FROM projects WHERE id = ${id}`), (n) => n ?? 1),
      delete: (id: ProjectId) =>
        Effect.gen(function* () {
          yield* sql`DELETE FROM tasks WHERE project_id = ${id} AND kind = 'review'`
          yield* sql`DELETE FROM tasks WHERE project_id = ${id}`
          yield* sql`DELETE FROM tasks WHERE assistant_project_id = ${id}`
          yield* sql`DELETE FROM projects WHERE id = ${id}`
        }).pipe(Effect.orDie),
      repoRoot: (id: ProjectId) => firstField("repo_root")(sql<{ readonly repo_root: string | null }>`SELECT repo_root FROM projects WHERE id = ${id}`),
      folders: sql<{ readonly id: ProjectId; readonly name: string; readonly repo_path: string }>`SELECT id, name, repo_path FROM projects`.pipe(Effect.orDie),
      unrecorded: sql<{ readonly id: ProjectId; readonly repo_path: string; readonly repo_root: string | null }>`
        SELECT id, repo_path, repo_root FROM projects WHERE repo_root IS NULL OR repo_root IN ('', 'git')`.pipe(Effect.orDie),
      recordRoot: (id: ProjectId, repoPath: string, root: string) =>
        exec(sql`UPDATE projects SET repo_root = ${root} WHERE id = ${id} AND repo_path = ${repoPath}`),
      unready: readIds(sql`SELECT id FROM projects WHERE use_worktrees = 1 AND (is_git = 0 OR has_commits = 0) AND archived_at IS NULL`),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}

export type ProjectRepoShape = (typeof ProjectRepo)["Service"]
