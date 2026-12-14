import { Context, Effect, Layer, Schema } from "effect"
import { SqlClient } from "effect/sql"
import { AnalyticsProject, AnalyticsTask, ContextStat, UsageRow } from "@huntaway/contracts"
import type { ProfileId } from "@huntaway/contracts"
import { Bit, countOf, firstOrNull, idList, NullableText, rowsOf } from "../platform/columns.ts"

const OWNER = "COALESCE(CASE WHEN t.kind = 'review' THEN t.parent_id END, t.id)"
const NullInt = Schema.NullOr(Schema.Int)

const readOwners = rowsOf(Schema.Struct({ id: Schema.String, owner: Schema.String }))
const readRunSpans = rowsOf(Schema.Struct({ task_id: Schema.String, kind: Schema.String, started_at: Schema.String, ended_at: NullableText }))
const readTask = firstOrNull(AnalyticsTask)
const readProjects = rowsOf(AnalyticsProject)
const readContextStats = rowsOf(ContextStat)
const readUsage = rowsOf(Schema.Struct({ ...UsageRow.fields, estimated: Bit }))
const readReviewStats = rowsOf(
  Schema.Struct({
    task_id: Schema.String,
    thread_id: Schema.String,
    at: Schema.String,
    verdict: Schema.String,
    serious: Schema.Int,
    minor: NullInt,
    minor_noted: Bit,
    label: NullableText,
    run_id: NullableText,
    round: Schema.String,
    effort: NullableText,
  }),
)
const readRounds = rowsOf(Schema.Struct({ round: Schema.String, verdict: Schema.String, serious: Schema.Int }))
const readFollowUps = rowsOf(Schema.Struct({ task_id: Schema.String, created_by: Schema.String, at: Schema.String }))
const readTaskExtra = firstOrNull(Schema.Struct({ parent_id: NullableText, task_type: NullableText, group_name: NullableText, model: NullableText }))
const readModel = firstOrNull(Schema.Struct({ model: NullableText }))
const readId = firstOrNull(Schema.Struct({ id: Schema.String }))
const readPaths = idList(Schema.String)
const readProfileRuns = rowsOf(Schema.Struct({ id: Schema.String, project_id: NullableText }))

export const DiskProjectRow = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  key: Schema.String,
  repo_path: Schema.String,
  scratch_path: Schema.String,
  worktrees_root: Schema.String,
})
export type DiskProjectRow = typeof DiskProjectRow.Type
const readDiskProjects = rowsOf(DiskProjectRow)

export const WorktreeRow = Schema.Struct({
  id: Schema.String,
  kind: Schema.String,
  number: Schema.Int,
  title: Schema.String,
  status: Schema.String,
  path: Schema.String,
})
export type WorktreeRow = typeof WorktreeRow.Type
const readWorktrees = rowsOf(WorktreeRow)

