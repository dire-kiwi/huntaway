import { Schema } from "effect"
import { TaskId } from "../ids.ts"
import { UnknownRec } from "../schema.ts"
import { Item } from "./Item.ts"
import { RequestResolution, ThreadRequest } from "./Request.ts"

const base = { thread_id: TaskId, seq: Schema.Int }

export const ItemAdded = Schema.Struct({ type: Schema.Literal("item.added"), ...base, item: Item })
export type ItemAdded = typeof ItemAdded.Type

const ItemUpdated = Schema.Struct({ type: Schema.Literal("item.updated"), ...base, item_id: Schema.String, patch: UnknownRec })

export const RequestOpened = Schema.Struct({ type: Schema.Literal("request.opened"), ...base, request: ThreadRequest })
export type RequestOpened = typeof RequestOpened.Type

const RequestResolved = Schema.Struct({ type: Schema.Literal("request.resolved"), ...base, request_id: Schema.String, resolution: RequestResolution })

export const Delta = Schema.Struct({
  type: Schema.Literal("delta"),
  ...base,
  item_id: Schema.String,
  kind: Schema.Literals(["text", "reasoning"]),
  offset: Schema.Int,
  text: Schema.String,
})
export type Delta = typeof Delta.Type

export const SavedEvent = Schema.Union([ItemAdded, ItemUpdated, RequestOpened, RequestResolved])
export type SavedEvent = typeof SavedEvent.Type

export const ThreadEvent = Schema.Union([ItemAdded, ItemUpdated, RequestOpened, RequestResolved, Delta])
export type ThreadEvent = typeof ThreadEvent.Type

type DistributiveOmit<T, K extends PropertyKey> = T extends unknown ? Omit<T, K> : never
export type NewEvent = DistributiveOmit<SavedEvent, "seq" | "thread_id">

export const UnknownEvent = Schema.Struct({ type: Schema.String, ...base })
export type UnknownEvent = typeof UnknownEvent.Type
