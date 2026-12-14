import { Schema } from "effect"
import { RunId, TaskId, Timestamp } from "@huntaway/contracts"
import { Bit } from "../platform/columns.ts"

export const RunPhase = Schema.Literals(["preparing", "running", "exited"])
export type RunPhase = typeof RunPhase.Type

export const StopState = Schema.Literals(["none", "requested", "interrupted"])
export type StopState = typeof StopState.Type

export const RunKind = Schema.Literals(["prompt", "compact", "review"])
export type RunKind = typeof RunKind.Type

export class Run extends Schema.Class<Run, { readonly brand: unique symbol }>("Run")({
  seq: Schema.Int,
  id: RunId,
  task_id: TaskId,
  kind: RunKind,
  phase: RunPhase,
  out_offset: Schema.Int,
  stop: StopState,
  stop_id: Schema.NullOr(Schema.String),
  between_turns: Bit,
  saw_result: Bit,
  result_error: Schema.NullOr(Schema.String),
  attention: Schema.NullOr(Schema.String),
  finished: Bit,
  session_id: Schema.NullOr(Schema.String),
  session_cost: Schema.NullOr(Schema.Finite),
  cost_usd: Schema.Finite,
  config_dir: Schema.NullOr(Schema.String),
  effort: Schema.NullOr(Schema.String),
  board_tools: Bit,
  code_mode: Bit,
  agent_at: Schema.NullOr(Schema.String),
  write_no: Schema.NullOr(Schema.Int),
  turn_start_tokens: Schema.NullOr(Schema.Int),
  turn_tokens: Schema.NullOr(Schema.Int),
  hops: Schema.Int,
  created_at: Timestamp,
  ended_at: Schema.NullOr(Timestamp),
}) {
  get isLive(): boolean {
    return this.phase !== "exited"
  }

  get acceptsInput(): boolean {
    return this.isLive && this.kind !== "compact"
  }
}

export type Outcome = { readonly _tag: "Ok" } | { readonly _tag: "Cancelled" } | { readonly _tag: "Failed"; readonly reason: string }

export const Outcome = {
  ok: { _tag: "Ok" } as Outcome,
  cancelled: { _tag: "Cancelled" } as Outcome,
  failed: (reason: string): Outcome => ({ _tag: "Failed", reason }),
}
