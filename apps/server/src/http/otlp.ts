import { ByteSize, DateTime, Effect, Option, Schema, Stream } from "effect"
import { HttpIncomingMessage, HttpRouter, HttpServerResponse } from "effect/http"
import type { HttpServerRequest } from "effect/http"
import { RunId } from "@huntaway/contracts"
import { Identity } from "../platform/Identity.ts"
import { Telemetry } from "../platform/Telemetry.ts"
import { mapRequest, OTLP_MAX_BODY } from "../platform/telemetry/otlp.ts"

const json = (status: number, body: unknown) => HttpServerResponse.jsonUnsafe(body, { status })
const JsonValue = Schema.fromJsonString(Schema.Unknown)
class TooBig extends Schema.TaggedError<TooBig, { readonly brand: unique symbol }>()("TooBig", {}) {}

const gunzip = (bytes: Uint8Array) =>
  Stream.fromReadableStream({
    evaluate: () => new Blob([bytes]).stream().pipeThrough(new DecompressionStream("gzip")),
    onError: () => new TooBig(),
  }).pipe(
    Stream.runFoldEffect(
      () => ({ chunks: [] as Array<Uint8Array>, size: 0 }),
      (acc, chunk: Uint8Array) =>
        acc.size + chunk.length > OTLP_MAX_BODY ? Effect.fail(new TooBig()) : Effect.succeed({ chunks: [...acc.chunks, chunk], size: acc.size + chunk.length }),
    ),
    Effect.map(({ chunks, size }) => {
      const out = new Uint8Array(size)
      let at = 0
      for (const c of chunks) {
        out.set(c, at)
        at += c.length
      }
      return out
    }),
  )

export const OtlpRoute = HttpRouter.use(
  Effect.fn(function* (router) {
    const identity = yield* Identity
    const telemetry = yield* Telemetry
    const serve = Effect.fnUntraced(function* (request: HttpServerRequest.HttpServerRequest) {
      const { run: runParam, signal } = yield* HttpRouter.params
      if (runParam === undefined || (signal !== "logs" && signal !== "metrics" && signal !== "traces")) return json(404, { error: "not found" })
      const run = RunId.make(runParam)
      const auth = request.headers["authorization"]
      if (auth === undefined || !auth.startsWith("Bearer ") || !(yield* identity.isRunSecret(run, auth.slice("Bearer ".length))))
        return json(401, { error: "unauthorized" })
      if (!(request.headers["content-type"] ?? "").includes("json")) return json(415, { error: "only OTLP/JSON is taken" })
      const raw = yield* Effect.option(Effect.provideService(request.arrayBuffer, HttpIncomingMessage.MaxBodySize, ByteSize.bytes(OTLP_MAX_BODY)))
      if (Option.isNone(raw)) return json(413, { error: "over 4 MB" })
      const gzipped = (request.headers["content-encoding"] ?? "").includes("gzip")
      const body = gzipped ? yield* Effect.option(gunzip(new Uint8Array(raw.value))) : Option.some(new Uint8Array(raw.value))
      if (Option.isNone(body)) return json(413, { error: "over 4 MB" })
      if (signal !== "logs") return json(200, {})
      const value = Schema.decodeOption(JsonValue)(new TextDecoder().decode(body.value))
      if (Option.isNone(value)) return json(400, { error: "not JSON" })
      yield* telemetry.agentEvents(run, mapRequest(value.value, DateTime.formatIso(yield* DateTime.now)))
      return json(200, {})
    })
    yield* router.add("POST", "/api/otlp/:run/v1/:signal", (request) => serve(request).pipe(Effect.annotateLogs({ module: "telemetry" })))
  }),
)
