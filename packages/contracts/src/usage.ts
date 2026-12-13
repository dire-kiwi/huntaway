import { Schema } from "effect"
import { AgentConfigId } from "./ids.ts"
import { NullStr, OptStr } from "./schema.ts"
import { Timestamp } from "./time.ts"

export const UsageLimit = Schema.Struct({ id: Schema.String, label: Schema.String, group: OptStr, percent: Schema.Finite, resets_at: Schema.NullOr(Timestamp) })
export type UsageLimit = typeof UsageLimit.Type

export const UsageAccount = Schema.Struct({ name: Schema.String, limits: Schema.Array(UsageLimit), error: NullStr })
export type UsageAccount = typeof UsageAccount.Type

export const Usage = Schema.Struct({
  config_id: AgentConfigId,
  limits: Schema.Array(UsageLimit),
  plan: NullStr,
  updated_at: Schema.NullOr(Timestamp),
  error: NullStr,
  out_until: Schema.NullOr(Timestamp),
  accounts: Schema.NullOr(Schema.Array(UsageAccount)),
})
export type Usage = typeof Usage.Type
