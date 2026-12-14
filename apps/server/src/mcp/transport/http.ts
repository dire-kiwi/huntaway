import { ByteSize, Clock, Effect, Option, Result, Schema, Stream } from "effect"
import { SecureRandom } from "effect/crypto"
import { Base64Url } from "effect/encoding"
import { HttpIncomingMessage, HttpRouter, HttpServerResponse } from "effect/http"
import type { HttpServerRequest } from "effect/http"
import { CallId, RunId } from "@huntaway/contracts"
import { accountName, parseAccount, recordedAudience } from "@huntaway/shared"
import { Identity } from "../../platform/Identity.ts"
import { RunDir } from "../../runs/RunDir.ts"
import { callParams, callResult, INVALID_REQUEST, PARSE_ERROR, readMessage, rpcError, rpcResult, toolError } from "../jsonrpc.ts"
import type { RpcId, RpcResponse } from "../jsonrpc.ts"
import { McpCallRepo } from "../McpCallRepo.ts"
import { McpServers } from "../McpServers.ts"
import { BOARD_SERVER, ServerName } from "../tool.ts"
import { ToolCalls } from "../ToolCalls.ts"

export const RETRY_MS = 5000
export const KEEPALIVE = "20 seconds"
const BODY_LIMIT = ByteSize.mebibytes(32)

const json = (status: number, body: unknown, headers?: Readonly<Record<string, string>>) =>
  HttpServerResponse.jsonUnsafe(body, headers === undefined ? { status } : { status, headers })
const notFound = json(404, { error: "not found" })
const notAllowed = json(405, rpcError(null, -32000, "Method not allowed"), { allow: "POST" })
const unknownEvent = json(404, rpcError(null, -32000, "unknown event id"))

const JsonValue = Schema.fromJsonString(Schema.Unknown)
const encodeJson = (value: unknown) => Schema.encodeEffect(JsonValue)(value).pipe(Effect.orDie)
const b64 = (value: unknown) => Effect.map(encodeJson(value ?? null), Base64Url.encode)
const unb64 = (text: string): Option.Option<unknown> =>
  Result.match(Base64Url.decodeString(text), { onFailure: () => Option.none(), onSuccess: (d) => Schema.decodeOption(JsonValue)(d) })

const eventId = Effect.fnUntraced(function* (server: ServerName, call: CallId, rpcId: RpcId, progress: RpcId | undefined) {
  return `${server}.${call}.${yield* b64(rpcId)}${progress === undefined ? "" : `.${yield* b64(progress)}`}`
})

const EVENT_ID = /^([a-z][a-z0-9_]*)\.([A-Za-z0-9_-]+)\.([A-Za-z0-9_-]*)(?:\.([A-Za-z0-9_-]*))?$/
const isRpcId = (u: unknown): u is RpcId => typeof u === "string" || typeof u === "number"

const parseEventId = (id: string) => {
  const m = EVENT_ID.exec(id)
  if (m === null || m[1] === undefined || m[2] === undefined || m[3] === undefined) return null
  const rpcId = Option.getOrUndefined(unb64(m[3]))
  const progress = m[4] === undefined ? undefined : Option.getOrUndefined(unb64(m[4]))
  return isRpcId(rpcId) && (m[4] === undefined || isRpcId(progress))
    ? { server: m[1], call: CallId.make(m[2]), rpcId, progress: isRpcId(progress) ? progress : undefined }
    : null
}

const messageEvent = (event: string, message: unknown) => Effect.map(encodeJson(message), (data) => `id: ${event}\nevent: message\ndata: ${data}\n\n`)

const reply = (stream: boolean, event: string, progress: RpcId | undefined, answer: Effect.Effect<RpcResponse>) => {
  if (!stream) return Effect.map(answer, (response) => json(200, response))
  const tick =
    progress === undefined
      ? Effect.succeed(": keepalive\n\n")
      : Effect.flatMap(Clock.currentTimeMillis, (ms) =>
          messageEvent(event, { jsonrpc: "2.0", method: "notifications/progress", params: { progressToken: progress, progress: Math.floor(ms / 1000) } }),
        )
  const ticks = Stream.tick(KEEPALIVE).pipe(Stream.mapEffect(() => tick, { concurrency: 1 }))
  const last = Stream.fromEffect(Effect.flatMap(answer, (response) => messageEvent(event, response)))
  const body = Stream.concat(Stream.make(`id: ${event}\nretry: ${RETRY_MS}\ndata: \n\n`), Stream.merge(ticks, last, { haltStrategy: "right" }))
  return Effect.succeed(HttpServerResponse.stream(Stream.encodeText(body), { contentType: "text/event-stream", headers: { "cache-control": "no-cache" } }))
}

