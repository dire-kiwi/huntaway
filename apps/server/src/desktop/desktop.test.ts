import * as NodeServices from "@effect/platform-node/NodeServices"
import { assert, describe, it } from "@effect/vitest"
import { Effect, Schema, type Layer } from "effect"
import { TestClock } from "effect/testing"
import { SecureRandom } from "effect/crypto"
import { SqlClient } from "effect/sql"
import { CallId, threadKindOf } from "@huntaway/contracts"
import type { ServerConfigShape } from "../platform/ServerConfig.ts"
import { fakeAgent, fakeCuaDriver, TestBoard, type FakeAgent, type FakeCuaDriver } from "@huntaway/testing"
import { DESKTOP_READS, DESKTOP_WRITES } from "../agents/claude/access.ts"
import { keyPrefix } from "../agents/prompts/context.ts"
import { callResult } from "../mcp/jsonrpc.ts"
import { DESKTOP_INSTRUCTIONS, McpServers } from "../mcp/McpServers.ts"
import { ToolCalls } from "../mcp/ToolCalls.ts"
import { LaunchFacts } from "../runs/LaunchFacts.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { CuaDriver, IDLE } from "./CuaDriver.ts"
import { forAgent } from "./cua.ts"
import { Desktop } from "./Desktop.ts"
import { DesktopClaims, LEASE_MS } from "./DesktopClaims.ts"
import { DesktopOpRepo } from "./DesktopOpRepo.ts"

const Said = Schema.Struct({ content: Schema.Array(Schema.Unknown), isError: Schema.optional(Schema.Boolean) })
const TextPart = Schema.Struct({ type: Schema.Literal("text"), text: Schema.String })
const ImagePart = Schema.Struct({ type: Schema.Literal("image"), mimeType: Schema.String })
const said = (r: unknown) => {
  if (!Schema.is(Said)(r)) return assert.fail("not a tool's result")
  const text = r.content.flatMap((c) => (Schema.is(TextPart)(c) ? [c.text] : [])).join("\n")
  return { text, error: r.isError === true, images: r.content.flatMap((c) => (Schema.is(ImagePart)(c) ? [c.mimeType] : [])) }
}
const desktopCall = (agent: FakeAgent, tool: string, args: unknown) =>
  Effect.gen(function* () {
    const id = CallId.make(yield* (yield* SecureRandom.SecureRandom).uuidV4())
    return yield* callResult(yield* (yield* ToolCalls).call({ call_id: id, run: agent.run.id, server: "desktop", tool, args }), "desktop")
  })
const ask = (agent: FakeAgent, tool: string, args: unknown = {}) => Effect.map(desktopCall(agent, tool, args), said)
const sessionOf = (agent: FakeAgent) =>
  Effect.flatMap(TaskRepo, (r) => r.get(agent.run.task_id)).pipe(
    Effect.map((t) => {
      const task = t ?? assert.fail("no task")
      return `huntaway-${keyPrefix(threadKindOf(task), task, null)}-${task.number}`
    }),
  )

type BoardEnv = Layer.Success<ReturnType<typeof TestBoard>> | Layer.Success<typeof NodeServices.layer>
const mkCtx = (fake: FakeCuaDriver) =>
  Effect.gen(function* () {
    const [desktop, sql, agent] = [yield* Desktop, yield* SqlClient.SqlClient, yield* fakeAgent()]
    yield* desktop.setEnabled(true)
    const go = (tool: string, args: unknown = {}) => ask(agent, tool, args)
    const refused = (tool: string, args: unknown, sub: string) => Effect.map(go(tool, args), (r) => assert.isTrue(r.error && r.text.includes(sub), r.text))
    return { fake, desktop, sql, agent, task: agent.run.task_id, go, refused }
  })
type Ctx = Effect.Success<ReturnType<typeof mkCtx>>
const desktopTest = (
  name: string,
  f: (ctx: Ctx) => Generator<Effect.Effect<unknown, object | string | void, BoardEnv>, void, never>,
  overrides: Partial<ServerConfigShape> = {},
) =>
  it.effect(name, () =>
    Effect.flatMap(fakeCuaDriver, (fake) =>
      Effect.flatMap(mkCtx(fake), (ctx) => Effect.gen(() => f(ctx))).pipe(Effect.provide(TestBoard({ cuaDriver: fake.bin, ...overrides }))),
    ).pipe(Effect.provide(NodeServices.layer)),
  )

