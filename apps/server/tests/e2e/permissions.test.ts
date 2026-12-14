import { assert, describe } from "@effect/vitest"
import { Effect, Fiber } from "effect"
import { RequestId } from "@huntaway/contracts"
import type { ThreadRequest } from "@huntaway/contracts"
import { ensureShim, FAKE_CLAUDE } from "@huntaway/testing"
import { forkHead, httpClient, itLive, startServer, streamItems, streamRequests, withSocket } from "./helpers.ts"

const shim = ensureShim()

const setupTask = Effect.gen(function* () {
  const { port, token } = yield* startServer(["--claude-bin", FAKE_CLAUDE])
  const http = yield* httpClient(port, token)
  const profile = yield* http["profiles.create"]({ profile: { name: "me" } })
  const task = yield* http["tasks.create"]({ task: { profile_id: profile.id, title: "Ask" } })
  return { port, token, http, task }
})

describe.skipIf(shim === null)("permission prompts on a whole server", () => {
  itLive(
    "the agent asks, the requests open in the thread, and an RPC answer lets it continue",
    Effect.gen(function* () {
      const { port, token, http, task } = yield* setupTask
      const reply = yield* withSocket(port, token, (socket) =>
        Effect.gen(function* () {
          const requests = streamRequests(socket, task.id)
          const opened = (type: ThreadRequest["type"]) => forkHead(requests, (r) => r.type === type && r.resolution === undefined)
          const replied = yield* forkHead(streamItems(socket, task.id), (i) => i.type === "assistant_message")
          const permission = yield* opened("permission")
          yield* http["tasks.send"]({ id: task.id, text: "fake-ask-permission then fake-ask-question" })

          const bash = yield* Fiber.join(permission)
          assert.isTrue(bash._tag === "Some" && bash.value.type === "permission" && bash.value.name === "Bash")
          const waiting = yield* http["permissions.pending"]({ task_id: task.id })
          assert.deepStrictEqual(
            waiting.map((p) => p.tool_name),
            ["Bash"],
          )
          const [first] = waiting
          if (first === undefined) return assert.fail("nothing pending")
          const question = yield* opened("question")
          assert.deepStrictEqual(yield* http["permissions.answer"]({ id: first.id, answer: { decision: "allow" } }), { status: "allowed" })
          assert.strictEqual((yield* Effect.flip(http["permissions.answer"]({ id: first.id, answer: { decision: "deny" } })))._tag, "Conflict")

          const asked = yield* Fiber.join(question)
          if (asked._tag === "None") return assert.fail("no question")
          yield* http["permissions.answer"]({ id: RequestId.make(asked.value.id), answer: { decision: "allow", answers: [["b"]] } })
          return yield* Fiber.join(replied)
        }),
      )

      const text = reply._tag === "Some" && reply.value.type === "assistant_message" ? reply.value.text : ""
      assert.isTrue(text.includes("permission Bash: allow"), text)
      assert.isTrue(text.includes('permission AskUserQuestion: allow {"Which one?":"b"}'), text)
      assert.deepStrictEqual(yield* http["permissions.pending"]({}), [])
    }),
  )

  itLive(
    "a message sent while a prompt is open skips it: the agent is denied and reads the message in the same run",
    Effect.gen(function* () {
      const { port, token, http, task } = yield* setupTask
      const { reply, skipped } = yield* withSocket(port, token, (socket) =>
        Effect.gen(function* () {
          const requests = streamRequests(socket, task.id)
          const open = yield* forkHead(requests, (r) => r.type === "permission" && r.resolution === undefined)
          const settled = yield* forkHead(requests, (r) => r.type === "permission" && r.resolution !== undefined)
          const replied = yield* forkHead(streamItems(socket, task.id), (i) => i.type === "assistant_message")
          yield* http["tasks.send"]({ id: task.id, text: "fake-ask-permission" })
          yield* Fiber.join(open)
          yield* http["tasks.send"]({ id: task.id, text: "No, run the tests instead" })
          return { reply: yield* Fiber.join(replied), skipped: yield* Fiber.join(settled) }
        }),
      )

      const text = reply._tag === "Some" && reply.value.type === "assistant_message" ? reply.value.text : ""
      assert.include(text, "permission Bash: deny: Skipped: the user did not approve this.")
      assert.include(text, "(and to: No, run the tests instead)")
      const card = skipped._tag === "Some" ? skipped.value : null
      assert.deepStrictEqual([card?.metadata?.["status"], card?.resolution?.outcome], ["skipped", "deny"])
      assert.deepStrictEqual(yield* http["permissions.pending"]({}), [])
    }),
  )
})