export const McpHttpRoute = HttpRouter.use(
  Effect.fn(function* (router) {
    const identity = yield* Identity
    const dirs = yield* RunDir
    const servers = yield* McpServers
    const toolCalls = yield* ToolCalls
    const calls = yield* McpCallRepo
    const random = yield* SecureRandom.SecureRandom

    const board = (call: CallId, run: RunId, server: ServerName, rpcId: RpcId, tool: string, args: unknown) =>
      toolCalls.call({ call_id: call, run, server, tool, args }).pipe(
        Effect.flatMap((result) => callResult(result, server)),
        Effect.map((result) => rpcResult(rpcId, result)),
      )

    const resume = Effect.fnUntraced(function* (run: RunId, server: ServerName, last: string) {
      const event = parseEventId(last)
      if (event === null || event.server !== server) return unknownEvent
      yield* Effect.logInfo(`run=${run} reconnected for its ${server} call ${event.call}`)
      const found = yield* Effect.result(calls.find(event.call))
      if (Result.isFailure(found))
        return yield* reply(
          true,
          last,
          event.progress,
          Effect.succeed(rpcResult(event.rpcId, toolError(`The board couldn't look up this call: ${found.failure.message}. Call it again.`))),
        )
      const row = Option.getOrUndefined(found.success)
      if (row !== undefined && row.run_id !== run) return unknownEvent
      if (row === undefined)
        return yield* reply(
          true,
          last,
          event.progress,
          Effect.succeed(rpcResult(event.rpcId, toolError("The board's server restarted before this call ran, so it wasn't run: call it again."))),
        )
      return yield* reply(
        true,
        last,
        event.progress,
        board(event.call, run, server, event.rpcId, row.tool, Option.getOrNull(Schema.decodeOption(JsonValue)(row.args))),
      )
    })

    const serve = Effect.fnUntraced(function* (request: HttpServerRequest.HttpServerRequest) {
      const params = yield* HttpRouter.params
      const server = Schema.decodeUnknownOption(ServerName)(params["server"])
      if (Option.isNone(server) || params["run"] === undefined || !(yield* servers.known(server.value))) return notFound
      const run = RunId.make(params["run"])
      const auth = request.headers["authorization"]
      if (auth === undefined || !auth.startsWith("Bearer ") || !(yield* identity.isRunSecret(run, auth.slice("Bearer ".length))))
        return json(401, { error: "unauthorized" })
      const settings = yield* dirs.mcpRun(run)
      if (settings === null) return json(404, { error: "unknown run" })
      if (
        (settings.in_process && server.value === BOARD_SERVER) ||
        (!settings.desktop && server.value === "desktop") ||
        (settings.spaces !== true && server.value === "spaces") ||
        (settings.browser !== true && server.value === "browser") ||
        (settings.settings !== true && server.value === "settings")
      )
        return notFound
      if (request.method === "GET") {
        const last = request.headers["last-event-id"]
        return last === undefined ? notAllowed : yield* resume(run, server.value, last)
      }
      if (request.method !== "POST") return notAllowed
      const own = yield* servers.maxRequestBytes(server.value)
      const text = yield* Effect.option(Effect.provideService(request.text, HttpIncomingMessage.MaxBodySize, own === null ? BODY_LIMIT : ByteSize.bytes(own)))
      const body = Option.flatMap(text, (t) => Schema.decodeOption(JsonValue)(t))
      if (Option.isNone(body)) return json(400, rpcError(null, PARSE_ERROR, "Parse error"))
      if (Array.isArray(body.value)) return json(400, rpcError(null, INVALID_REQUEST, "batches aren't supported"))
      const message = readMessage(body.value)
      if (message._tag !== "Request" || message.method === "") return HttpServerResponse.empty({ status: 202 })
      if (message.method !== "tools/call") {
        const account = settings.github_account === null ? null : parseAccount(settings.github_account)
        return json(200, yield* servers.answer(server.value, recordedAudience(settings), message, account === null ? null : accountName(account), run))
      }
      const call = CallId.make(yield* random.uuidV4().pipe(Effect.orDie))
      const { name, args, progressToken } = callParams(message.params)
      const event = yield* eventId(server.value, call, message.id, progressToken)
      return yield* reply(
        (request.headers["accept"] ?? "").includes("text/event-stream"),
        event,
        progressToken,
        board(call, run, server.value, message.id, name, args),
      )
    })

    const handler = (request: HttpServerRequest.HttpServerRequest) => serve(request).pipe(Effect.annotateLogs({ module: "mcp" }))
    for (const method of ["POST", "GET", "DELETE"] as const) yield* router.add(method, "/api/mcp/:run/:server", handler)
  }),
)
