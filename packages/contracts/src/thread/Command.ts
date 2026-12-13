import { Schema } from "effect"
import { TaskId } from "../ids.ts"
import { OptKeyBool, OptKeyStr } from "../schema.ts"
import { Effort } from "../task.ts"
import { RequestResolution } from "./Request.ts"
import { ThreadPermissionMode } from "./Thread.ts"

const base = { thread_id: Schema.optionalKey(TaskId) }

export const RewindCommand = Schema.Struct({ type: Schema.Literal("rewind"), ...base, item_id: Schema.String, conversation: OptKeyBool, branch: OptKeyBool })
export type RewindCommand = typeof RewindCommand.Type

export const Command = Schema.Union([
  Schema.Struct({ type: Schema.Literal("send"), ...base, text: Schema.String }),
  Schema.Struct({ type: Schema.Literal("interrupt"), ...base }),
  Schema.Struct({ type: Schema.Literal("respond"), ...base, request_id: Schema.String, resolution: RequestResolution }),
  Schema.Struct({
    type: Schema.Literal("set_options"),
    ...base,
    model: OptKeyStr,
    effort: Schema.optionalKey(Effort),
    permission_mode: Schema.optionalKey(ThreadPermissionMode),
  }),
  RewindCommand,
  Schema.Struct({ type: Schema.Literal("new_session"), ...base }),
  Schema.Struct({ type: Schema.Literal("compact"), ...base }),
])
export type Command = typeof Command.Type
