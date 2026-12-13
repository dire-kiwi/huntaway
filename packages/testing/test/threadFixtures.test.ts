import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import {
  type AnyThreadEvent,
  applyEvents,
  initialState,
  ItemPage,
  itemPage,
  Snapshot,
  snapshotWindow,
  Thread,
  ThreadEvent,
  ThreadMessage,
  withPage,
} from "@huntaway/contracts"
import { Effect, Option, Path, Schema } from "effect"
import { type JsonObject, readJsonFile, readJsonLines, readThreadScenario, threadFixturesDir, threadScenarios } from "../src/threadFixtures.ts"

const decode = <S extends Schema.ConstraintDecoder<unknown>>(schema: S) => {
  const decodeOption = Schema.decodeUnknownOption(schema)
  return (input: unknown): S["Type"] | null => Option.getOrNull(decodeOption(input))
}
const [decodeEvent, decodeMessage, decodeThread] = [decode(ThreadEvent), decode(ThreadMessage), decode(Thread)]

const leftOutTypes = new Set(["thread.updated", "turn.started", "turn.completed", "items.removed"])
const leftOutKeys: Readonly<Record<string, ReadonlyArray<string>>> = {
  user_message: ["turn_id", "client_id", "queued"],
  turn_result: ["turn_id", "usage", "session"],
  question: ["turn_id", "user_messages"],
}
const isObject = (v: unknown): v is JsonObject => typeof v === "object" && v !== null && !Array.isArray(v)
const kept = (v: unknown): unknown => {
  if (!isObject(v)) return v
  const keys = leftOutKeys[typeof v["type"] === "string" ? v["type"] : ""] ?? ["turn_id"]
  return Object.fromEntries(Object.entries(v).filter(([k]) => !keys.includes(k)))
}
const keptEvent = (event: JsonObject): JsonObject =>
  "item" in event ? { ...event, item: kept(event["item"]) } : "request" in event ? { ...event, request: kept(event["request"]) } : event

const toEvents = (raw: ReadonlyArray<JsonObject>) =>
  raw.flatMap((e): ReadonlyArray<AnyThreadEvent> => {
    const m = decodeMessage(e)
    return m === null || m.type === "snapshot" || m.type === "preview" || !("thread_id" in m) ? [] : [m]
  })

describe("the recorded sessions", () => {
  it.effect("there are 22 Claude and 20 Codex scenarios, each with its files", () =>
    Effect.gen(function* () {
      const scenarios = yield* threadScenarios
      assert.strictEqual(scenarios.filter((s) => s.harness === "claude").length, 22)
      assert.strictEqual(scenarios.filter((s) => s.harness === "codex").length, 20)
      for (const scenario of scenarios) {
        const data = yield* readThreadScenario(scenario)
        assert.isAbove(data.session.length, 0, scenario.dir)
        assert.isAbove(data.expected.length, 0, scenario.dir)
        assert.isString(data.fixture["description"], scenario.dir)
      }
    }).pipe(Effect.provide(NodeServices.layer)),
  )

  it.effect("every expected event decodes, as its own type where the protocol declares it, losing only what the port leaves out", () =>
    Effect.gen(function* () {
      let declared = 0
      for (const scenario of yield* threadScenarios) {
        const { expected } = yield* readThreadScenario(scenario)
        expected.forEach((raw, line) => {
          const where = `${scenario.harness}/${scenario.name}/expected.jsonl:${line + 1}`
          assert.isNotNull(decodeMessage(raw), `${where}: not a stream message`)
          if (leftOutTypes.has(String(raw["type"]))) return
          declared++
          assert.deepStrictEqual(decodeEvent(raw), keptEvent(raw), `${where}: refused, or lost more than the port leaves out`)
        })
      }
      assert.strictEqual(declared, 695)
    }).pipe(Effect.provide(NodeServices.layer)),
  )

  it.effect("every scenario's events fold, each update finding what it updates, and fold the same delivered twice", () =>
    Effect.gen(function* () {
      for (const scenario of yield* threadScenarios) {
        const { expected } = yield* readThreadScenario(scenario)
        const where = `${scenario.harness}/${scenario.name}`
        const thread = decodeThread(expected.find((e) => e["type"] === "thread.updated")?.["thread"])
        assert.isNotNull(thread, where)
        if (thread === null) continue
        const events = toEvents(expected)
        assert.strictEqual(events.length, expected.length, where)
        let state = initialState(thread)
        for (const event of events) {
          const before = state
          state = applyEvents(state, [event])
          if (event.type === "item.updated" && "item_id" in event)
            assert.isTrue(
              before.items.some((i) => i.id === event.item_id),
              `${where}: ${event.seq}`,
            )
          if (event.type === "request.resolved" && "request_id" in event)
            assert.isTrue(
              before.requests.some((r) => r.id === event.request_id),
              `${where}: ${event.seq}`,
            )
        }
        assert.strictEqual(state.seq, expected.findLast((e) => e["type"] !== "delta")?.["seq"], where)
        assert.deepStrictEqual(
          applyEvents(
            initialState(thread),
            events.flatMap((e) => [e, e]),
          ),
          state,
          where,
        )
        assert.deepStrictEqual(
          applyEvents(
            initialState(thread),
            events.filter((e) => e.type !== "delta"),
          ).items,
          state.items,
          where,
        )
      }
    }).pipe(Effect.provide(NodeServices.layer)),
  )
})

const example = (name: string) => Effect.map(Path.Path, (path) => path.join(threadFixturesDir, "examples", name))

describe("the protocol's examples", () => {
  const examples = Effect.gen(function* () {
    const raw = yield* readJsonLines(yield* example("thread.events.jsonl"))
    const events = toEvents(raw)
    const whole = decode(Snapshot)(yield* readJsonFile(yield* example("thread.snapshot.json")))
    const window = decode(Snapshot)(yield* readJsonFile(yield* example("thread.window.json")))
    const page = decode(ItemPage)(yield* readJsonFile(yield* example("thread.page.json")))
    assert.strictEqual(events.length, raw.length)
    assert.isNotNull(whole)
    assert.isNotNull(window)
    assert.isNotNull(page)
    return { raw, events, whole, window, page }
  }).pipe(Effect.provide(NodeServices.layer))

  it.effect("the thread's events fold into thread.snapshot.json, and the same with every event delivered twice", () =>
    Effect.gen(function* () {
      const { events, whole } = yield* examples
      if (whole === null) return
      assert.deepStrictEqual(applyEvents(initialState(whole.thread), events), whole)
      assert.deepStrictEqual(
        applyEvents(
          initialState(whole.thread),
          events.flatMap((e) => [e, e]),
        ),
        whole,
      )
    }),
  )

  it.effect("their seqs go up by one, and a delta's is the last saved event's", () =>
    Effect.gen(function* () {
      const { raw } = yield* examples
      let seq = 0
      for (const e of raw) assert.strictEqual(e["seq"], e["type"] === "delta" ? seq : ++seq)
    }),
  )

  it.effect("thread.window.json is the snapshot's window of 8, thread.page.json its page of 3 before 5, and the two the window of 11", () =>
    Effect.gen(function* () {
      const { whole, window, page } = yield* examples
      if (whole === null || window === null || page === null) return
      assert.deepStrictEqual(snapshotWindow(whole, 8), window)
      assert.deepStrictEqual(itemPage(whole, 5, 3), page)
      assert.deepStrictEqual(withPage(window, page), snapshotWindow(whole, 11))
    }),
  )
})
