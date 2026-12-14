import { describe, it } from "@effect/vitest"
import { Effect, Fiber } from "effect"
import { SqlClient } from "effect/sql"
import { CallId, ProfileId } from "@huntaway/contracts"
import { fakeAgent, TestMcp, TestTools } from "@huntaway/testing"
import { ApprovalRules } from "../agents/ApprovalRules.ts"
import { DONT_ASK_DENIAL, Permissions } from "../permissions/Permissions.ts"
import { McpHooks } from "./McpHooks.ts"
import { call, deep, err } from "./tools/tests/board.ts"

describe("McpHooks.layerPermissions", () => {
  it.effect("waits on ask rules, expires on cancel, and denies in dontAsk mode", () =>
    Effect.gen(function* () {
      const [agent, permissions, hooks, sql] = [yield* fakeAgent(), yield* Permissions, yield* McpHooks, yield* SqlClient.SqlClient]
      yield* sql`UPDATE tasks SET task_type = 'assistant' WHERE id = ${agent.run.task_id}`.pipe(Effect.orDie)
      yield* (yield* ApprovalRules).set(ProfileId.make("p"), { rules: [{ tool: "mcp__huntaway__test_touch", decision: "ask" }] })

      const allowed = yield* Effect.forkChild(call(agent, "test_touch", { label: "x" }, "c1"))
      yield* permissions.answer(yield* permissions.asking("c1"), { decision: "allow" }, "user")
      deep([(yield* Fiber.join(allowed))._tag, yield* (yield* TestTools).touched], ["Ok", ["x"]])

      const denied = yield* Effect.forkChild(call(agent, "test_touch", { label: "y" }, "c2"))
      yield* permissions.answer(yield* permissions.asking("c2"), { decision: "deny", message: "Not now." }, "user")
      deep([err(yield* Fiber.join(denied)), yield* (yield* TestTools).touched], ["Not now.", ["x"]])
      deep(
        (yield* (yield* ApprovalRules).log({ profile_id: ProfileId.make("p") })).map((a) => [a.tool_name, a.outcome]),
        [
          ["mcp__huntaway__test_touch", "denied"],
          ["mcp__huntaway__test_touch", "allowed"],
        ],
      )

      const asked = yield* Effect.forkChild(call(agent, "test_touch", { label: "z" }, "c3"))
      const id = yield* permissions.asking("c3")
      yield* hooks.cancelled(agent.run, CallId.make("c3"))
      deep([err(yield* Fiber.join(asked)), (yield* permissions.pending({})).map((p) => p.id).includes(id)], ["Request expired", false])

      yield* sql`UPDATE tasks SET permission_mode = 'dontAsk' WHERE id = ${agent.run.task_id}`.pipe(Effect.orDie)
      deep([err(yield* call(agent, "test_touch", { label: "w" }, "c4")), yield* (yield* TestTools).touched], [DONT_ASK_DENIAL, ["x"]])
    }).pipe(Effect.provide(TestMcp(McpHooks.layerPermissions))),
  )
})
