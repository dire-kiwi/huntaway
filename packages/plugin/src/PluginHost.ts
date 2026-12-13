import { Context, Schema } from "effect"
import type { Effect, Option, Redacted } from "effect"

export interface PluginProfile {
  readonly id: string
  readonly name: string
}

export interface PluginProject {
  readonly id: string
  readonly key: string
  readonly name: string
  readonly profile_id: string
  readonly repo_path: string
}

export interface PluginTask {
  readonly id: string
  readonly key: string
  readonly title: string
  readonly kind: string
  readonly status: string
  readonly profile_id: string
  readonly project_id: string | null
}

export interface RunContext {
  readonly run_id: string
  readonly task: PluginTask
  readonly project: PluginProject | null
  readonly profile: PluginProfile
  readonly review: boolean
}

export interface CallContext extends RunContext {
  readonly call_id: string
}

export interface PluginSession {
  readonly kind: "board" | "device" | "link"
  readonly device_id: string | null
  readonly scopes: ReadonlyArray<string>
}

export const PluginErrorReason = Schema.Literals(["not_found", "invalid", "conflict", "unavailable", "forbidden", "failed"])
export type PluginErrorReason = typeof PluginErrorReason.Type

export class PluginError extends Schema.TaggedError<PluginError, { readonly brand: unique symbol }>()("PluginError", {
  reason: PluginErrorReason,
  message: Schema.String,
}) {
  static readonly notFound = (message: string) => new PluginError({ reason: "not_found", message })
  static readonly invalid = (message: string) => new PluginError({ reason: "invalid", message })
  static readonly conflict = (message: string) => new PluginError({ reason: "conflict", message })
  static readonly unavailable = (message: string) => new PluginError({ reason: "unavailable", message })
  static readonly forbidden = (message: string) => new PluginError({ reason: "forbidden", message })
  static readonly failed = (message: string) => new PluginError({ reason: "failed", message })
}

export interface PluginEvent {
  readonly topic: string
  readonly profile_id?: string | null | undefined
  readonly data?: unknown
  readonly reload?: boolean | undefined
}

export interface PluginSecrets {
  readonly get: (profile: string | null, name: string) => Effect.Effect<Option.Option<Redacted.Redacted>>
  readonly set: (profile: string | null, name: string, value: string | Redacted.Redacted) => Effect.Effect<void>
  readonly remove: (profile: string | null, name: string) => Effect.Effect<void>
}

export interface PluginHostShape {
  readonly plugin: string
  readonly hostId: string
  readonly hostName: string
  readonly filesDir: string
  readonly boardUrl: Effect.Effect<string>
  readonly pageUrl: (path: string) => Effect.Effect<string>
  readonly profiles: Effect.Effect<ReadonlyArray<PluginProfile>>
  readonly profile: (id: string) => Effect.Effect<PluginProfile | null>
  readonly task: (idOrKey: string) => Effect.Effect<PluginTask | null>
  readonly project: (id: string) => Effect.Effect<PluginProject | null>
  readonly sendToTask: (task: string, text: string) => Effect.Effect<void, PluginError>
  readonly emit: (event: PluginEvent) => Effect.Effect<void>
  readonly secrets: PluginSecrets
}

export class PluginHost extends Context.Service<PluginHost, PluginHostShape>()("@huntaway/plugin/PluginHost") {}

export interface PluginImportShape {
  readonly tables: ReadonlyArray<string>
  readonly rows: (table: string) => Effect.Effect<ReadonlyArray<Readonly<Record<string, unknown>>>, PluginError>
}

export class PluginImport extends Context.Service<PluginImport, PluginImportShape>()("@huntaway/plugin/PluginHost/PluginImport") {}
