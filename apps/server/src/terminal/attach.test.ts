import { assert, describe, it } from "@effect/vitest"
import { Effect, Fiber, Queue, Ref, Stream, type Cause } from "effect"
import { TestClock } from "effect/testing"
import { fakeSocket } from "@huntaway/testing"
import { MAX_UNACKED, PING, relay } from "./attach.ts"
import type { PtyProcess } from "./Pty.ts"

const bytes = (s: string) => new TextEncoder().encode(s)
const text = (frame: unknown) => (frame instanceof Uint8Array ? new TextDecoder().decode(frame) : String(frame))
const settle = Effect.gen(function* () {
  for (let i = 0; i < 20; i++) yield* Effect.yieldNow
})

const start = Effect.gen(function* () {
  const [out, typed, sizes, s, pings] = [
    yield* Queue.unbounded<Uint8Array, Cause.Done>(),
    yield* Queue.unbounded<string>(),
    yield* Queue.unbounded<string>(),
    yield* fakeSocket,
    yield* Ref.make(0),
  ]
  const pty: PtyProcess = {
    output: Stream.fromQueue(out),
    write: (data) => Queue.offer(typed, new TextDecoder().decode(data)).pipe(Effect.asVoid),
    resize: (cols, rows) => Queue.offer(sizes, `${cols}x${rows}`).pipe(Effect.asVoid),
    exited: Effect.void,
  }
  return {
    pty,
    out,
    typed,
    sizes,
    ...s,
    pings,
    fiber: yield* relay(
      pty,
      s.reader,
      s.writer,
      Ref.update(pings, (n) => n + 1),
    ).pipe(Effect.forkChild),
  }
})
type Ctx = Effect.Success<typeof start>
const relayTest = (name: string, f: (t: Ctx) => Generator<Effect.Effect<unknown, object | string>, void, never>) =>
  it.effect(name, () => Effect.flatMap(start, (t) => Effect.gen(() => f(t))))

describe("relay", () => {
  relayTest("relays output, input, resizes, and flow-control backpressure until session ends", function* (t) {
    yield* Queue.offer(t.out, bytes("$ "))
    assert.strictEqual(text(yield* Queue.take(t.sent)), "$ ")
    yield* t.send(bytes("ls\r"))
    assert.strictEqual(yield* Queue.take(t.typed), "ls\r")
    for (const msg of ['{"type":"resize","cols":1,"rows":30}', "not json", '{"type":"resize","cols":120,"rows":40}', '{"type":"resize","cols":5000,"rows":40}'])
      yield* t.send(msg)
    assert.deepStrictEqual([yield* Queue.take(t.sizes), yield* Queue.take(t.sizes)], ["120x40", "1000x40"])
    const chunk = new Uint8Array(MAX_UNACKED / 3)
    for (let i = 0; i < 4; i++) yield* Queue.offer(t.out, chunk)
    for (let i = 0; i < 3; i++) yield* Queue.take(t.sent)
    yield* settle
    assert.strictEqual(yield* Queue.size(t.sent), 0)
    yield* t.send('{"type":"ack","bytes":0}')
    yield* settle
    assert.strictEqual(yield* Queue.size(t.sent), 0)
    yield* t.send(`{"type":"ack","bytes":${chunk.length}}`)
    assert.strictEqual(text(yield* Queue.take(t.sent)).length, chunk.length)
    yield* Queue.end(t.out)
    assert.strictEqual(yield* Fiber.join(t.fiber), "ended")
  })

  relayTest("pings every 15s, closes silent board after pong + 1m, and keeps board that never ponged", function* (t) {
    yield* TestClock.adjust("15 seconds")
    assert.strictEqual(yield* Queue.take(t.sent), PING)
    yield* t.send('{"type":"pong"}')
    yield* settle
    for (let i = 0; i < 4; i++) {
      yield* TestClock.adjust("15 seconds")
      assert.strictEqual(yield* Queue.take(t.sent), PING)
    }
    yield* TestClock.adjust("15 seconds")
    assert.deepStrictEqual([yield* Fiber.join(t.fiber), yield* Ref.get(t.pings)], ["silent", 5])
    const t2 = yield* start
    yield* TestClock.adjust("10 minutes")
    yield* settle
    assert.deepStrictEqual([t2.fiber.pollUnsafe(), yield* Ref.get(t2.pings)], [undefined, 40])
    yield* t2.hangUp
    assert.strictEqual(yield* Fiber.join(t2.fiber), "closed")
  })
})
