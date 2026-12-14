import { applyEvents, initialState, type NewEvent, type SavedEvent, type Snapshot, TaskId, ThreadEvent, Timestamp } from "@huntaway/contracts"
import { readThreadScenario, type ThreadScenarioData, threadScenarios } from "@huntaway/testing"
import { Effect, Option, Schema } from "effect"

export const thread = TaskId.make("thread")
export const at = Timestamp.make("2026-11-01T00:00:00.000Z")

export const opt =
  <S extends Schema.ConstraintDecoder<unknown>>(schema: S) =>
  (input: unknown): S["Type"] | null =>
    Option.getOrNull(Schema.decodeUnknownOption(schema)(input))

const decodeEvent = opt(ThreadEvent)

export const appendEvents = (snapshot: Snapshot, events: ReadonlyArray<NewEvent>): Snapshot =>
  events.reduce<Snapshot>((s, e) => applyEvents(s, [{ ...e, thread_id: thread, seq: s.seq + 1 } satisfies SavedEvent]), snapshot)

export const expectedOf = (data: ThreadScenarioData, harness: "claude" | "codex"): Snapshot =>
  data.expected.reduce<Snapshot>(
    (s, raw) => {
      const e = raw["type"] === "delta" ? null : decodeEvent(raw)
      return e === null ? s : applyEvents(s, [{ ...e, thread_id: thread, seq: s.seq + 1 }])
    },
    initialState({ id: thread, harness, status: "idle", created_at: at }),
  )

export const loadScenarios = <Step>(harness: "claude" | "codex", stepsOf: (data: ThreadScenarioData) => ReadonlyArray<Step>) =>
  Effect.flatMap(threadScenarios, (all) =>
    Effect.forEach(
      all.filter((s) => s.harness === harness),
      (s) => Effect.map(readThreadScenario(s), (data) => ({ data, steps: stepsOf(data) })),
      { concurrency: 1 },
    ),
  )
