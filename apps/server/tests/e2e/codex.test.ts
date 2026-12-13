import { assert, describe } from "@effect/vitest"
import { Effect, Fiber, FileSystem } from "effect"
import { ensureShim, FAKE_CODEX } from "@huntaway/testing"
import { foldThread, forkHead, httpClient, itLive, queryDb, setupConfig, startServer, streamRequests, waitTask, withSocket } from "./helpers.ts"

const shim = ensureShim()

const setupCodex = Effect.gen(function* () {
  const { port, token, dataDir } = yield* startServer(["--codex-bin", FAKE_CODEX])
  const http = yield* httpClient(port, token)
  const config = yield* setupConfig(http, dataDir, "Codex", "codex")
  const profile = yield* http["profiles.create"]({ profile: { name: "me", claude_config_ids: [config.id] } })
  const task = yield* http["tasks.create"]({ task: { profile_id: profile.id, title: "Talk", claude_config_id: config.id } })
  return { port, token, dataDir, http, task }
})

describe.skipIf(shim === null)("a Codex run on a whole server", () => {
  itLive(
    "a message starts a Codex run; its approval and board call are answered; its reply and result arrive; it ends in In review",
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const { port, token, dataDir, http, task } = yield* setupCodex
      const seen = yield* withSocket(port, token, (socket) =>
        Effect.gen(function* () {
          const watched = yield* foldThread(socket, task.id, http)
          const ended = yield* waitTask(socket, (t) => t.id === task.id && !t.running && t.status === "in_review")
          assert.isTrue((yield* http["tasks.send"]({ id: task.id, text: "fake-ask-permission\nfake-board-call list_projects {}" })).running)
          const state = yield* Fiber.join(watched)
          yield* Fiber.join(ended)
          return state
        }),
      )

      const items = seen?.items ?? []
      const kinds = items.map((i) => (i.type === "tool_call" ? `${i.type} ${i.name}: ${i.status}` : i.type))
      assert.deepStrictEqual([kinds.at(0), kinds.at(-1)], ["user_message", "turn_result"])
      assert.include(kinds, "tool_call Bash: completed")
      assert.include(kinds, "tool_call list_projects: completed")
      const reply = items.find((i) => i.type === "assistant_message")
      const text = reply?.type === "assistant_message" ? reply.text : ""
      assert.include(text, "permission Bash: accept")
      assert.include(text, "board list_projects:")
      assert.deepStrictEqual(
        seen?.requests.map((r) => [r.type, r.resolution?.outcome]),
        [["permission", "allow"]],
      )

      const after = yield* http["tasks.get"]({ id: task.id })
      assert.deepStrictEqual([after.running, after.status], [false, "in_review"])
      assert.isTrue(after.session_id?.startsWith("thread-") === true, after.session_id ?? "")
      const run = yield* queryDb(
        dataDir,
        (sql) =>
          sql<{
            readonly id: string
            readonly board_tools: number
            readonly saw_result: number
            readonly status: string
          }>`SELECT id, board_tools, saw_result, status FROM runs WHERE task_id = ${task.id}`,
        true,
      )
      assert.deepStrictEqual(
        run.map((r) => [r.board_tools, r.saw_result, r.status]),
        [[1, 1, "exited"]],
      )
      assert.include(yield* fs.readFileString(`${dataDir}/runs/${run[0]?.id ?? ""}/codex.json`), '"requests_on_output": true')
    }),
  )

  itLive(
    "a message sent while Codex waits on an approval skips it: declined, and the message steered into the turn",
    Effect.gen(function* () {
      const { port, token, http, task } = yield* setupCodex
      const seen = yield* withSocket(port, token, (socket) =>
        Effect.gen(function* () {
          const open = yield* forkHead(streamRequests(socket, task.id), (r) => r.type === "permission" && r.resolution === undefined)
          const watched = yield* foldThread(socket, task.id)
          yield* http["tasks.send"]({ id: task.id, text: "fake-ask-permission" })
          yield* Fiber.join(open)
          yield* http["tasks.send"]({ id: task.id, text: "No, run the tests instead" })
          return yield* Fiber.join(watched)
        }),
      )

      const items = seen?.items ?? []
      const reply = items.find((i) => i.type === "assistant_message")
      const text = reply?.type === "assistant_message" ? reply.text : ""
      assert.include(text, "permission Bash: decline")
      assert.include(text, "steered: No, run the tests instead")
      assert.deepStrictEqual(
        items.map((i) => (i.type === "tool_call" ? `${i.name}: ${i.status}` : i.type)),
        ["user_message", "Bash: denied", "user_message", "assistant_message", "turn_result"],
      )
      assert.deepStrictEqual(
        seen?.requests.map((r) => [r.type, r.metadata?.["status"], r.resolution?.outcome]),
        [["permission", "skipped", "deny"]],
      )
    }),
  )
})
