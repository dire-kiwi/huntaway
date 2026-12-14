import { Schema } from "effect"
import { StrArr } from "./schema.ts"
import { Timestamp } from "./time.ts"

export const BrowserKind = Schema.Literals(["chromium", "firefox"])
export type BrowserKind = typeof BrowserKind.Type

export const BrowserSource = Schema.Struct({
  key: Schema.String,
  kind: BrowserKind,
  label: Schema.String,
  profiles: Schema.Array(Schema.Struct({ id: Schema.String, label: Schema.String })),
})
export interface BrowserSource extends Schema.Schema.Type<typeof BrowserSource> {}

export const TeleportSite = Schema.Struct({
  site: Schema.String,
  cookie_count: Schema.Int,
  storage_count: Schema.Int,
  signed_in: Schema.Boolean,
  identity_provider: Schema.Boolean,
})
export interface TeleportSite extends Schema.Schema.Type<typeof TeleportSite> {}

export const TeleportSites = Schema.Struct({ browser: Schema.String, kind: BrowserKind, profile: Schema.String, sites: Schema.Array(TeleportSite) })
export interface TeleportSites extends Schema.Schema.Type<typeof TeleportSites> {}

export const WipeAfter = Schema.Literals(["never", "hour", "day"])
export type WipeAfter = typeof WipeAfter.Type

export const BringSignIns = Schema.Struct({
  id: Schema.String,
  browser: Schema.String,
  profile: Schema.String,
  sites: StrArr,
  wipe_after: Schema.optional(WipeAfter),
})
export interface BringSignIns extends Schema.Schema.Type<typeof BringSignIns> {}

export const TeleportImport = Schema.Struct({
  import_id: Schema.String,
  space_id: Schema.String,
  app: Schema.String,
  label: Schema.String,
  site_count: Schema.Int,
  expires_at: Schema.NullOr(Timestamp),
  created_at: Timestamp,
})
export interface TeleportImport extends Schema.Schema.Type<typeof TeleportImport> {}

export const BringResult = Schema.Struct({ import: TeleportImport, imported: StrArr, skipped: StrArr })
export interface BringResult extends Schema.Schema.Type<typeof BringResult> {}
