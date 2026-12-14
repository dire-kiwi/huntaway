import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { Timestamp } from "@huntaway/contracts"
import { TestMcp } from "@huntaway/testing"
import { Threads } from "../../threads/Threads.ts"
import { agentOf, bound, deep, eq, inc, profile } from "./tests/board.ts"

const AT = Timestamp.make("2026-11-22T00:00:00.000Z")

describe("a2ui tools", () => {
  it.effect("give the rules, and check a reply after the thread's earlier blocks", () =>
    Effect.gen(function* () {
      const me = yield* agentOf(yield* profile("personal"))
      const m = bound(me)
      const rules = yield* m.call("a2ui_rules", {})
      assert.isTrue(rules._tag === "Ok" && typeof rules.value === "string" && rules.value.startsWith("# Interactive replies on the Huntaway board"))

      const update = '<a2ui>\nsurface("pick", update=true)\nroot = Text("Done")\n</a2ui>'
      const add = (id: string, text: string, parent_id?: string) =>
        Effect.flatMap(Threads, (t) =>
          t.appendFromAgent(me.run.task_id, [
            { type: "item.added", item: { id, type: "assistant_message", text, created_at: AT, ...(parent_id === undefined ? {} : { parent_id }) } },
          ]),
        )
      eq((yield* m.ok("a2ui_check", { text: update }))["ok"], false)
      yield* add("s1", 'Sub:\n<a2ui>\nsurface("pick")\nroot = Text("sub")\n</a2ui>', "call-1")
      eq((yield* m.ok("a2ui_check", { text: update }))["ok"], false)
      yield* add("m1", 'Pick one:\n<a2ui>\nsurface("pick")\nroot = Button(Text("A"), action=Event("a"))\n</a2ui>')
      deep(yield* m.ok("a2ui_check", { text: update }), { ok: true, blocks: 1, surfaces: ["pick"] })
      const bad = yield* m.ok("a2ui_check", { text: "<a2ui>\nroot = Nope()\n</a2ui>" })
      eq(bad["ok"], false)
      inc(String(bad["error"]), "Nope")
    }).pipe(Effect.provide(TestMcp())),
  )
})
