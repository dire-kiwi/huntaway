import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { FAKE_CODEX } from "@huntaway/testing"
import { Effect, Predicate } from "effect"
import { tmpdir } from "node:os"
import { appServer, errorText } from "./rpc.ts"

describe("the codex app-server client", () => {
  it.live(
    "asks, hears server messages, and fails when missing",
    () =>
      Effect.gen(function* () {
        const server = yield* appServer({ program: FAKE_CODEX, cwd: tmpdir() })
        yield* server.initialize("0.1.0")
        const models = yield* server.request("model/list", {})
        const data = Predicate.isObject(models) ? Reflect.get(models, "data") : undefined
        assert.deepStrictEqual(
          (Array.isArray(data) ? data : []).map((m: unknown) => (Predicate.isObject(m) ? Reflect.get(m, "id") : undefined)),
          ["gpt-fake", "gpt-fake-mini"],
        )
        const failed = yield* server.request("no/such", null).pipe(Effect.match({ onFailure: errorText, onSuccess: () => "answered" }))
        assert.strictEqual(failed, "no/such: unknown method no/such")
        yield* server.request("thread/start", { cwd: tmpdir() })
        assert.strictEqual((yield* server.next)?.["method"], "thread/started")

        const missing = yield* appServer({ program: "/nonexistent/codex", cwd: tmpdir(), stderr: "ignore" }).pipe(
          Effect.flatMap((s) => s.initialize("0.1.0")),
          Effect.match({ onFailure: errorText, onSuccess: () => "started" }),
        )
        assert.match(missing, /\/nonexistent\/codex/)
      }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
    30_000,
  )
})
