import { Effect, Schema } from "effect"
import type { FileSystem, Path, Scope } from "effect"
import type { Tool } from "effect/ai"
import type { HttpClient, HttpRouter, HttpServerRequest, HttpServerResponse } from "effect/http"
import type { SqlClient, SqlError } from "effect/sql"
import { PluginError } from "./PluginHost.ts"
import type { CallContext, PluginHost, PluginImport, PluginSession, RunContext } from "./PluginHost.ts"

export * from "./PluginHost.ts"

export type CallScope = "read" | "operate" | "settings"

export interface PluginCall {
  readonly scope: CallScope
  readonly run: (payload: unknown, session: PluginSession) => Effect.Effect<unknown, PluginError>
}

export const pluginCall = <P extends Schema.Top & { readonly DecodingServices: never }, S extends Schema.Top & { readonly EncodingServices: never }>(options: {
  readonly scope: CallScope
  readonly payload: P
  readonly success: S
  readonly handle: (payload: P["Type"], session: PluginSession) => Effect.Effect<S["Type"], PluginError>
}): PluginCall => {
  const decode = Schema.decodeUnknownEffect(Schema.toCodecJson(options.payload))
  const encode = Schema.encodeEffect(Schema.toCodecJson(options.success))
  return {
    scope: options.scope,
    run: (payload, session) =>
      decode(payload).pipe(
        Effect.mapError((e) => PluginError.invalid(e.message)),
        Effect.flatMap((p) => options.handle(p, session)),
        Effect.flatMap((result) => Effect.orDie(encode(result))),
      ),
  }
}

export interface PluginRoute {
  readonly method: "*" | "GET" | "POST" | "PUT" | "PATCH" | "DELETE"
  readonly path: `/${string}`
  readonly auth?: "board" | "public" | undefined
  readonly handle: (
    request: HttpServerRequest.HttpServerRequest,
  ) => Effect.Effect<HttpServerResponse.HttpServerResponse, never, HttpRouter.RouteContext | HttpServerRequest.ParsedSearchParams>
}

export type PageSlot = "page" | "settings" | "task"

export interface PageRequest {
  readonly slot: PageSlot
  readonly path: string
  readonly query: Readonly<Record<string, string>>
  readonly task_id: string | null
  readonly session: PluginSession
}

export type PageResult =
  | { readonly _tag: "Html"; readonly title: string | null; readonly html: string; readonly empty: boolean }
  | { readonly _tag: "Redirect"; readonly path: string }

export const Page = {
  html: (html: string, options?: { readonly title?: string | undefined }): PageResult => ({ _tag: "Html", title: options?.title ?? null, html, empty: false }),
  empty: { _tag: "Html", title: null, html: "", empty: true } satisfies PageResult as PageResult,
  redirect: (path: string): PageResult => ({ _tag: "Redirect", path }),
}

export interface PluginPages {
  readonly nav?: { readonly title: string } | undefined
  readonly settings?: { readonly title: string } | undefined
  readonly task?: boolean | undefined
  readonly render: (request: PageRequest) => Effect.Effect<PageResult, PluginError>
}

export interface HandledConfig {
  readonly parameters: Schema.Top & { readonly DecodingServices: never }
  readonly success: Schema.Top & { readonly EncodingServices: never }
  readonly failure: Schema.Top
  readonly failureMode: Tool.FailureMode
}

export interface PluginTool {
  readonly tool: Tool.Any
  readonly run: (args: Readonly<Record<string, unknown>>, call: CallContext) => Effect.Effect<unknown, PluginError>
  readonly offer?: ((run: RunContext) => Effect.Effect<boolean>) | undefined
}

export const pluginTool = <Config extends HandledConfig>(
  tool: Tool.Tool<string, Config, unknown>,
  handle: (
    params: Tool.Parameters<Tool.Tool<string, Config, unknown>>,
    call: CallContext,
  ) => Effect.Effect<Tool.Success<Tool.Tool<string, Config, unknown>>, PluginError>,
  options?: { readonly offer?: (run: RunContext) => Effect.Effect<boolean> },
): PluginTool => {
  const decode = Schema.decodeUnknownEffect(Schema.toCodecJson(tool.parametersSchema))
  const encode = Schema.encodeEffect(Schema.toCodecJson(tool.successSchema))
  return {
    tool,
    offer: options?.offer,
    run: (args, call) =>
      decode(args).pipe(
        Effect.mapError((e) => PluginError.invalid(`${tool.name}'s arguments don't fit its schema: ${e.message}`)),
        Effect.flatMap((params) => handle(params, call)),
        Effect.flatMap((result) => Effect.orDie(encode(result))),
      ),
  }
}

export interface PluginMcp {
  readonly tools: ReadonlyArray<PluginTool>
  readonly instructions?: string | ((run: RunContext) => Effect.Effect<string | null>) | undefined
  readonly preApproved?: boolean | undefined
  readonly maxRequestBytes?: number | undefined
}

export interface PluginMigration {
  readonly name: string
  readonly run: Effect.Effect<void, SqlError.SqlError | PluginError, SqlClient.SqlClient | PluginImport>
}

export interface PluginParts {
  readonly mcp?: PluginMcp | undefined
  readonly pages?: PluginPages | undefined
  readonly calls?: Readonly<Record<string, PluginCall>> | undefined
  readonly routes?: ReadonlyArray<PluginRoute> | undefined
}

export type PluginServices = SqlClient.SqlClient | PluginHost | HttpClient.HttpClient | FileSystem.FileSystem | Path.Path | Scope.Scope

export interface Plugin {
  readonly id: string
  readonly name: string
  readonly version: string
  readonly description?: string | undefined
  readonly migrations?: ReadonlyArray<PluginMigration> | undefined
  readonly make: Effect.Effect<PluginParts, PluginError | SqlError.SqlError, PluginServices>
}

export const definePlugin = (plugin: Plugin): Plugin => plugin

export const RESERVED_IDS: ReadonlyArray<string> = [
  "huntaway",
  "issue_agent",
  "gh",
  "desktop",
  "api",
  "plugins",
  "assets",
  "profile",
  "assistant",
  "settings",
  "analytics",
  "guide",
  "hosts",
  "t",
  "g",
  "p",
]

const ID = /^[a-z][a-z0-9_]{0,31}$/

export const pluginIdProblem = (id: string): string | null =>
  !ID.test(id)
    ? `a plugin's id is a lowercase letter, then up to 31 lowercase letters, digits or _: "${id}" isn't`
    : RESERVED_IDS.includes(id)
      ? `${id} is one of the board's own names, so a plugin can't have it`
      : null
