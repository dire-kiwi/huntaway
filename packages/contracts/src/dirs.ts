import { Schema } from "effect"
import { NullStr } from "./schema.ts"

export const DirEntry = Schema.Struct({ name: Schema.String, path: Schema.String, is_git: Schema.Boolean, hidden: Schema.Boolean })

export const DirListing = Schema.Struct({
  path: Schema.String,
  parent: NullStr,
  exists: Schema.Boolean,
  is_git: Schema.Boolean,
  entries: Schema.Array(DirEntry),
})
export interface DirListing extends Schema.Schema.Type<typeof DirListing> {}
