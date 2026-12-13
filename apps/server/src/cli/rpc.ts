import { Config, Console, Effect, FileSystem, Layer, Option, Path, Schema, SchemaAST, Stream } from "effect"
import { FetchHttpClient, Headers } from "effect/http"
import { RpcClient, RpcMiddleware } from "effect/rpc"
import { Auth, Forbidden, HostRpcs, HubRpcs, PublicRpcs, RpcNdjson, Unauthorized } from "@huntaway/contracts"
import { CliExit, cliFail } from "./common.ts"

export const CliRpcs = PublicRpcs.merge(HostRpcs, HubRpcs)

export const httpRpcClientLayer = (url: string, token: string) =>
  Layer.mergeAll(
    RpcClient.layerProtocolHttp({ url: `${url.replace(/\/+$/, "")}/api/rpc` }).pipe(Layer.provide(FetchHttpClient.layer), Layer.provide(RpcNdjson)),
    RpcMiddleware.layerClient(Auth, ({ next, request }) => next({ ...request, headers: Headers.set(request.headers, "authorization", `Bearer ${token}`) })),
  )

const fail = (code: 1 | 2, message: string) => cliFail("huntaway rpc", message, code)
const LIVE_PORTS = new Set(["7878", "7879"])
const MessageJson = Schema.fromJsonString(Schema.Unknown)
const ENV_LINE = /^\s*(?:export\s+)?(HUNTAWAY_TEST_\w+)=(.*)$/
const worktreeEnv = new URL("../../../../.huntaway-test-env", import.meta.url)

const findServer = Effect.fn("rpc.findServer")(function* (given: Option.Option<string>) {
  const fs = yield* FileSystem.FileSystem
  const path = yield* Path.Path
  const fromVariable = yield* Config.String("HUNTAWAY_TEST_ENV").pipe(Config.option)
  const candidates = Option.isSome(given)
    ? [given.value]
    : Option.isSome(fromVariable)
      ? [fromVariable.value]
      : [path.resolve(".huntaway-test-env"), yield* path.fromFileUrl(worktreeEnv).pipe(Effect.orDie)]
  let file: string | undefined
  for (const candidate of candidates) {
    const info = yield* fs.stat(candidate).pipe(Effect.option)
    if (Option.isSome(info)) {
      file = info.value.type === "Directory" ? path.join(candidate, "env") : candidate
      break
    }
  }
  if (file === undefined)
    return yield* fail(
      1,
      Option.isSome(given) || Option.isSome(fromVariable)
        ? `no env file at ${candidates.join(" or ")} (is the test server stopped?)`
        : "no test server: start one with scripts/test-server.sh, or pass --env <data dir>/env",
    )
  const text = yield* fs.readFileString(file).pipe(Effect.catch(() => fail(1, `can't read ${file} (is the test server stopped?)`)))
  const vars = new Map<string, string>()
  for (const line of text.split("\n")) {
    const m = ENV_LINE.exec(line)
    if (m?.[1] !== undefined && m[2] !== undefined) vars.set(m[1], m[2].trim().replace(/^(['"])(.*)\1$/, "$2"))
  }
  const url = vars.get("HUNTAWAY_TEST_URL")
  const token = vars.get("HUNTAWAY_TEST_TOKEN")
  if (url === undefined || !token) return yield* fail(1, `${file} has no HUNTAWAY_TEST_URL or HUNTAWAY_TEST_TOKEN`)
  const parsed = URL.parse(url)
  if (parsed === null || parsed.protocol !== "http:" || !["127.0.0.1", "localhost"].includes(parsed.hostname))
    return yield* fail(1, `${url} isn't a test server: only servers on http://127.0.0.1 are allowed`)
  if (LIVE_PORTS.has(parsed.port)) return yield* fail(1, `${url} is a live board's port, not a test server's`)
  return { url, token }
})

const call = Effect.fn("rpc.call")(
  function* (method: string, json: Option.Option<string>, env: Option.Option<string>) {
    const rpc = CliRpcs.requests.get(method)
    if (rpc === undefined) return yield* fail(2, `no method ${method} (huntaway rpc --list lists them)`)
    const text = SchemaAST.isVoid(rpc.payloadSchema.ast)
      ? Option.isNone(json) || json.value.trim() === "{}"
        ? undefined
        : json.value
      : Option.getOrElse(json, () => "{}")
    const payload =
      text === undefined
        ? undefined
        : yield* Schema.decodeEffect(Schema.fromJsonString(rpc.payloadSchema))(text).pipe(
            Effect.catch((e) => fail(2, `${method} doesn't take that payload: ${e.message}`)),
          )
    const server = yield* findServer(env)
    const client = yield* RpcClient.make(CliRpcs, { flatten: true }).pipe(
      Effect.provideContext(yield* Layer.build(httpRpcClientLayer(server.url, server.token))),
    )
    const errorJson = Schema.fromJsonString(Schema.Union([rpc.errorSchema, Unauthorized, Forbidden]))
    const failed = (error: unknown) =>
      Schema.encodeUnknownEffect(errorJson)(error).pipe(
        Effect.flatMap(Console.error),
        Effect.catch(() => Console.error(`huntaway rpc: ${String(error)} (is the test server running?)`)),
        Effect.andThen(Effect.fail(new CliExit({ code: 1 }))),
      )
    const result = client(rpc._tag, payload)
    if (Stream.isStream(result)) {
      const messages: Stream.Stream<unknown, unknown> = result
      return yield* messages.pipe(
        Stream.mapEffect((value) => Schema.encodeEffect(MessageJson)(value).pipe(Effect.flatMap(Console.log)), { concurrency: 1 }),
        Stream.runDrain,
        Effect.catch(failed),
      )
    }
    const value = yield* result.pipe(Effect.catch(failed))
    if (value === undefined) return yield* Effect.void
    return yield* Schema.encodeUnknownEffect(Schema.fromJsonString(rpc.successSchema, { space: 2 }))(value).pipe(Effect.flatMap(Console.log), Effect.orDie)
  },
  Effect.scoped,
  Effect.catchDefect((defect) => fail(1, `the call failed: ${String(defect)}`)),
)

export const rpc = ({
  method,
  json,
  env,
  list,
}: {
  readonly method: Option.Option<string>
  readonly json: Option.Option<string>
  readonly env: Option.Option<string>
  readonly list: boolean
}) =>
  list
    ? Console.log([...CliRpcs.requests.keys()].toSorted().join("\n"))
    : Option.isNone(method)
      ? fail(2, "usage: huntaway rpc <method> [json], or huntaway rpc --list")
      : call(method.value, json, env)
