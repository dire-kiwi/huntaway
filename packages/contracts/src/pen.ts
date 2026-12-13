import { Schema } from "effect"
import { PenId, ProfileId, TaskId } from "./ids.ts"
import { OptBool, OptInt, OptStr } from "./schema.ts"
import { Timestamp } from "./time.ts"

export const PenColor = Schema.Literals(["blue", "orange", "green", "pink", "violet", "teal", "amber", "red", "lime", "indigo"])
export type PenColor = typeof PenColor.Type

export const Pen = Schema.Struct({
  id: PenId,
  profile_id: ProfileId,
  name: Schema.String,
  position: Schema.Finite,
  active: Schema.Boolean,
  thread_id: Schema.NullOr(TaskId),
  color: PenColor,
  created_at: Timestamp,
  updated_at: Timestamp,
  task_count: Schema.Int,
})
export interface Pen extends Schema.Schema.Type<typeof Pen> {}

export const NewPen = Schema.Struct({ profile_id: ProfileId, name: Schema.String, active: OptBool, color: Schema.optional(Schema.NullOr(PenColor)) })
export interface NewPen extends Schema.Schema.Type<typeof NewPen> {}

export const PenPatch = Schema.Struct({ name: OptStr, active: OptBool, color: Schema.optional(PenColor), index: OptInt })
export interface PenPatch extends Schema.Schema.Type<typeof PenPatch> {}
