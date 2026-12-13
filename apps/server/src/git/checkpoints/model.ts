import { Schema } from "effect"
import { RunId, Timestamp, TurnStats } from "@huntaway/contracts"
import { NullableJsonColumn, NullableText } from "../../platform/columns.ts"

export const MAX_CHECKPOINTS = 200
export const MAX_UNTRACKED_FILE = 50 * 1024 * 1024
export const MAX_UNTRACKED = 20_000
export const MAX_COMMITS = 5000
export const MAX_DIFF = 4 * 1024 * 1024

export const refPrefix = (task: string): string => `refs/huntaway/checkpoints/${task}/`
export const refName = (task: string, n: number): string => `${refPrefix(task)}${n}`

export const CheckpointKind = Schema.Literals(["start", "turn", "rewind"])
export type CheckpointKind = typeof CheckpointKind.Type

export const TurnStatus = Schema.Literals(["done", "stopped", "failed"])
export type TurnStatus = typeof TurnStatus.Type

export const Checkpoint = Schema.Struct({
  n: Schema.Int,
  kind: CheckpointKind,
  sha: Schema.String,
  tree: Schema.String,
  head: NullableText,
  before_n: Schema.NullOr(Schema.Int),
  run_id: Schema.NullOr(RunId),
  turn: Schema.NullOr(Schema.Int),
  write_no: Schema.NullOr(Schema.Int),
  status: Schema.NullOr(TurnStatus),
  session: NullableText,
  agent_at: NullableText,
  stats: NullableJsonColumn(TurnStats),
  stale: Schema.Int,
  created_at: Timestamp,
})
export interface Checkpoint extends Schema.Schema.Type<typeof Checkpoint> {}

export interface Snap {
  readonly sha: string
  readonly tree: string
  readonly head: string | null
}

export class CheckpointFailed extends Schema.TaggedError<CheckpointFailed, { readonly brand: unique symbol }>()("CheckpointFailed", {
  reason: Schema.String,
}) {}

export class RewindRefused extends Schema.TaggedError<RewindRefused, { readonly brand: unique symbol }>()("RewindRefused", {
  reason: Schema.Literals(["agent_running", "in_use", "changed_meanwhile"]),
  detail: Schema.String,
}) {}

export class CheckpointInvalid extends Schema.TaggedError<CheckpointInvalid, { readonly brand: unique symbol }>()("CheckpointInvalid", {
  field: Schema.String,
  reason: Schema.String,
}) {}

export class CheckpointNotFound extends Schema.TaggedError<CheckpointNotFound, { readonly brand: unique symbol }>()("CheckpointNotFound", {
  n: Schema.Int,
}) {}
