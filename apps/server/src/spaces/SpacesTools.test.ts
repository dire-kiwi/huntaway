import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Fiber, Option, Redacted, Schema } from "effect"
import type { Layer, Scope } from "effect"
import { SecureRandom } from "effect/crypto"
import { SqlClient } from "effect/sql"
import { CallId, ProfileId } from "@huntaway/contracts"
import { fakeAgent, fakeDocker, fakeSpacesd, TestBoard } from "@huntaway/testing"
import type { FakeAgent, FakeDocker, FakeSpacesd } from "@huntaway/testing"
import { SPACES_READS } from "../agents/claude/access.ts"
import { callResult } from "../mcp/jsonrpc.ts"
import { McpServers, SPACES_INSTRUCTIONS } from "../mcp/McpServers.ts"
import { ToolCalls } from "../mcp/ToolCalls.ts"
import { Permissions } from "../permissions/Permissions.ts"
import { NAME_PREFIX } from "./containers.ts"
import { SignIns } from "./SignIns.ts"
import { Spaces } from "./Spaces.ts"

type BoardEnv = Layer.Success<ReturnType<typeof TestBoard>> | Scope.Scope
interface Fakes {
  readonly docker: FakeDocker
  readonly spacesd: FakeSpacesd
}

const eq = (a: unknown, b: unknown, msg?: string) => assert.deepStrictEqual(a, b, msg)
const test = <A, E>(name: string, body: (fakes: Fakes) => Effect.Effect<A, E, BoardEnv>) =>
  it.effect(
    name,
    () =>
      Effect.gen(function* () {
        const [docker, spacesd] = [yield* fakeDocker, yield* fakeSpacesd]
        yield* docker.setSpacesdPort(spacesd.port)
        return yield* Effect.andThen(
          Effect.flatMap(Spaces, (s) => s.setAgentTools(true)),
          body({ docker, spacesd }),
        ).pipe(Effect.provide(TestBoard({ dockerBin: docker.bin })))
      }).pipe(Effect.provide(NodeServices.layer)),
    30_000,
  )

const jsonOf = (v: unknown) => Option.getOrElse(Schema.encodeOption(Schema.fromJsonString(Schema.Unknown))(v), () => "")
const Said = Schema.Struct({ content: Schema.Array(Schema.Unknown), isError: Schema.optional(Schema.Boolean) })
const TextPart = Schema.Struct({ type: Schema.Literal("text"), text: Schema.String })
const ImagePart = Schema.Struct({ type: Schema.Literal("image"), mimeType: Schema.String, data: Schema.String })
const idIn = (text: string) => /\(([a-z0-9]+)\)/u.exec(text)?.[1] ?? assert.fail(`no id in ${text}`)

const call = (agent: FakeAgent, tool: string, args: unknown, id?: string) =>
  Effect.gen(function* () {
    const callId = CallId.make(id ?? (yield* (yield* SecureRandom.SecureRandom).uuidV4()))
    const result = yield* callResult(yield* (yield* ToolCalls).call({ call_id: callId, run: agent.run.id, server: "spaces", tool, args }), "spaces")
    if (!Schema.is(Said)(result)) return assert.fail("not a tool's result")
    const text = result.content
      .filter(Schema.is(TextPart))
      .map((c) => c.text)
      .join("\n")
    return { text, error: result.isError === true, images: result.content.filter(Schema.is(ImagePart)).map((c) => c.mimeType) }
  })
const ask = (agent: FakeAgent, tool: string, args: unknown, callId: string, allow: boolean) =>
  Effect.gen(function* () {
    const permissions = yield* Permissions
    const running = yield* Effect.forkChild(call(agent, tool, args, callId))
    yield* permissions.answer(yield* permissions.asking(callId), { decision: allow ? "allow" : "deny" }, "user").pipe(Effect.orDie)
    return yield* Fiber.join(running)
  })

