import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect } from "effect"
import { fakeGitHub, TestBoard } from "@huntaway/testing"
import { compare, EVENTS, seenNothing } from "./prWatch/pr.ts"
import { PrWatch } from "./PrWatch.ts"
import { github, pull7 } from "./tests/pullRequests.ts"

const threads = (n: number) =>
  Array.from({ length: n }, (_, i) => ({
    path: "a.rs",
    comments: [
      {
        id: `T${i}`,
        author: "carol",
        body: "x",
        createdAt: `2026-10-31T01:${String(Math.floor(i / 60)).padStart(2, "0")}:${String(i % 60).padStart(2, "0")}Z`,
        line: i,
      },
    ],
  }))

describe("PrWatch", () => {
  it.effect("reads every page of review threads", () =>
    Effect.gen(function* () {
      const fake = yield* fakeGitHub(github([pull7({ reviewThreads: threads(250) })]))
      yield* Effect.gen(function* () {
        const pr = yield* (yield* PrWatch).read({ target: { host: "github.com", owner: "o", name: "r", number: 7 }, account: null }).pipe(Effect.orDie)
        const cursors = (yield* fake.calls).filter((c) => c.args[1] === "graphql").map((c) => c.args.find((a) => a.startsWith("after=")) ?? null)
        assert.deepStrictEqual([cursors, pr.remarks.length], [[null, "after=100", "after=200"], 250])
        const seen = { ...seenNothing, remarks: pr.remarks.slice(0, 249).map((r) => r.id) }
        assert.strictEqual(compare(seen, pr, [...EVENTS]).news?.news.comments?.[0]?.line, 249)
      }).pipe(Effect.provide(TestBoard({ ghBin: fake.bin })))
    }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
  )
})