const step = { pid: 1, steps: [{ tool: "click", args: { x: 1, y: 1 } }] }

describe("the desktop server", () => {
  desktopTest("lists its 11 tools, read-only annotations, instructions, and serves only while enabled", function* ({ desktop }) {
    const servers = yield* McpServers
    const tools = yield* servers.tools("desktop", "thread")
    assert.deepStrictEqual(
      tools.map((t) => t.name),
      [...DESKTOP_READS.slice(0, 7), DESKTOP_READS[7], ...DESKTOP_WRITES],
    )
    for (const t of tools) assert.strictEqual(t.annotations?.["readOnlyHint"], DESKTOP_READS.includes(t.name), t.name)
    assert.deepStrictEqual((tools.find((t) => t.name === "act") ?? assert.fail("no act")).inputSchema["required"], ["pid", "steps"])
    const init = servers.initializeResult("desktop", "2025-06-18")
    assert.deepStrictEqual([init["serverInfo"], init["instructions"]], [{ name: "huntaway-desktop", version: "0.1.0" }, DESKTOP_INSTRUCTIONS])
    assert.isTrue(yield* servers.serves("desktop"))
    yield* desktop.setEnabled(false)
    assert.isFalse(yield* servers.serves("desktop"))
  })

  desktopTest("read-only tools pass Cua's args with session, flatten structuredContent, and read clipboard", function* ({ fake, agent, task, go }) {
    const session = yield* sessionOf(agent)
    const tree = 'snapshot s1\n[0] window "untitled"\n  [2] button "Save" with a long enough label'
    assert.deepStrictEqual(forAgent({ content: [{ type: "text", text: tree }], structuredContent: { snapshot_id: "s1", tree_markdown: tree } }), {
      content: [
        { type: "text", text: tree },
        { type: "text", text: '{"snapshot_id":"s1"}' },
      ],
    })
    const rawRead = yield* desktopCall(agent, "read", { pid: 4242, query: "Save" })
    assert.isFalse(typeof rawRead === "object" && rawRead !== null && "structuredContent" in rawRead)
    const readText = said(rawRead).text
    assert.isTrue(readText.includes('button "Save"') && readText.includes('"snapshot_id":"s00000001"'), readText)
    assert.include((yield* go("apps")).text, "Fake Notes")
    assert.deepStrictEqual((yield* go("screen", { pid: 4242, window_id: 7 })).images, ["image/png"])
    assert.include((yield* go("read", { pid: 4242, bogus: 1 })).text, "read has no argument")
    const [state, list, look] = yield* fake.calls
    assert.deepStrictEqual(state, { tool: "get_window_state", args: { include_screenshot: false, pid: 4242, query: "Save", session } })
    assert.deepStrictEqual(list, { tool: "list_apps", args: {} })
    assert.deepStrictEqual(look?.args, { pid: 4242, window_id: 7, include_screenshot: true, include_accessibility_tree: false, session })
    const target = yield* (yield* DesktopClaims).target(task)
    assert.deepStrictEqual([target?.pid, target?.window_id], [4242, 7])
    yield* go("clipboard", { text: "copied words" })
    assert.include((yield* go("clipboard")).text, "copied words")
    assert.deepStrictEqual((yield* fake.calls).find((c) => c.tool === "clipboard_read")?.args, { include_text: true, session })
  })

  desktopTest("an action is journaled, op_id runs once, failed and interrupted ops are reported", function* ({ fake, sql, agent, task, go }) {
    const [session, ops] = [yield* sessionOf(agent), yield* DesktopOpRepo]
    const steps = [
      { tool: "type_text", args: { element_token: "s00000001:1", text: "hi" } },
      { tool: "press_key", args: { key: "return" } },
    ]
    assert.include((yield* go("act", { pid: 4242, steps, op_id: "a1" })).text, "ran 2 steps")
    assert.isTrue((yield* go("act", { pid: 4242, steps, op_id: "a1" })).text.startsWith("op a1 already ran (ok)"))
    const runs = (yield* fake.calls).filter((c) => c.tool === "run_steps")
    assert.deepStrictEqual([runs.length, runs[0]?.args], [1, { observe: {}, pid: 4242, steps, session }])
    const [op] = yield* ops.ofTask(task)
    assert.deepStrictEqual([op?.tool, op?.op_id, op?.status, op?.summary], ["act", "a1", "ok", 'type "hi", press return'])
    assert.include((yield* go("op_status", { op_id: "a1" })).text, ": ok")
    assert.include((yield* go("op_status", { op_id: "nope" })).text, "didn't run")
    yield* fake.fail("launch_app")
    assert.isTrue((yield* go("launch", { name: "notes", op_id: "l1" })).error)
    assert.strictEqual((yield* ops.find(task, "l1"))?.status, "failed")
    yield* fake.fail(null)
    yield* go("launch", { name: "notes" })
    const target = yield* (yield* DesktopClaims).target(task)
    assert.deepStrictEqual([target?.pid, target?.window_id], [5151, 9])
    const before = (yield* fake.calls).length
    yield* ops.start({ id: "o1", task_id: task, run_id: agent.run.id, op_id: "c1", tool: "clipboard", summary: "copy", args: {}, now: agent.run.created_at })
    yield* sql`UPDATE desktop_ops SET boot = 'an-older-boot' WHERE id = 'o1'`
    assert.include((yield* go("clipboard", { text: "x", op_id: "c1" })).text, "already ran (interrupted: whether it took effect isn't known")
    assert.include((yield* go("op_status", { op_id: "c1" })).text, "interrupted (the board's server stopped while it ran")
    assert.strictEqual((yield* fake.calls).length, before)
  })

  desktopTest("plan mode, reviewers, claims, and turning off gate desktop actions", function* ({ fake, desktop, sql, agent, task, go, refused }) {
    const claims = yield* DesktopClaims
    yield* sql`UPDATE tasks SET permission_mode = 'plan' WHERE id = ${task}`
    for (const [tool, args] of [
      ["act", step],
      ["launch", { name: "x" }],
      ["clipboard", { text: "x" }],
    ] as const)
      yield* refused(tool, args, "plan mode")
    assert.deepStrictEqual([(yield* fake.calls).filter((c) => c.tool === "run_steps").length, (yield* (yield* DesktopOpRepo).ofTask(task)).length], [0, 0])
    assert.isFalse((yield* go("windows")).error)
    yield* sql`UPDATE tasks SET permission_mode = 'default', title = 't' WHERE id = ${task}`
    assert.isFalse((yield* go("act", step)).error)
    assert.strictEqual((yield* fake.calls).filter((c) => c.tool === "run_steps").length, 1)
    const [reviewer, other] = [yield* fakeAgent(), yield* fakeAgent()]
    yield* sql`UPDATE tasks SET kind = 'review' WHERE id = ${reviewer.run.task_id}`
    const revRes = yield* ask(reviewer, "act", step)
    assert.isTrue(revRes.error && revRes.text.includes("reviewers"), revRes.text)
    const claimRes = yield* ask(other, "act", step)
    const key = (yield* sessionOf(agent)).slice("huntaway-".length)
    assert.isTrue(claimRes.error && claimRes.text.includes(`${key} ("t") is using this desktop`), claimRes.text)
    assert.isFalse((yield* ask(other, "windows")).error)
    assert.isNull(yield* claims.claim(other.run.task_id, LEASE_MS))
    assert.deepStrictEqual(yield* claims.claim(task, LEASE_MS), { task_id: other.run.task_id, at: LEASE_MS })

    yield* desktop.setEnabled(false)
    const before = (yield* fake.calls).length
    for (const [tool, args] of [
      ["act", step],
      ["launch", { name: "x" }],
      ["clipboard", {}],
      ["windows", {}],
    ] as const)
      yield* refused(tool, args, "turned off")
    const Health = Schema.fromJsonString(Schema.Struct({ driver: Schema.Struct({ error: Schema.String }) }))
    assert.include((yield* Schema.decodeEffect(Health)((yield* go("health")).text)).driver.error, "turned off")
    assert.deepStrictEqual([(yield* fake.calls).length, (yield* (yield* CuaDriver).status).state], [before, "stopped"])
  })

  desktopTest(
    "a locked screen stops everything but health and op_status",
    function* ({ fake, go, refused }) {
      for (const [tool, args] of [
        ["windows", {}],
        ["act", step],
      ] as const)
        yield* refused(tool, args, "is locked")
      const Health = Schema.fromJsonString(Schema.Struct({ locked: Schema.Boolean, driver: Schema.Struct({ version: Schema.String }) }))
      const health = yield* Schema.decodeEffect(Health)((yield* go("health")).text)
      assert.deepStrictEqual([health.locked, health.driver.version, (yield* go("op_status", { op_id: "a" })).error], [true, "0.0.0-fake", false])
      assert.strictEqual((yield* fake.calls).filter((c) => c.tool !== "check_permissions").length, 0)
    },
    { desktopLocked: true },
  )

  desktopTest("viewer gets frames with if_none_match hashing (HE-159), only while driver runs", function* ({ fake, desktop, task, go }) {
    assert.include((yield* desktop.frame({ task_id: task })).reason ?? "", "isn't running")
    yield* go("read", { pid: 4242, window_id: 7 })
    const { frame } = yield* desktop.frame({ task_id: task })
    assert.deepStrictEqual([frame?.mime, frame?.pid, frame?.window_id, frame?.width, (frame?.data.length ?? 0) > 100], ["image/png", 4242, 7, 160, true])
    assert.deepStrictEqual((yield* fake.calls).at(-1), {
      tool: "get_window_state",
      args: { pid: 4242, include_screenshot: true, window_id: 7, include_accessibility_tree: false, display_only: true, max_image_dimension: 1280 },
    })
    const hash = frame?.hash
    assert.isString(hash)
    const cachedHit = yield* desktop.frame({ task_id: task, if_none_match: hash })
    const miss = yield* desktop.frame({ task_id: task, if_none_match: "different" })
    assert.deepStrictEqual([cachedHit.frame, cachedHit.unchanged, miss.frame?.hash], [null, true, hash])
    yield* TestClock.adjust("1 second")
    const changed = yield* desktop.frame({ task_id: task, if_none_match: hash })
    assert.isNotNull(changed.frame)
    assert.notStrictEqual(changed.frame?.hash, hash)
    const secondHit = yield* desktop.frame({ task_id: task, if_none_match: changed.frame?.hash })
    assert.deepStrictEqual([secondHit.frame, secondHit.unchanged], [null, true])
    assert.isNull((yield* desktop.frame({ task_id: (yield* fakeAgent()).run.task_id })).frame?.pid)
    assert.strictEqual((yield* fake.calls).at(-1)?.tool, "get_desktop_state")
    yield* go("act", { ...step, pid: 4242, window_id: 7 })
    const ops = yield* desktop.ops(task)
    assert.deepStrictEqual([ops.ops.map((o) => o.summary), ops.target?.pid], [["click"], 4242])
    yield* desktop.setEnabled(false)
    assert.isNull((yield* desktop.frame({ task_id: task })).frame)
  })

  desktopTest("launch facts include desktop server when on, status/check/stop work, and driver idles out", function* ({ fake, desktop, agent, task, go }) {
    const [facts, driver] = [yield* LaunchFacts, yield* CuaDriver]
    const before = yield* desktop.status
    assert.deepStrictEqual(
      [before.enabled, before.installed, before.driver.state, before.locked],
      [true, { path: fake.bin, source: "env", version: null }, "stopped", false],
    )
    const on = (yield* facts.claude(agent.run, "go")).spec
    assert.deepStrictEqual([on.mcpServers !== null && "desktop" in on.mcpServers, on.mcpRun?.desktop], [true, true])
    assert.include(on.args.join(" "), "mcp__desktop__read")
    assert.include(on.systemPrompt ?? "", "You can see and use the desktop of test")
    const checked = yield* desktop.check
    assert.deepStrictEqual(
      [checked.check, checked.driver.state, checked.driver.version],
      ["accessibility: granted\nscreen_recording: granted", "running", "0.0.0-fake"],
    )
    yield* go("act", step)
    assert.strictEqual((yield* desktop.status).in_use_by?.task_id, task)
    assert.strictEqual((yield* desktop.stop).driver.state, "stopped")
    yield* go("apps")
    assert.strictEqual((yield* driver.status).state, "running")
    yield* TestClock.adjust("9 minutes")
    yield* go("apps")
    yield* TestClock.adjust("9 minutes")
    assert.strictEqual((yield* driver.status).state, "running")
    yield* TestClock.adjust(IDLE)
    let state = (yield* driver.status).state
    for (let i = 0; i < 100 && state !== "stopped"; i++) {
      yield* Effect.yieldNow
      state = (yield* driver.status).state
    }
    assert.strictEqual(state, "stopped")
    yield* go("apps")
    assert.strictEqual((yield* driver.status).state, "running")
    yield* desktop.setEnabled(false)
    const off = (yield* facts.claude(agent.run, "go")).spec
    assert.deepStrictEqual([off.mcpServers !== null && "desktop" in off.mcpServers, off.mcpRun?.desktop], [false, false])
    assert.notInclude(off.systemPrompt ?? "", "desktop of test")
  })
})