export class AnalyticsRepo extends Context.Service<AnalyticsRepo>()("huntaway-server/analytics/AnalyticsRepo", {
  make: Effect.gen(function* () {
    const sql = yield* SqlClient.SqlClient
    const modelOf = (statement: ReturnType<typeof sql.unsafe>) => Effect.map(readModel(statement), (r) => r?.model ?? null)
    return {
      profileExists: (id: ProfileId) => Effect.map(readId(sql`SELECT id FROM profiles WHERE id = ${id}`), (r) => r !== null),
      owners: (p: ProfileId) => readOwners(sql.unsafe(`SELECT t.id, ${OWNER} AS owner FROM tasks t WHERE t.profile_id = ?`, [p])),
      runSpans: (p: ProfileId, from: string, to: string) =>
        readRunSpans(
          sql.unsafe(
            `SELECT ${OWNER} AS task_id, r.kind, r.created_at AS started_at, r.ended_at FROM runs r JOIN tasks t ON t.id = r.task_id
              WHERE t.profile_id = ? AND r.created_at < ? AND (r.ended_at IS NULL OR r.ended_at > ?) ORDER BY r.created_at`,
            [p, to, from],
          ),
        ),
      task: (id: string) => readTask(sql`SELECT id, project_id, kind, number, title, status FROM tasks WHERE id = ${id}`),
      projects: (p: ProfileId) => readProjects(sql`SELECT id, name, key FROM projects WHERE profile_id = ${p} ORDER BY created_at`),
      contextStats: (p: ProfileId, from: string, to: string) =>
        readContextStats(
          sql`SELECT s.at, s.task_id, s.kind, s.tokens, s.start_tokens, s.post_tokens, s.max_tokens, s.model, s.source, s.cost_usd, s.duration_ms
              FROM context_stats s JOIN tasks t ON t.id = s.task_id
              WHERE t.profile_id = ${p} AND s.at >= ${from} AND s.at < ${to} ORDER BY s.at`,
        ),
      runUsage: (p: ProfileId, from: string, to: string) =>
        readUsage(
          sql`SELECT u.run_id, NULL AS call_id, r.task_id, r.kind, r.created_at AS at, u.model, u.runtime, u.input_tokens, u.output_tokens,
                u.cache_read_tokens, u.cache_write_tokens, u.cache_write_1h_tokens, u.cache_write_5m_tokens, u.reasoning_tokens, u.cost_usd, u.estimated
              FROM token_usage u JOIN runs r ON r.id = u.run_id JOIN tasks t ON t.id = r.task_id
              WHERE t.profile_id = ${p} AND r.created_at >= ${from} AND r.created_at < ${to} ORDER BY r.created_at`,
        ),
      callUsage: (p: ProfileId, from: string, to: string) =>
        readUsage(
          sql`SELECT NULL AS run_id, u.call_id, u.task_id, u.purpose AS kind, u.at, u.model, u.runtime, u.input_tokens, u.output_tokens,
                u.cache_read_tokens, u.cache_write_tokens, u.cache_write_1h_tokens, u.cache_write_5m_tokens, u.reasoning_tokens, u.cost_usd, 0 AS estimated
              FROM call_usage u LEFT JOIN tasks t ON t.id = u.task_id
              WHERE u.at >= ${from} AND u.at < ${to} AND (t.profile_id = ${p} OR (u.task_id IS NULL AND ${p} = COALESCE(
                (SELECT p.id FROM profiles p WHERE EXISTS (SELECT 1 FROM json_each(p.claude_config_ids) j WHERE j.value = u.config_id)
                 ORDER BY p.created_at, p.rowid LIMIT 1),
                (SELECT id FROM profiles ORDER BY created_at, rowid LIMIT 1))))
              ORDER BY u.at`,
        ),
      reviewStats: (p: ProfileId, from: string, to: string) =>
        readReviewStats(
          sql`SELECT s.task_id, s.thread_id, s.at, s.verdict, s.serious, s.minor, s.minor_noted, s.label, s.run_id, s.round, s.effort
              FROM review_stats s JOIN tasks t ON t.id = s.task_id
              WHERE t.profile_id = ${p} AND s.at >= ${from} AND s.at < ${to} ORDER BY s.at`,
        ),
      runModel: (run: string) => modelOf(sql`SELECT model FROM token_usage WHERE run_id = ${run} ORDER BY output_tokens DESC, cost_usd DESC LIMIT 1`),
      taskModelBefore: (task: string, before: string) =>
        modelOf(
          sql`SELECT u.model FROM token_usage u WHERE u.run_id = (
              SELECT r.id FROM runs r WHERE r.task_id = ${task} AND r.kind = 'prompt' AND r.created_at < ${before}
                AND EXISTS (SELECT 1 FROM token_usage x WHERE x.run_id = r.id) ORDER BY r.created_at DESC LIMIT 1)
            ORDER BY u.output_tokens DESC, u.cost_usd DESC LIMIT 1`,
        ),
      rounds: (task: string) => readRounds(sql`SELECT round, verdict, serious FROM review_stats WHERE task_id = ${task} ORDER BY round`),
      parentOf: (task: string) => Effect.map(readId(sql`SELECT parent_id AS id FROM tasks WHERE id = ${task} AND parent_id IS NOT NULL`), (r) => r?.id ?? null),
      followUps: (p: ProfileId) =>
        readFollowUps(sql`SELECT id AS task_id, created_by, created_at AS at FROM tasks WHERE created_by IS NOT NULL AND profile_id = ${p}`),
      taskExtra: (task: string) =>
        readTaskExtra(
          sql`SELECT parent_id, task_type, group_name,
              (SELECT u.model FROM token_usage u JOIN runs r ON r.id = u.run_id WHERE r.task_id = tasks.id
               GROUP BY u.model ORDER BY SUM(u.output_tokens) DESC, SUM(u.cost_usd) DESC LIMIT 1) AS model
            FROM tasks WHERE id = ${task}`,
        ),
      pending: (p: ProfileId) =>
        countOf(
          sql`SELECT COUNT(*) AS n FROM runs r JOIN tasks t ON t.id = r.task_id WHERE t.profile_id = ${p} AND r.status = 'exited' AND r.usage_at IS NULL`,
        ),
      ownedPaths: readPaths(
        sql`SELECT worktree_path AS id FROM tasks WHERE worktree_path IS NOT NULL AND worktree_path <> '' UNION SELECT repo_path AS id FROM projects`,
      ),
      profileRuns: (p: ProfileId) => readProfileRuns(sql`SELECT r.id, t.project_id FROM runs r JOIN tasks t ON t.id = r.task_id WHERE t.profile_id = ${p}`),
      diskProjects: (p: ProfileId) =>
        readDiskProjects(sql`SELECT id, name, key, repo_path, scratch_path, worktrees_root FROM projects WHERE profile_id = ${p} ORDER BY created_at`),
      worktrees: (project: string) =>
        readWorktrees(
          sql`SELECT id, kind, number, title, status, worktree_path AS path FROM tasks
              WHERE project_id = ${project} AND worktree_path IS NOT NULL AND worktree_path <> '' ORDER BY number`,
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
