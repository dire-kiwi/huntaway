import { Schema } from "effect"
import { RpcGroup } from "effect/rpc"
import { NotFound } from "../errors.ts"
import { ProfileId } from "../ids.ts"
import { NullInt, NullNum, NullStr } from "../schema.ts"
import { Auth } from "../session.ts"
import { ErrNI, readRpc } from "./helpers.ts"

const AnalyticsRange = { profile_id: ProfileId, from: Schema.String, to: Schema.String }

export const AnalyticsTask = Schema.Struct({
  id: Schema.String,
  project_id: NullStr,
  kind: Schema.String,
  number: Schema.Int,
  title: Schema.String,
  status: Schema.String,
})
export interface AnalyticsTask extends Schema.Schema.Type<typeof AnalyticsTask> {}

export const AnalyticsProject = Schema.Struct({ id: Schema.String, name: Schema.String, key: Schema.String })
export interface AnalyticsProject extends Schema.Schema.Type<typeof AnalyticsProject> {}

export const AnalyticsReport = Schema.Struct({
  events: Schema.Array(Schema.Struct({ at: Schema.String, task_id: Schema.String, kind: Schema.String, text: Schema.String })),
  runs: Schema.Array(Schema.Struct({ task_id: Schema.String, kind: Schema.String, started_at: Schema.String, ended_at: NullStr })),
  tasks: Schema.Array(AnalyticsTask),
  projects: Schema.Array(AnalyticsProject),
})
export interface AnalyticsReport extends Schema.Schema.Type<typeof AnalyticsReport> {}

export const ContextStat = Schema.Struct({
  at: Schema.String,
  task_id: Schema.String,
  kind: Schema.String,
  tokens: NullInt,
  start_tokens: NullInt,
  post_tokens: NullInt,
  max_tokens: NullInt,
  model: NullStr,
  source: NullStr,
  cost_usd: NullNum,
  duration_ms: NullInt,
})
export interface ContextStat extends Schema.Schema.Type<typeof ContextStat> {}

export const ContextReport = Schema.Struct({ stats: Schema.Array(ContextStat), tasks: Schema.Array(AnalyticsTask), projects: Schema.Array(AnalyticsProject) })
export interface ContextReport extends Schema.Schema.Type<typeof ContextReport> {}

export const UsageRow = Schema.Struct({
  run_id: NullStr,
  call_id: NullStr,
  task_id: NullStr,
  kind: Schema.String,
  at: Schema.String,
  model: Schema.String,
  runtime: Schema.String,
  input_tokens: Schema.Int,
  output_tokens: Schema.Int,
  cache_read_tokens: Schema.Int,
  cache_write_tokens: Schema.Int,
  cache_write_1h_tokens: NullInt,
  cache_write_5m_tokens: NullInt,
  reasoning_tokens: Schema.Int,
  cost_usd: NullNum,
  estimated: Schema.Boolean,
})
export interface UsageRow extends Schema.Schema.Type<typeof UsageRow> {}

export const ReviewRow = Schema.Struct({
  task_id: Schema.String,
  thread_id: Schema.String,
  at: Schema.String,
  verdict: Schema.String,
  serious: Schema.Int,
  minor: NullInt,
  minor_noted: Schema.Boolean,
  label: NullStr,
  model: NullStr,
  round: Schema.Int,
  effort: NullStr,
  task_model: NullStr,
})
export interface ReviewRow extends Schema.Schema.Type<typeof ReviewRow> {}

export const RoundRow = Schema.Struct({
  task_id: Schema.String,
  round: Schema.Int,
  at: Schema.String,
  verdict: Schema.String,
  serious: Schema.Int,
  reviewers: Schema.Int,
})
export interface RoundRow extends Schema.Schema.Type<typeof RoundRow> {}

export const UsageTask = Schema.Struct({
  ...AnalyticsTask.fields,
  parent_id: NullStr,
  task_type: NullStr,
  subproject: Schema.Boolean,
  group_name: NullStr,
  model: NullStr,
})
export interface UsageTask extends Schema.Schema.Type<typeof UsageTask> {}

export const TokenReport = Schema.Struct({
  usage: Schema.Array(UsageRow),
  reviews: Schema.Array(ReviewRow),
  rounds: Schema.Array(RoundRow),
  follow_ups: Schema.Array(Schema.Struct({ task_id: Schema.String, created_by: Schema.String, at: Schema.String })),
  tasks: Schema.Array(UsageTask),
  projects: Schema.Array(AnalyticsProject),
  pending: Schema.Int,
})
export interface TokenReport extends Schema.Schema.Type<typeof TokenReport> {}

export const DiskSize = Schema.Struct({ bytes: Schema.Finite, files: Schema.Int })
export interface DiskSize extends Schema.Schema.Type<typeof DiskSize> {}

export const DiskWorktree = Schema.Struct({
  task_id: NullStr,
  kind: NullStr,
  number: NullInt,
  title: NullStr,
  status: NullStr,
  path: Schema.String,
  size: DiskSize,
})
export interface DiskWorktree extends Schema.Schema.Type<typeof DiskWorktree> {}

export const DiskProject = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  key: Schema.String,
  repo_path: Schema.String,
  repo: Schema.NullOr(DiskSize),
  git: Schema.NullOr(DiskSize),
  worktrees: Schema.Array(DiskWorktree),
  other: DiskSize,
  runs: DiskSize,
})
export interface DiskProject extends Schema.Schema.Type<typeof DiskProject> {}

export const DiskReport = Schema.Struct({
  projects: Schema.Array(DiskProject),
  scratch: DiskSize,
  runs: DiskSize,
  runs_kept_days: Schema.Int,
  database: NullNum,
  backups: Schema.NullOr(DiskSize),
  filesystem: Schema.NullOr(Schema.Struct({ total: Schema.Finite, free: Schema.Finite })),
  elapsed_ms: Schema.Finite,
})
export interface DiskReport extends Schema.Schema.Type<typeof DiskReport> {}

export class AnalyticsRpcs extends RpcGroup.make(
  readRpc("analytics.report", { payload: AnalyticsRange, success: AnalyticsReport, error: ErrNI }),
  readRpc("analytics.contextStats", { payload: AnalyticsRange, success: ContextReport, error: ErrNI }),
  readRpc("analytics.tokenStats", { payload: AnalyticsRange, success: TokenReport, error: ErrNI }),
  readRpc("analytics.diskUsage", { payload: { profile_id: ProfileId }, success: DiskReport, error: NotFound }),
).middleware(Auth) {}
