import type { Duration } from "effect"
import { DateTime, Effect, Option, Redacted, Result, Schema } from "effect"
import { HttpClient, HttpClientRequest } from "effect/http"

export interface Target {
  readonly url: string
  readonly database: string
  readonly user: string
  readonly password: Redacted.Redacted
}
export interface UrlParts {
  readonly url: string
  readonly user: string
  readonly password: string
  readonly database: string | null
}

export const splitUrl = (raw: string): Result.Result<UrlParts, string> => {
  if (!URL.canParse(raw.trim())) return Result.fail(`not a URL: ${raw}`)
  const u = new URL(raw.trim())
  if (u.protocol !== "http:" && u.protocol !== "https:") return Result.fail(`not an http(s) URL: ${raw}`)
  const user = decodeURIComponent(u.username)
  const password = decodeURIComponent(u.password)
  const path = decodeURIComponent(u.pathname).replace(/^\/+|\/+$/g, "")
  u.username = ""
  u.password = ""
  u.pathname = "/"
  u.search = ""
  u.hash = ""
  return Result.succeed({ url: u.toString().replace(/\/+$/, ""), user, password, database: path === "" ? null : path })
}

const PARSE_CODES: ReadonlySet<number> = new Set([6, 26, 27, 32, 33, 38, 41, 53, 69, 70, 72, 117, 131])

export class ClickHouseError extends Schema.TaggedError<ClickHouseError, { readonly brand: unique symbol }>()("ClickHouseError", {
  reason: Schema.String,
  status: Schema.Int,
  code: Schema.NullOr(Schema.Int),
}) {}

export const badRows = (e: ClickHouseError): boolean =>
  ((e.status === 400 || e.status === 500) && e.code !== null && PARSE_CODES.has(e.code)) || e.status === 413

export const setupError = (e: ClickHouseError): boolean => e.status >= 400 && e.status < 500 && e.status !== 408 && e.status !== 429 && !badRows(e)

export interface QueryOptions {
  readonly body?: string | undefined
  readonly settings?: Readonly<Record<string, string | number>> | undefined
  readonly inDatabase?: boolean | undefined
  readonly timeout?: Duration.Input | undefined
}

const GZIP_FROM = 1024
const gzip = (text: string) =>
  Effect.promise(() => new Response(new Blob([text]).stream().pipeThrough(new CompressionStream("gzip"))).arrayBuffer()).pipe(
    Effect.map((buffer) => new Uint8Array(buffer)),
  )

export const cleanError = (text: string): string =>
  text
    .replace(/\s*\(version [^()]*(?:\([^()]*\))?\)\s*$/, "")
    .replace(/^Code: (\d+)\. DB::Exception: /, "Code $1: ")
    .replace(/Stack trace[\s\S]*$/, "")
    .trim()
    .slice(0, 1024)

export const query = Effect.fnUntraced(function* (target: Target, statement: string, options: QueryOptions = {}) {
  const client = yield* HttpClient.HttpClient
  const params: Record<string, string> = {}
  if (options.inDatabase !== false && target.database !== "") params["database"] = target.database
  for (const [k, v] of Object.entries(options.settings ?? {})) params[k] = String(v)
  const headers: Record<string, string> = {}
  if (target.user !== "") headers["X-ClickHouse-User"] = target.user
  const password = Redacted.value(target.password)
  if (password !== "") headers["X-ClickHouse-Key"] = password
  let request = HttpClientRequest.post(`${target.url}/`)
  if (options.body === undefined) request = HttpClientRequest.bodyText(request, statement, "text/plain")
  else {
    params["query"] = statement
    if (options.body.length >= GZIP_FROM) {
      headers["Content-Encoding"] = "gzip"
      request = HttpClientRequest.bodyUint8Array(request, yield* gzip(options.body), "application/x-ndjson")
    } else request = HttpClientRequest.bodyText(request, options.body, "application/x-ndjson")
  }
  request = HttpClientRequest.setHeaders(HttpClientRequest.setUrlParams(request, params), headers)
  const unreachable = (why: string) => new ClickHouseError({ reason: `ClickHouse at ${target.url} couldn't be reached: ${why}`, status: 0, code: null })
  const response = yield* client.execute(request).pipe(
    Effect.mapError((e) => unreachable(e.reason._tag === "TransportError" ? (e.reason.description ?? e.message) : e.message)),
    Effect.timeoutOrElse({ duration: options.timeout ?? "30 seconds", orElse: () => Effect.fail(unreachable("timed out")) }),
  )
  const text = yield* response.text.pipe(Effect.orElseSucceed(() => ""))
  if (response.status < 200 || response.status >= 300) {
    const code = Number(response.headers["x-clickhouse-exception-code"])
    const reason = cleanError(text)
    return yield* new ClickHouseError({
      reason: reason === "" ? `HTTP ${response.status}` : reason,
      status: response.status,
      code: Number.isInteger(code) && code > 0 ? code : null,
    })
  }
  return text
})

export const statements = (sql: string): ReadonlyArray<string> =>
  sql
    .split("\n")
    .filter((l) => !l.trim().startsWith("--"))
    .join("\n")
    .split(/;\s*(?:\n|$)/)
    .map((s) => s.trim())
    .filter((s) => s !== "")

export const chTime = (iso: string): string =>
  Option.match(DateTime.make(iso), { onNone: () => "1970-01-01 00:00:00.000", onSome: (t) => DateTime.formatIso(t).replace("T", " ").replace("Z", "") })
