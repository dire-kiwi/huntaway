import { Schema } from "effect"
import type { Item, NewEvent, ThreadRequest, Timestamp } from "@huntaway/contracts"

export const WriteNo = Schema.Int.pipe(Schema.brand("WriteNo"))
export type WriteNo = typeof WriteNo.Type

export const ItemMeta = Schema.Struct({
  auto: Schema.optionalKey(Schema.Boolean),
  from_agent: Schema.optionalKey(Schema.Boolean),
  user_text: Schema.optionalKey(Schema.String),
  start: Schema.optionalKey(Schema.Boolean),
  routine: Schema.optionalKey(Schema.Boolean),
  review_round: Schema.optionalKey(Schema.Finite),
  call_id: Schema.optionalKey(Schema.String),
  session: Schema.optionalKey(Schema.String),
  subagent_task: Schema.optionalKey(Schema.String),
  shown_tasks: Schema.optionalKey(Schema.Array(Schema.String)),
  result_text: Schema.optionalKey(Schema.String),
  compact: Schema.optionalKey(Schema.Boolean),
  from_result: Schema.optionalKey(Schema.Boolean),
})
export type ItemMeta = typeof ItemMeta.Type
export type ItemMetas = ReadonlyMap<string, ItemMeta>

export interface Entry {
  readonly pos: number
  readonly item: Item
  readonly meta: ItemMeta
  readonly write_no: WriteNo | null
  readonly created_at: Timestamp
}
export interface StoredRequest {
  readonly request: ThreadRequest
  readonly write_no: WriteNo | null
}
export interface AgentWrite {
  readonly events: ReadonlyArray<NewEvent>
  readonly metas?: ItemMetas | undefined
}

export const legacyId = (n: WriteNo, block?: number | "result"): string => (block === undefined ? `legacy:${n}` : `legacy:${n}:${block}`)

export const writeNoOf = (id: string): WriteNo | undefined => {
  const m = /^legacy:(\d+)(?::|$)/.exec(id)
  return m?.[1] === undefined ? undefined : WriteNo.make(Number(m[1]))
}
