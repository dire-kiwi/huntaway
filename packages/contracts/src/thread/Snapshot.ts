import { Schema } from "effect"
import { TaskId } from "../ids.ts"
import { ThreadEvent, UnknownEvent } from "./Event.ts"
import { Item } from "./Item.ts"
import { ThreadRequest } from "./Request.ts"
import { Thread } from "./Thread.ts"

export const Snapshot = Schema.Struct({
  thread: Thread,
  items: Schema.Array(Item),
  requests: Schema.Array(ThreadRequest),
  seq: Schema.Int,
  start: Schema.optionalKey(Schema.Int),
  context: Schema.optionalKey(Schema.Array(Schema.Int)),
})
export type Snapshot = typeof Snapshot.Type

export const ItemPage = Schema.Struct({
  thread_id: TaskId,
  items: Schema.Array(Item),
  requests: Schema.Array(ThreadRequest),
  start: Schema.Int,
  context: Schema.Array(Schema.Int),
  seq: Schema.Int,
})
export type ItemPage = typeof ItemPage.Type

export const Preview = Schema.Struct({ item_id: Schema.String, text: Schema.String })
export type Preview = typeof Preview.Type

export const ThreadPreview = Schema.Struct({
  type: Schema.Literal("preview"),
  thread_id: TaskId,
  seq: Schema.Int,
  item_id: Schema.String,
  offset: Schema.Int,
  text: Schema.String,
})
export type ThreadPreview = typeof ThreadPreview.Type

export const ThreadSnapshot = Schema.Struct({ type: Schema.Literal("snapshot"), ...Snapshot.fields, preview: Schema.NullOr(Preview) })
export type ThreadSnapshot = typeof ThreadSnapshot.Type

export const ThreadMessage = Schema.Union([ThreadSnapshot, ThreadEvent, ThreadPreview, UnknownEvent])
export type ThreadMessage = typeof ThreadMessage.Type
