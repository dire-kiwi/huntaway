import { assert, describe, it } from "@effect/vitest"
import { AgentConfigId, Timestamp } from "@huntaway/contracts"
import { FAKE_CODEX, TestPlatform } from "@huntaway/testing"
import { Effect, Layer, Result } from "effect"
import { AgentConfigRepo } from "../../profiles/AgentConfigRepo.ts"
import type { AgentConfigRow } from "../../profiles/AgentConfigRepo.ts"
import { CodexQueries } from "../CodexQueries.ts"
import { CodexQueriesLive } from "./CodexQueriesLive.ts"
import { rateLimits, titleModel } from "./queries.ts"
import type { CodexModel } from "./queries.ts"

const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const codex: AgentConfigRow = {
  id: AgentConfigId.make("cx"),
  name: "Codex",
  config_dir: "~/.codex-test",
  agent: "codex",
  command: null,
  show_usage: true,
  restart_window: false,
  api_url: null,
  has_api_key: false,
  has_management_key: false,
  created_at: Timestamp.make("2026-11-12T00:00:00.000Z"),
}
const live = <A, E>(effect: Effect.Effect<A, E, CodexQueries | AgentConfigRepo>, codexBin = FAKE_CODEX) =>
  effect.pipe(Effect.provide(CodexQueriesLive.pipe(Layer.provideMerge(AgentConfigRepo.layer), Layer.provideMerge(TestPlatform({ codexBin })))))
const ids = (rl: unknown) => rateLimits(rl).map((l) => [l.id, l.label])
const win = (mins: number | null) => ({ usedPercent: 10, windowDurationMins: mins, resetsAt: 1793521800 })
const model = (id: string, description: string, is_default = false, efforts = ["low", "medium", "high"]): CodexModel => ({
  id,
  name: id,
  description,
  is_default,
  efforts,
  default_effort: "medium",
})

describe("CodexQueries", () => {
  it.live("lists models, skills, rate limits, writes a title, serves configModels, and detects missing binary", () =>
    Effect.gen(function* () {
      yield* live(
        Effect.gen(function* () {
          const queries = yield* CodexQueries
          const repo = yield* AgentConfigRepo
          eq(
            (yield* queries.models(codex)).map((m) => [m.id, m.is_default]),
            [
              ["gpt-fake", true],
              ["gpt-fake-mini", false],
            ],
          )
          eq(
            (yield* queries.skills(codex, null)).map((s) => s.name),
            ["fake-skill"],
          )
          const limits = yield* queries.rateLimits(codex)
          eq([limits.plan, limits.limits.map((l) => l.id)], ["plus", ["session", "weekly"]])
          const answer = yield* queries.title(codex, "/", "Write a title.", "<task>\nx\n</task>")
          assert.isTrue(Result.isSuccess(answer.reply))
          assert.isNotNull(answer.spent)

          yield* repo.insert(codex.id, codex.created_at, { name: "Codex", config_dir: codex.config_dir, agent: "codex" })
          yield* repo.insert(AgentConfigId.make("cl"), codex.created_at, { name: "Claude", config_dir: "", agent: "claude" })
          eq(
            (yield* queries.configModels(codex.id)).map((m) => m.id),
            ["gpt-fake", "gpt-fake-mini"],
          )
          eq(yield* queries.configModels(AgentConfigId.make("cl")), [])
          assert.strictEqual((yield* queries.configModels(AgentConfigId.make("gone")).pipe(Effect.flip))._tag, "AgentConfigNotFound")
        }),
      )
      yield* live(
        Effect.flatMap(CodexQueries, (q) => Effect.flip(q.models(codex))).pipe(Effect.map((e) => assert.strictEqual(e._tag, "CodexUnavailable"))),
        "/nonexistent/codex",
      )
    }),
  )

  it("maps rate limit windows and picks cheap titleModel", () => {
    eq(ids({ primary: win(300), secondary: win(10080) }), [
      ["session", "Session"],
      ["weekly", "Weekly"],
    ])
    eq(ids({ primary: win(10080), secondary: null }), [["weekly", "Weekly"]])
    eq(ids({ primary: win(null), secondary: win(null) }), [
      ["session", "Session"],
      ["weekly", "Weekly"],
    ])
    eq(ids({ primary: win(120), secondary: win(43200) }), [
      ["window:120", "2-hour"],
      ["window:43200", "30-day"],
    ])

    const sol = model("gpt-6.1-sol", "Most capable model for hard work.", true)
    const oldFast = model("gpt-5.6-luna", "Older fast and efficient model.")
    const luna = model("gpt-6-luna", "Fast and affordable model for easier tasks.")
    const mini = model("gpt-6-codex-mini", "", false, ["medium", "high"])
    eq(titleModel([sol, oldFast, luna, mini]), { model: "gpt-6-luna", effort: "low" })
    eq(titleModel([mini, model("gpt-6-luna", "Fast and affordable model.", true)]), { model: "gpt-6-luna", effort: "low" })
    eq(titleModel([sol, mini]), { model: "gpt-6-codex-mini", effort: "medium" })
    eq(
      [titleModel([sol]), titleModel([])],
      [
        { model: null, effort: "low" },
        { model: null, effort: "low" },
      ],
    )
  })
})
