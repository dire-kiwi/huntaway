import { Context, Deferred, Effect, Layer, Ref, Schema } from "effect"
import { Tool } from "effect/ai"
import { mcpLayer } from "huntaway-server/src/Main.ts"
import { McpHooks } from "huntaway-server/src/mcp/McpHooks.ts"
import { McpServers, toolHandler } from "huntaway-server/src/mcp/McpServers.ts"
import { ForPlanning, ForReviewers, Rerunnable, ReviewersOnly } from "huntaway-server/src/mcp/tool.ts"
import { TestBoard } from "./TestBoard.ts"

export const TestEcho = Tool.make("test_echo", {
  description: "Say text back, with who called.",
  parameters: Schema.Struct({ text: Schema.String, n: Schema.optional(Schema.Finite) }),
  success: Schema.Struct({ text: Schema.String, task: Schema.String, profile: Schema.String, mode: Schema.String }),
})
  .annotate(Rerunnable, true)
  .annotate(ForReviewers, true)
  .annotate(ForPlanning, true)

export const TestTouch = Tool.make("test_touch", {
  description: "Record a label.",
  parameters: Schema.Struct({ label: Schema.String }),
  success: Schema.Struct({ count: Schema.Finite }),
})

const Keyed = Schema.Struct({ key: Schema.String })
export const TestBlock = Tool.make("test_block", { description: "Record the key, then wait until the test lets it go.", parameters: Keyed, success: Keyed })
export const TestWait = Tool.make("wait", { description: "Wait until the test lets it go.", parameters: Keyed, success: Keyed })
  .annotate(Rerunnable, true)
  .annotate(ForReviewers, true)
  .annotate(ForPlanning, true)
export const TestReview = Tool.make("submit_test_review", { description: "Report.", success: Schema.Struct({ ok: Schema.Boolean }) })
  .annotate(ForReviewers, true)
  .annotate(ReviewersOnly, true)

interface Gate {
  readonly started: Deferred.Deferred<void>
  readonly go: Deferred.Deferred<void>
}

export interface TestToolsShape {
  readonly touched: Effect.Effect<ReadonlyArray<string>>
  readonly blocked: (key: string) => Effect.Effect<void>
  readonly release: (key: string) => Effect.Effect<void>
  readonly record: (label: string) => Effect.Effect<number>
  readonly hold: (key: string) => Effect.Effect<void>
}

export class TestTools extends Context.Service<TestTools, TestToolsShape>()("@huntaway/testing/mcpTools/TestTools") {
  static readonly layer = Layer.effect(
    TestTools,
    Effect.gen(function* () {
      const touched = yield* Ref.make<ReadonlyArray<string>>([])
      const gates = yield* Ref.make<ReadonlyMap<string, Gate>>(new Map())
      const gate = (key: string) =>
        Effect.gen(function* () {
          const fresh: Gate = { started: yield* Deferred.make<void>(), go: yield* Deferred.make<void>() }
          return yield* Ref.modify(gates, (all): readonly [Gate, ReadonlyMap<string, Gate>] => {
            const found = all.get(key)
            return found === undefined ? [fresh, new Map([...all, [key, fresh]])] : [found, all]
          })
        })
      return TestTools.of({
        touched: Ref.get(touched),
        blocked: (key) => Effect.flatMap(gate(key), (g) => Deferred.await(g.started)),
        release: (key) => Effect.flatMap(gate(key), (g) => Deferred.succeed(g.go, undefined)),
        record: (label) => Ref.updateAndGet(touched, (all) => [...all, label]).pipe(Effect.map((all) => all.length)),
        hold: (key) => Effect.flatMap(gate(key), (g) => Deferred.succeed(g.started, undefined).pipe(Effect.andThen(Deferred.await(g.go)))),
      })
    }),
  )
}

export const TestToolsRegistered = McpServers.register(
  "huntaway",
  Effect.gen(function* () {
    const tools = yield* TestTools
    return [
      toolHandler(TestEcho, (params, caller) =>
        params.text === "die"
          ? Effect.die(new Error("the test tool died"))
          : Effect.succeed({ text: params.text, task: caller.task?.id ?? "", profile: caller.profile.name, mode: caller.mode }),
      ),
      toolHandler(TestTouch, (params) => Effect.map(tools.record(params.label), (count) => ({ count }))),
      toolHandler(TestBlock, (params) => tools.record(`block:${params.key}`).pipe(Effect.andThen(tools.hold(params.key)), Effect.as(params))),
      toolHandler(TestWait, (params) => Effect.as(tools.hold(params.key), params)),
      toolHandler(TestReview, () => Effect.succeed({ ok: true })),
    ]
  }),
)

export const TestMcpOver = <E = never, R = never>(hooks: Layer.Layer<McpHooks, E, R> = McpHooks.layerNone) =>
  TestToolsRegistered.pipe(Layer.provideMerge(mcpLayer(hooks)))

export const TestMcp = <E = never, R = never>(hooks: Layer.Layer<McpHooks, E, R> = McpHooks.layerNone) =>
  TestMcpOver(hooks).pipe(Layer.provideMerge(TestTools.layer), Layer.provideMerge(TestBoard()))
