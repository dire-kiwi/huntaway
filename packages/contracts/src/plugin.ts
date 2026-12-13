import { Schema } from "effect"
import { TaskId } from "./ids.ts"
import { NullStr, StrArr, StrRec } from "./schema.ts"

export const PluginId = Schema.String.check(Schema.isPattern(/^[a-z][a-z0-9_]{0,31}$/))
export type PluginId = typeof PluginId.Type

export const PluginInfo = Schema.Struct({
  id: Schema.String,
  name: Schema.String,
  version: Schema.String,
  description: NullStr,
  nav: Schema.NullOr(Schema.Struct({ title: Schema.String })),
  settings: Schema.NullOr(Schema.Struct({ title: Schema.String })),
  task: Schema.Boolean,
  mcp: Schema.NullOr(Schema.Struct({ tools: StrArr })),
  error: NullStr,
})
export type PluginInfo = typeof PluginInfo.Type

export const PluginPageRequest = Schema.Struct({
  plugin: PluginId,
  slot: Schema.Literals(["page", "settings", "task"]),
  path: Schema.String,
  query: StrRec,
  task_id: Schema.NullOr(TaskId),
})
export type PluginPageRequest = typeof PluginPageRequest.Type

export const PluginPage = Schema.Union([
  Schema.Struct({ type: Schema.Literal("html"), title: NullStr, html: Schema.String, empty: Schema.Boolean }),
  Schema.Struct({ type: Schema.Literal("redirect"), path: Schema.String }),
])
export type PluginPage = typeof PluginPage.Type

export class PluginFailed extends Schema.TaggedError<PluginFailed, { readonly brand: unique symbol }>()("PluginFailed", {
  plugin: Schema.String,
  reason: Schema.Literals(["not_found", "invalid", "conflict", "unavailable", "forbidden", "failed"]),
  message: Schema.String,
}) {}
