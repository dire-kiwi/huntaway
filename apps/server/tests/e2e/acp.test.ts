import { assert, describe } from "@effect/vitest"
import { Effect, Fiber, FileSystem, Schema } from "effect"
import { ensureShim, FAKE_ACP } from "@huntaway/testing"
import { specFromJson } from "../../src/agents/acp/spec.ts"
import { foldThread, httpClient, itLive, queryDb, setupConfig, startServer, waitTask, withSocket } from "./helpers.ts"

const Json = Schema.fromJsonString(Schema.Unknown)
const shim = ensureShim()

describe.skipIf(shim === null)("an ACP agent's run on a whole server", () => {
  itLive(
    "a message starts an ACP run; its permission and board call are answered; its reply and result arrive; it ends in In review",
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem
      const { port, token, dataDir } = yield* startServer()
      const http = yield* httpClient(port, token)
      const repo = yield* fs.makeTempDirectoryScoped({ prefix: "huntaway-e2e-repo-" })
      const config = yield* setupConfig(http, dataDir, "Gemini", "acp", FAKE_ACP)
      assert.deepStrictEqual([config.agent, config.command], ["acp", FAKE_ACP])
      assert.deepStrictEqual(
        (yield* http["configs.models"]({ id: config.id })).map((m) => [m.id, m.is_default, m.efforts]),
        [
          ["fake-flash", true, ["low", "high"]],
          ["fake-pro", false, ["low", "high"]],
        ],
      )
      const profile = yield* http["profiles.create"]({ profile: { name: "me", claude_config_ids: [config.id] } })
      yield* http["projects.create"]({ project: { profile_id: profile.id, repo_path: repo, name: "Web" } })
      const task = yield* http["tasks.create"]({ task: { profile_id: profile.id, title: "Talk", claude_config_id: config.id } })

      const seen = yield* withSocket(port, token, (socket) =>
        Effect.gen(function* () {
          const watched = yield* foldThread(socket, task.id, http)
          const ended = yield* waitTask(socket, (t) => t.id === task.id && !t.running && t.status === "in_review")
          assert.isTrue((yield* http["tasks.send"]({ id: task.id, text: "fake-ask-permission\nfake-board-call list_projects {}\nfake-subagent" })).running)
          const state = yield* Fiber.join(watched)
          yield* Fiber.join(ended)
          return state
        }),
      )

      const items = seen?.items ?? []
      assert.deepStrictEqual([items.at(0)?.type, items.at(-1)?.type], ["user_message", "turn_result"])
      const bash = items.find((i) => i.type === "tool_call" && i.name === "Bash")
      assert.deepStrictEqual(bash?.type === "tool_call" ? [bash.kind, bash.status] : null, ["shell", "completed"])
      assert.notStrictEqual(bash?.type === "tool_call" ? (bash.result?.content ?? "") : "", "")
      const board = items.find((i) => i.type === "tool_call" && i.name === "list_projects")
      assert.deepStrictEqual(board?.type === "tool_call" ? [board.kind, board.server, board.status] : null, ["mcp", "huntaway", "completed"])
      assert.include(board?.type === "tool_call" ? (board.result?.content ?? "") : "", "Web")
      const sub = items.find((i) => i.type === "tool_call" && i.kind === "subagent")
      assert.deepStrictEqual(
        sub?.type === "tool_call" ? [sub.name, sub.title, sub.subagent?.status, sub.subagent?.agent_type, sub.subagent?.model, sub.subagent?.summary] : null,
        ["Agent", "Code Reader", "completed", "research", "gemini-3.5-flash-lite", "Subagent finished cleanly."],
      )
      const childNames = items.filter((i) => i.parent_id === sub?.id).map((i) => (i.type === "tool_call" ? `${i.type}:${i.name}:${i.status}` : i.type))
      assert.deepStrictEqual(childNames, ["reasoning", "tool_call:Read:completed", "tool_call:Bash:completed", "assistant_message"])
      const reply = items.find((i) => i.type === "assistant_message" && i.parent_id === undefined)
      assert.notStrictEqual(reply?.type === "assistant_message" ? reply.text : "", "")
      assert.deepStrictEqual(
        seen?.requests.map((r) => [r.type, r.resolution?.outcome, r.metadata?.["agent"], r.metadata?.["codex"] !== undefined]),
        [["permission", "allow", "acp", true]],
      )

      const after = yield* http["tasks.get"]({ id: task.id })
      assert.deepStrictEqual([after.running, after.status], [false, "in_review"])
      assert.isNotNull(after.session_id)
      const run = yield* queryDb(
        dataDir,
        (sql) =>
          sql<{
            readonly id: string
            readonly saw_result: number
            readonly status: string
          }>`SELECT id, saw_result, status FROM runs WHERE task_id = ${task.id}`,
        true,
      )
      assert.deepStrictEqual(
        run.map((r) => [r.saw_result, r.status]),
        [[1, "exited"]],
      )
      const runDir = `${dataDir}/runs/${run[0]?.id ?? ""}`
      const spec = specFromJson(yield* Schema.decodeEffect(Json)(yield* fs.readFileString(`${runDir}/acp.json`)))
      assert.deepStrictEqual([spec?.program, spec?.args, spec?.session_id, spec?.input], [FAKE_ACP, [], null, true])
      const own = spec?.mcp_servers.find((s) => s.name === "huntaway")
      assert.isTrue(own !== undefined && "type" in own && own.type === "http" && own.url.endsWith("/huntaway"))
      const bearer = own !== undefined && "headers" in own ? own.headers.find((h) => h.name === "Authorization")?.value : undefined
      assert.isTrue(bearer?.startsWith("Bearer ") === true && bearer.length > "Bearer ".length, bearer)
      assert.isFalse(yield* fs.exists(`${runDir}/codex.json`))
    }),
  )

  itLive(
    "an agent that isn't signed in has no models to list, and says how to sign in",
    Effect.gen(function* () {
      const { port, token } = yield* startServer([], { FAKE_ACP_SIGNED_OUT: "1" })
      const http = yield* httpClient(port, token)
      const config = yield* http["configs.create"]({ config: { name: "Gemini", agent: "acp", command: FAKE_ACP } })
      const e = yield* Effect.flip(http["configs.models"]({ id: config.id }))
      assert.strictEqual(e._tag, "Unavailable")
      assert.include(e._tag === "Unavailable" ? e.reason : "", "sign in by running it once by itself")
    }),
  )

  itLive(
    "auto-titles a description-only task with the ACP agent's cheapest model without calling claude",
    Effect.gen(function* () {
      const { port, token, dataDir } = yield* startServer(["--claude-bin", "/nonexistent/claude"], {
        FAKE_ACP_MODELS: "fake-pro,fake-flash",
        FAKE_ACP_TEXT: "Fix auto titles for Gemini",
      })
      const http = yield* httpClient(port, token)
      const config = yield* http["configs.create"]({ config: { name: "Gemini", agent: "acp", command: FAKE_ACP } })
      const profile = yield* http["profiles.create"]({ profile: { name: "me", claude_config_ids: [config.id] } })
      const task = yield* withSocket(port, token, (socket) =>
        Effect.gen(function* () {
          const watched = yield* waitTask(socket, (t) => t.title === "Fix auto titles for Gemini")
          const created = yield* http["tasks.create"]({
            task: { profile_id: profile.id, description: "fake-usage\nwhy is auto titles not working when using gemini harness", claude_config_id: config.id },
          })
          assert.strictEqual(created.title, "fake-usage")
          assert.strictEqual((yield* Fiber.join(watched).pipe(Effect.timeoutOption("30 seconds")))._tag, "Some")
          return created
        }),
      )
      assert.strictEqual((yield* http["tasks.get"]({ id: task.id })).title, "Fix auto titles for Gemini")
      const usage = yield* queryDb(
        dataDir,
        (sql) =>
          sql<{
            readonly purpose: string
            readonly runtime: string
            readonly model: string
          }>`SELECT purpose, runtime, model FROM call_usage WHERE task_id = ${task.id}`,
        true,
      )
      assert.deepStrictEqual(
        usage.map((u) => [u.purpose, u.runtime, u.model]),
        [["title", "acp", "fake-flash"]],
      )
    }),
  )
})
