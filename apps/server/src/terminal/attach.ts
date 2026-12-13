import { Clock, Effect, Option, Queue, Ref, Schema, Stream } from "effect"
import type { Socket } from "effect/socket"
import { TerminalClientFrame } from "@huntaway/contracts"
import type { PtyFailed, PtyProcess } from "./Pty.ts"
import { resize } from "./tmux.ts"

export const MAX_UNACKED = 384 * 1024
export const PING_EVERY = "15 seconds"
export const PONG_WITHIN_MS = 60_000
export const READY = '{"type":"ready"}'
export const PING = '{"type":"ping"}'
export type RelayEnd = "ended" | "closed" | "silent"

const decodeFrame = Schema.decodeUnknownOption(Schema.fromJsonString(TerminalClientFrame))

export const relay = Effect.fnUntraced(function* (
  pty: PtyProcess,
  reader: Socket.Reader,
  writer: Socket.Writer,
  onPing: Effect.Effect<void>,
): Effect.fn.Return<RelayEnd, PtyFailed> {
  const unacked = yield* Ref.make(0)
  const acked = yield* Queue.sliding<void>(1)
  const pongedAt = yield* Ref.make<number | null>(null)
  const output = pty.output.pipe(
    Stream.runForEach((chunk) =>
      Effect.gen(function* () {
        while ((yield* Ref.get(unacked)) >= MAX_UNACKED) yield* Queue.take(acked)
        yield* writer.write(chunk)
        yield* Ref.update(unacked, (n) => n + chunk.length)
      }),
    ),
    Effect.as<RelayEnd>("ended"),
    Effect.catchTag("SocketError", () => Effect.succeed<RelayEnd>("closed")),
  )
  const frame = Effect.fnUntraced(function* (data: Uint8Array | string) {
    if (typeof data !== "string") return yield* pty.write(data)
    const f = Option.getOrUndefined(decodeFrame(data))
    if (f === undefined) return yield* Effect.void
    if (f.type === "resize") {
      const to = resize(f.cols, f.rows)
      if (to !== null) yield* pty.resize(to.cols, to.rows)
    } else if (f.type === "pong") yield* Ref.set(pongedAt, yield* Clock.currentTimeMillis)
    else if (f.bytes >= 0) {
      yield* Ref.update(unacked, (n) => Math.max(0, n - f.bytes))
      yield* Queue.offer(acked, undefined)
    }
    return yield* Effect.void
  })
  const input = reader.pull.pipe(
    Effect.flatMap((frames) => Effect.forEach(frames, frame, { concurrency: 1, discard: true })),
    Effect.forever,
    Effect.orElseSucceed((): RelayEnd => "closed"),
  )
  const ping = Effect.gen(function* () {
    yield* Effect.sleep(PING_EVERY)
    const ponged = yield* Ref.get(pongedAt)
    if (ponged !== null && (yield* Clock.currentTimeMillis) - ponged > PONG_WITHIN_MS) return false
    yield* onPing
    yield* writer.write(PING).pipe(Effect.ignore)
    return true
  }).pipe(Effect.repeat({ while: (alive) => alive }), Effect.as<RelayEnd>("silent"))
  return yield* Effect.raceAllFirst([output, input, ping])
})
