import { assert } from "@effect/vitest"
import { Effect, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { CallId } from "@huntaway/contracts"
import type { BoardEvent, Profile, TaskId } from "@huntaway/contracts"
import { fakeAgent } from "@huntaway/testing"
import type { FakeAgent } from "@huntaway/testing"
import { Events } from "../../../platform/Events.ts"
import { callResult } from "../../jsonrpc.ts"
import { ToolCalls } from "../../ToolCalls.ts"
import { assistant, profile, project, task } from "./board.ts"

export interface Caller {
  readonly profile: Profile
  readonly task: TaskId
  readonly agent: FakeAgent
}

export const caller = (name = "p", projectName?: string) =>
  Effect.gen(function* () {
    const p = yield* profile(name)
    const t =
      projectName === undefined
        ? yield* assistant(p)
        : (yield* task(
            yield* project(
              p,
              projectName,
              projectName
                .replace(/[^A-Za-z]/g, "")
                .slice(0, 3)
                .toUpperCase() || "PRJ",
            ),
            `${name}'s task`,
          )).id
    return { profile: p, task: t, agent: yield* fakeAgent({ task: t }) } satisfies Caller
  })

const Said = Schema.Struct({
  content: Schema.Array(Schema.Struct({ type: Schema.String, text: Schema.String })),
  structuredContent: Schema.optional(Schema.Unknown),
  isError: Schema.optional(Schema.Boolean),
})

export interface Answer {
  readonly v: unknown
  readonly error: boolean
  readonly text: string
}

export const tool = (c: Caller, name: string, args: unknown, server: string) =>
  Effect.gen(function* () {
    const id = CallId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    const out = yield* callResult(yield* (yield* ToolCalls).call({ call_id: id, run: c.agent.run.id, server, tool: name, args }), server)
    if (!Schema.is(Said)(out)) return assert.fail("not a tool's result")
    const text = out.content.map((x) => x.text).join("")
    return { v: out.structuredContent ?? text, error: out.isError === true, text } satisfies Answer
  })

export const ok = (c: Caller, name: string, args: unknown, server: string) =>
  Effect.map(tool(c, name, args, server), (a) => (a.error ? assert.fail(`${name} failed: ${a.text}`) : a.v))
export const refused = (c: Caller, name: string, args: unknown, server: string) =>
  Effect.map(tool(c, name, args, server), (a) => (a.error ? a.text : assert.fail(`${name} didn't fail: ${a.text}`)))

export const since = Effect.gen(function* () {
  const events = yield* Events
  const from = { boot: events.boot, seq: yield* events.seq }
  return {
    seen: Effect.scoped(
      Effect.map(events.watch(from), (w): ReadonlyArray<Readonly<Record<string, unknown>>> =>
        (w.replay ?? []).map((e: BoardEvent) => Object.fromEntries(Object.entries(e).filter(([k]) => k !== "seq"))),
      ),
    ),
  }
})
