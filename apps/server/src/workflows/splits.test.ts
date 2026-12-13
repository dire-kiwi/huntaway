import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { SplitRandom } from "./engine/core.ts"
import * as B from "./tests/board.ts"

const abGraph = (split: Readonly<Record<string, unknown>>, paths = 2) => {
  const ports = "abcdefgh".slice(0, paths).split("")
  return B.g(
    [B.trig("t", "manual"), { id: "ab", kind: "split", ...split }, ...ports.map((p) => B.cond(`on_${p}`, "has_pr"))],
    ["t:out->ab", ...ports.map((p) => `ab:${p}->on_${p}`)].join(", "),
  )
}

describe("A/B tests", () => {
  it.effect("an A/B test takes a path by weight and keeps the task on it", () =>
    B.onBoard(
      Effect.gen(function* () {
        yield* B.workable()
        const [eng, w] = [yield* B.engine, yield* B.make(abGraph({ weights: [25, 75] }))]
        const run = (x: number) => eng.run(w.id, B.TASK).pipe(Effect.provideService(SplitRandom, Effect.succeed(x)))
        const r = yield* run(0.3)
        assert.deepStrictEqual(
          [r.state, r.nodes["ab"]?.port, r.nodes["ab"]?.text, r.nodes["on_a"]?.state, r.nodes["on_b"]?.state],
          ["done", "b", "B", "skipped", "done"],
        )
        assert.isTrue((yield* B.notices()).some((t) => t.includes("took path B of its A/B test ab (75% likely)")))
        assert.strictEqual((yield* run(0.1)).nodes["ab"]?.port, "b")
        yield* B.updateGraph(w.id, abGraph({ weights: [25, 0] }))
        assert.strictEqual((yield* run(0.99)).nodes["ab"]?.port, "a")
        yield* B.updateGraph(w.id, abGraph({ weights: [50, 50], each_run: true }))
        assert.deepStrictEqual([(yield* run(0.7)).nodes["ab"]?.port, (yield* run(0.2)).nodes["ab"]?.port], ["b", "a"])
        yield* B.updateGraph(w.id, abGraph({ weights: [10, 0, 10], each_run: true }, 3))
        assert.deepStrictEqual([(yield* run(0.999)).nodes["ab"]?.port, (yield* run(0.5)).nodes["ab"]?.port], ["c", "c"])
      }),
    ),
  )
})
