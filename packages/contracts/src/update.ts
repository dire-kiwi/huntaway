import { Schema } from "effect"
import { UpdatesFrom } from "./host.ts"
import { NullNum, NullStr, OptBool, OptKeyStr, OptNullStr, OptStr, StrArr } from "./schema.ts"

export const RestartPhase = Schema.Literals(["starting", "building_ui", "building_server", "downloading", "verifying", "installing", "restarting", "failed"])
export type RestartPhase = typeof RestartPhase.Type

export const RestartJob = Schema.Struct({ phase: RestartPhase, log: Schema.String, error: NullStr })
export interface RestartJob extends Schema.Schema.Type<typeof RestartJob> {}

export const StartupStep = Schema.Struct({
  step: Schema.String,
  done: Schema.optionalKey(Schema.Finite),
  total: Schema.optionalKey(Schema.Finite),
  file: OptKeyStr,
})
export interface StartupStep extends Schema.Schema.Type<typeof StartupStep> {}

export const Deployed = Schema.Struct({ commit: NullStr, checked_at: Schema.String, error: NullStr })
export interface Deployed extends Schema.Schema.Type<typeof Deployed> {}

export const ReleaseAsset = Schema.Struct({ name: Schema.String, url: Schema.String, size: Schema.Finite, sha256: NullStr })
export interface ReleaseAsset extends Schema.Schema.Type<typeof ReleaseAsset> {}

const ReleaseLatest = Schema.Struct({
  version: Schema.String,
  prerelease: Schema.Boolean,
  published_at: NullStr,
  notes: NullStr,
  url: Schema.String,
  asset: ReleaseAsset,
  newer: Schema.Boolean,
})

export const DesktopShell = Schema.Struct({
  version: NullStr,
  install: Schema.String,
  path: NullStr,
  outdated: Schema.Boolean,
  package: Schema.NullOr(ReleaseAsset),
})
export interface DesktopShell extends Schema.Schema.Type<typeof DesktopShell> {}

export const ReleaseDownload = Schema.Struct({
  version: Schema.String,
  phase: Schema.Literals(["downloading", "verifying", "installing", "failed"]),
  bytes: Schema.Finite,
  total: NullNum,
  error: NullStr,
})
export interface ReleaseDownload extends Schema.Schema.Type<typeof ReleaseDownload> {}

export const ReleaseStatus = Schema.Struct({
  repo: Schema.String,
  running: Schema.String,
  exe: NullStr,
  latest: Schema.NullOr(ReleaseLatest),
  prereleases: Schema.Boolean,
  checked_at: NullStr,
  error: NullStr,
  rate_limit_reset: NullStr,
  shell: Schema.NullOr(DesktopShell),
  bundled_server: NullStr,
  staged: NullStr,
  download: Schema.NullOr(ReleaseDownload),
  previous: NullStr,
  bad: StrArr,
  rollback_to: NullStr,
})
export interface ReleaseStatus extends Schema.Schema.Type<typeof ReleaseStatus> {}

export const ServiceStatus = Schema.Struct({
  unit: Schema.String,
  path: Schema.String,
  installed: Schema.Boolean,
  enabled: Schema.Boolean,
  running: Schema.Boolean,
  other: NullStr,
  linger: Schema.Boolean,
  user: Schema.String,
})
export interface ServiceStatus extends Schema.Schema.Type<typeof ServiceStatus> {}

export const ServerStatus = Schema.Struct({
  boot_id: Schema.String,
  started_at: Schema.String,
  version: Schema.String,
  updates_from: Schema.NullOr(UpdatesFrom),
  source_dir: NullStr,
  running_commit: NullStr,
  running_agents: Schema.Finite,
  restart: Schema.NullOr(RestartJob),
  source_commit: OptNullStr,
  source_branch: OptNullStr,
  dirty: OptBool,
  new_commits: Schema.optional(StrArr),
  update_from: OptStr,
  deployed: Schema.optional(Schema.NullOr(Deployed)),
  deployed_commits: Schema.optional(StrArr),
  release: Schema.optional(ReleaseStatus),
  service: Schema.optional(ServiceStatus),
})
export interface ServerStatus extends Schema.Schema.Type<typeof ServerStatus> {}

export const UpdateRequest = Schema.Struct({ commit: OptStr, bundle: OptStr, branch: OptStr, version: OptStr })
export interface UpdateRequest extends Schema.Schema.Type<typeof UpdateRequest> {}

export const UpdateResult = Schema.Struct({ ok: Schema.Literal(true), up_to_date: OptBool, commit: OptStr, version: OptStr })
export interface UpdateResult extends Schema.Schema.Type<typeof UpdateResult> {}