describe("the spaces server", () => {
  test("lists its tools, the ones that only look saying so; runs get it while it's on and Docker answers", ({ docker }) =>
    Effect.gen(function* () {
      const servers = yield* McpServers
      const tools = yield* servers.tools("spaces", "thread")
      const names =
        "list_spaces create_space start_space stop_space delete_space space_bash space_list_tools space_call_tool space_view space_sign_in space_request_sign_ins".split(
          " ",
        )
      eq(
        tools.map((t) => t.name),
        names,
      )
      for (const t of tools) assert.strictEqual(t.annotations?.["readOnlyHint"], SPACES_READS.includes(t.name), t.name)
      const init = servers.initializeResult("spaces", "2025-06-18")
      eq(
        [init["serverInfo"], init["instructions"], yield* servers.serves("spaces")],
        [{ name: "huntaway-spaces", version: "0.1.0" }, SPACES_INSTRUCTIONS, true],
      )
      yield* docker.setDown(true)
      assert.isFalse(yield* servers.serves("spaces"))
      yield* docker.setDown(false)
      yield* (yield* Spaces).setAgentTools(false)
      const before = (yield* docker.calls).length
      eq([yield* servers.serves("spaces"), (yield* docker.calls).length], [false, before])
    }))

  test("makes/reuses a Space, runs bash and Cua Driver tools, handles stop/start, failures, and ambiguity", ({ docker, spacesd }) =>
    Effect.gen(function* () {
      const agent = yield* fakeAgent()
      yield* docker.setFail("pull", "Error response from daemon: net/http: TLS handshake timeout")
      const pullErr = yield* call(agent, "create_space", { name: "Lab" })
      assert.isTrue(pullErr.error && pullErr.text.includes("is failed: docker pull: Error response from daemon"), pullErr.text)
      const firstFailed = idIn(pullErr.text)
      yield* docker.setFail("pull", null)

      const made = yield* call(agent, "create_space", { name: "Lab" })
      assert.isTrue(!made.error && made.text.startsWith("Made the Space Lab"), made.text)
      const id = idIn(made.text)
      assert.notStrictEqual(id, firstFailed)
      const listedSpaces = (yield* call(agent, "list_spaces", {})).text
      assert.isTrue(listedSpaces.includes(`"id": "${id}"`) && !listedSpaces.includes(firstFailed))
      assert.include((yield* call(agent, "create_space", { name: "Lab" })).text, `Using the Space Lab (${id})`)

      const ran = yield* call(agent, "space_bash", { space: "lab", command: "uname -a", timeout: 30 })
      eq([ran.error, ran.text], [false, "exit code 0\n\nstdout:\nLinux space uname -a\n"])
      const exec = (yield* docker.calls).find((c) => c[0] === "exec" && c.includes("timeout")) ?? assert.fail("no exec")
      eq(exec.slice(0, 7), ["exec", "--user", "cua", `${NAME_PREFIX}${id}`, "timeout", "--kill-after=5", "30"])
      const failed = yield* call(agent, "space_bash", { space: id, command: "false; exit 3" })
      assert.isTrue(failed.error && failed.text.startsWith("exit code 3"), failed.text)

      const listed = (yield* call(agent, "space_list_tools", { space: id })).text
      assert.isTrue(
        listed.includes("- get_desktop_state (read-only)(): A screenshot of the whole desktop.") &&
          listed.includes("- click(pid, x, y): Click an element or a point.") &&
          !listed.includes("create_space"),
      )
      assert.include((yield* call(agent, "space_list_tools", { space: id, tool: "click" })).text, '"required": [')

      const shot = yield* call(agent, "space_call_tool", { space: id, tool: "get_desktop_state" })
      assert.isTrue(shot.images.join() === "image/png" && shot.text.includes('"screen_width":1280'))
      const clicked = yield* call(agent, "space_call_tool", { space: id, tool: "click", args: { pid: 226, x: 10, y: 20 } })
      eq([clicked.error, clicked.text], [false, "clicked"])
      const token = (yield* docker.calls)
        .find((c) => c[0] === "run")
        ?.find((a) => a.startsWith("CUA_ENV_TOKEN="))
        ?.slice(14)
      const session = spacesd.calls[0]?.session ?? assert.fail("no session")
      eq(spacesd.calls.at(-1), { tool: "click", args: { pid: 226, x: 10, y: 20 }, token: token ?? "", session })
      assert.isTrue(spacesd.calls.every((c) => c.session === session))

      yield* call(yield* fakeAgent(), "space_call_tool", { space: id, tool: "list_windows" })
      assert.notStrictEqual(spacesd.calls.at(-1)?.session, session)
      spacesd.sessions.clear()
      assert.isFalse((yield* call(agent, "space_call_tool", { space: id, tool: "list_windows" })).error)
      assert.isTrue(spacesd.sessions.has(spacesd.calls.at(-1)?.session ?? ""))
      assert.isTrue((yield* call(agent, "space_call_tool", { space: id, tool: "create_space" })).error)

      assert.match((yield* call(agent, "space_view", { space: id })).text, /^http:\/\/127\.0\.0\.1:\d+\/api\/spaces\/v\/[0-9a-f]+\/viewer\/#ticket=/u)
      assert.include((yield* call(agent, "stop_space", { space: id })).text, "is stopped")
      assert.include((yield* call(agent, "space_bash", { space: id, command: "true" })).text, "isn't running")
      assert.include((yield* call(agent, "start_space", { space: id })).text, "Started the Space Lab")
      assert.include((yield* call(agent, "space_bash", { space: "nope", command: "true" })).text, "There's no Space nope")

      const second = idIn((yield* call(agent, "create_space", { name: "Lab", reuse: false })).text)
      const runs = (yield* docker.calls).filter((c) => c[0] === "run").length
      const refused = yield* call(agent, "create_space", { name: "Lab" })
      assert.isTrue(refused.error && refused.text.includes("2 Spaces are named Lab") && refused.text.includes(second), refused.text)
      assert.strictEqual((yield* docker.calls).filter((c) => c[0] === "run").length, runs)
    }))

  test("enforces delete_space confirmation, reviewer/plan read-only access, and off switch", ({ docker, spacesd }) =>
    Effect.gen(function* () {
      const [owner, sql] = [yield* fakeAgent(), yield* SqlClient.SqlClient]
      yield* sql`UPDATE tasks SET permission_mode = 'bypassPermissions' WHERE id = ${owner.run.task_id}`
      const id = idIn((yield* call(owner, "create_space", { name: "Shared" })).text)
      const [reviewer, planner] = [yield* fakeAgent(), yield* fakeAgent()]
      yield* sql`UPDATE tasks SET kind = 'review' WHERE id = ${reviewer.run.task_id}`
      yield* sql`UPDATE tasks SET permission_mode = 'plan' WHERE id = ${planner.run.task_id}`
      for (const [agent, who] of [
        [reviewer, "reviewers"],
        [planner, "plan mode"],
      ] as const) {
        assert.isFalse((yield* call(agent, "list_spaces", {})).error)
        eq((yield* call(agent, "space_call_tool", { space: id, tool: "get_desktop_state" })).images, ["image/png"])
        for (const [tool, args] of [
          ["space_bash", { space: id, command: "true" }],
          ["space_call_tool", { space: id, tool: "click", args: { pid: 1 } }],
          ["create_space", { name: "Mine" }],
        ] as const) {
          const res = yield* call(agent, tool, args)
          assert.isTrue(res.error && res.text.includes(who), `${tool}: ${res.text}`)
        }
      }
      assert.isTrue(spacesd.calls.every((c) => c.tool !== "click"))

      const refused = yield* ask(owner, "delete_space", { space: "Shared" }, "d1", false)
      assert.isTrue(refused.error && refused.text.includes("wasn't deleted") && (yield* docker.calls).every((c) => c[0] !== "rm"), refused.text)
      assert.include((yield* ask(owner, "delete_space", { space: "Shared" }, "d2", true)).text, `Deleted the Space Shared (${id})`)
      eq(
        (yield* docker.calls).find((c) => c[0] === "rm"),
        ["rm", "--force", "--volumes", `${NAME_PREFIX}${id}`],
      )

      yield* (yield* Spaces).setAgentTools(false)
      const off = yield* call(owner, "list_spaces", {})
      assert.isTrue(off.error && off.text.includes("turned off"), off.text)
    }))

  test("space_sign_in asks the user, then types the profile's saved sign-in on its own site; the agent never gets the password", ({ spacesd }) =>
    Effect.gen(function* () {
      const [agent, sql] = [yield* fakeAgent(), yield* SqlClient.SqlClient]
      yield* sql`UPDATE tasks SET permission_mode = 'bypassPermissions' WHERE id = ${agent.run.task_id}`
      const rows = yield* sql<{ readonly profile_id: string }>`SELECT profile_id FROM tasks WHERE id = ${agent.run.task_id}`
      const profile = ProfileId.make(rows[0]?.profile_id ?? assert.fail("no task"))
      const id = idIn((yield* call(agent, "create_space", { name: "Web" })).text)
      const url = "http://site.test:8000/login"
      const none = yield* call(agent, "space_sign_in", { space: "Web", url })
      assert.isTrue(none.error && none.text.includes("no sign-in saved for http://site.test:8000"), none.text)

      const [secret, signIns] = ["s3cret Pa55&!'(~)", yield* SignIns]
      const saved = yield* signIns.create({ profile_id: profile, url, username: "ada@example.test", password: Redacted.make(secret), label: "Ada" })
      assert.strictEqual(saved.origin, "http://site.test:8000")
      assert.notInclude(jsonOf(yield* signIns.list(profile)), "s3cret")

      const refused = yield* ask(agent, "space_sign_in", { space: "Web", url }, "s1", false)
      assert.isTrue(refused.error && refused.text.includes("Not signed in") && spacesd.calls.every((c) => !c.tool.startsWith("browser_")), refused.text)

      const done = yield* ask(agent, "space_sign_in", { space: "Web", url }, "s2", true)
      assert.isFalse(done.error, done.text)
      for (const s of [
        `Signed in to http://site.test:8000 as a***@example.test in Web`,
        '"page_url": "http://site.test:8000/done"',
        '"password_in_address": true',
      ])
        assert.include(done.text, s)
      assert.notInclude(done.text, "pw=")
      eq([spacesd.browser.url, spacesd.browser.clicked], ["http://site.test:8000/done", ["p1:5"]])
      eq(spacesd.browser.typed, [
        { ref: "p1:1", text: "ada@example.test" },
        { ref: "p1:3", text: secret },
      ])
      assert.include(jsonOf(spacesd.calls.find((c) => c.tool === "browser_prepare")?.args ?? null), '"profile":{"mode":"isolated_new"}')
      assert.strictEqual(new Set(spacesd.calls.filter((c) => c.tool.startsWith("browser_")).map((c) => c.session)).size, 1)

      const forms = [secret, encodeURIComponent(secret), new URLSearchParams({ secret }).toString().slice(7), "s3cret"]
      for (const v of [yield* sql`SELECT * FROM mcp_calls`, yield* sql`SELECT * FROM permission_requests`, done.text])
        for (const form of forms) assert.notInclude(jsonOf(v), form)

      spacesd.browser.url = "about:blank"
      const board = yield* signIns.signIn(id, "board", saved.id, {})
      eq([board.submitted, saved.login_url], [true, url])
      const opened = spacesd.calls.filter((c) => c.tool === "browser_navigate").map((c) => jsonOf(c.args))
      assert.isTrue((opened.at(-2) ?? "").includes(`"url":"${url}"`) && (opened.at(-1) ?? "").includes('"url":"http://site.test:8000/done"'))

      const reviewer = yield* fakeAgent()
      yield* sql`UPDATE tasks SET kind = 'review' WHERE id = ${reviewer.run.task_id}`
      const review = yield* call(reviewer, "space_sign_in", { space: id, url })
      assert.isTrue(review.error && review.text.includes("reviewers"), review.text)
    }))
})
