import { assert, describe, it } from "@effect/vitest"
import { Context, Deferred, Effect, Layer, Option } from "effect"
import type { Scope } from "effect"
import { SqlClient } from "effect/sql"
import { LinkId, TaskId, Timestamp } from "@huntaway/contracts"
import type { Profile, RemoteToolCall, RunId, Task, ToolOutcome } from "@huntaway/contracts"
import { fakeAgent, TestBoard } from "@huntaway/testing"
import { mcpLayer } from "../Main.ts"
import { McpHooks } from "../mcp/McpHooks.ts"
import { OtherHosts } from "../mcp/OtherHosts.ts"
import type { OtherHost } from "../mcp/OtherHosts.ts"
import { agentOf, call, err, grant, keys, list, ok, profile, project, str, task } from "../mcp/tools/tests/board.ts"
import { MAX_HOPS } from "../mcp/tools/common.ts"
import { ToolCalls } from "../mcp/ToolCalls.ts"
import { toJson } from "../platform/columns.ts"
import { Identity } from "../platform/Identity.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { Projects } from "../projects/Projects.ts"
import { RunRepo } from "../runs/RunRepo.ts"
import { HostTools } from "./HostTools.ts"
import { LinkRepo } from "./LinkRepo.ts"
import type { LinkMode } from "./LinkRepo.ts"

const eq = (a: unknown, b: unknown, m?: string) => assert.deepStrictEqual(a, b, m)
const is = (a: unknown, b: unknown, m?: string) => assert.strictEqual(a, b, m)
const has = (a: string, b: string, m?: string) => assert.include(a, b, m)
const AT = Timestamp.make("2026-11-12T00:00:00.000Z")
const board = (name: string, others: Layer.Layer<OtherHosts>) =>
  Layer.fresh(HostTools.layer).pipe(Layer.provideMerge(mcpLayer(McpHooks.layerNone)), Layer.provideMerge(others), Layer.provideMerge(TestBoard({ name })))

type BoardServices = Layer.Success<ReturnType<typeof board>>
type Board = Context.Context<BoardServices>
const on =
  (ctx: Board) =>
  <A, E, R extends BoardServices | Scope.Scope>(effect: Effect.Effect<A, E, R>) =>
    Effect.provideContext(effect, ctx)

const linked = (mode: LinkMode = "outbound", via: "dialled" | "dial-in" = mode === "inbound" ? "dial-in" : "dialled") =>
  Effect.gen(function* () {
    const [hubReady, hostReady] = [yield* Deferred.make<Board>(), yield* Deferred.make<Board>()]
    const asked = { up: new Array<RemoteToolCall>(), down: new Array<RemoteToolCall>() }
    const hostIdOf = Effect.map(Deferred.await(hostReady), (ctx) => LinkId.make(Context.get(ctx, Identity).hostId))
    const callDown = (c: RemoteToolCall) =>
      Effect.flatMap(Deferred.await(hostReady), (ctx) => (asked.down.push(c), on(ctx)(Effect.flatMap(ToolCalls, (calls) => calls.remote(c)))))
    const hubOthers = Layer.succeed(
      OtherHosts,
      OtherHosts.of({ links: Effect.map(hostIdOf, (id): ReadonlyArray<OtherHost> => [{ id, name: "homeserver", call: callDown }]), hubs: Effect.succeed([]) }),
    )
    const hostOthers = Layer.succeed(
      OtherHosts,
      OtherHosts.of({
        links: Effect.succeed([]),
        hubs: Effect.gen(function* () {
          const [hub, host] = [yield* Deferred.await(hubReady), yield* hostIdOf]
          const callUp = (c: RemoteToolCall): Effect.Effect<ToolOutcome> => {
            asked.up.push(c)
            const req = {
              profile: c.profile,
              tool: c.tool,
              args: c.args,
              call_id: c.call_id ?? "none",
              ...(c.hops === undefined ? {} : { hops: c.hops }),
              ...(c.unlimited_hops === undefined ? {} : { unlimited_hops: c.unlimited_hops }),
            }
            return on(hub)(Effect.flatMap(HostTools, (tools) => tools.takeUp(host, via, req)))
          }
          return [{ id: Context.get(hub, Identity).hostId, name: "desktop", call: callUp }]
        }),
      }),
    )
    const [hubCtx, hostCtx] = [yield* Layer.build(board("desktop", hubOthers)), yield* Layer.build(board("homeserver", hostOthers))]
    yield* Deferred.succeed(hubReady, hubCtx)
    yield* Deferred.succeed(hostReady, hostCtx)
    const hostId = LinkId.make(Context.get(hostCtx, Identity).hostId)
    yield* on(hubCtx)(
      Effect.flatMap(LinkRepo, (repo) => repo.upsert({ id: hostId, name: "homeserver", mode, url: "http://homeserver:7879", token: "t", ssh: null, now: AT })),
    )
    return { hub: on(hubCtx), host: on(hostCtx), hubId: Context.get(hubCtx, Identity).hostId, hostId, asked }
  })

const placeAssistant = (p: Profile, host: LinkId | null) =>
  Effect.flatMap(Profiles, (profiles) => profiles.update(p.id, { assistant_host: host })).pipe(Effect.orDie)

const boards = (mode?: LinkMode, via?: "dialled" | "dial-in") =>
  Effect.gen(function* () {
    const b = yield* linked(mode, via)
    const onHub = yield* b.hub(
      Effect.gen(function* () {
        const personal = yield* profile("personal")
        yield* placeAssistant(personal, b.hostId)
        const work = yield* profile("work")
        return {
          personal,
          work,
          hubTask: yield* task(yield* project(personal, "hub-p", "HUB"), "On the hub"),
          workTask: yield* task(yield* project(work, "hub-w", "WRK"), "Work only"),
        }
      }),
    )
    const { me, lapTask } = yield* b.host(
      Effect.gen(function* () {
        const mine = yield* profile("personal")
        return { lapTask: yield* task(yield* project(mine, "host-p", "LAP"), "On the host"), me: yield* agentOf(mine) }
      }),
    )
    const ask = (tool: string, args: Readonly<Record<string, unknown>>) => b.host(call(me, tool, args))
    const askOk = (tool: string, args: Readonly<Record<string, unknown>>) => Effect.map(ask(tool, args), ok)
    const askErr = (tool: string, args: Readonly<Record<string, unknown>>) => Effect.map(ask(tool, args), err)
    const letIn = (uplink: boolean) => b.hub(Effect.flatMap(LinkRepo, (repo) => repo.setUplink(b.hostId, uplink)))
    return { ...b, ...onHub, me, lapTask, ask, askOk, askErr, letIn }
  })

const countTasks = (title?: string) =>
  Effect.flatMap(SqlClient.SqlClient, (sql) =>
    title === undefined
      ? sql<{ readonly n: number }>`SELECT COUNT(*) AS n FROM tasks`
      : sql<{ readonly n: number }>`SELECT COUNT(*) AS n FROM tasks WHERE title = ${title}`,
  ).pipe(
    Effect.map((rows) => rows[0]?.n ?? 0),
    Effect.orDie,
  )
const projectKeys = (rows: ReadonlyArray<Readonly<Record<string, unknown>>>) => rows.map((r) => String(r["key"])).toSorted()
const value = (o: ToolOutcome) => (o._tag === "Ok" ? o.value : assert.fail(`it failed: ${o._tag === "Err" ? o.message : (o.why ?? "off")}`))
const failure = (o: ToolOutcome) => (o._tag === "Err" ? o.message : assert.fail(`it didn't fail: ${o._tag}`))
const hopsOf = (id: TaskId) =>
  Effect.flatMap(RunRepo, (runs) => runs.latest(id)).pipe(Effect.map((r) => (Option.isSome(r) ? r.value.hops : assert.fail("no run"))))
const setHops = (agent: { readonly run: { readonly id: RunId } }, hops: number) => Effect.flatMap(RunRepo, (runs) => runs.update(agent.run.id, { hops }))
const unlimited = ({ project_id: id }: Task, off: boolean) =>
  id === null ? Effect.die("no project") : Effect.flatMap(Projects, (projects) => projects.update(id, { unlimited_agent_messages: off })).pipe(Effect.orDie)
const SWITCH = `the user can switch on "Let this host's agents use this board" for homeserver in Settings → Hosts there`
const hostTest = <A>(name: string, f: () => Generator<Effect.Effect<unknown, object | string | void, Scope.Scope>, A, never>) =>
  it.effect(name, () => Effect.gen(f).pipe(Effect.scoped))

describe("board tools up a link", () => {
  hostTest("a host's agents use the hub's board only when it lets them", function* () {
    const b = yield* boards()
    let e = yield* b.askErr("get_task", { task_id: "HUB-1" })
    assert.isTrue(e.startsWith("not found") && e.includes("desktop doesn't let this host's agents use its board"), e)
    has(e, SWITCH)
    eq(projectKeys(list(yield* b.ask("list_projects", {}))), ["LAP"])
    yield* b.letIn(true)
    const t = yield* b.askOk("get_task", { task_id: "HUB-1" })
    eq(
      [t["key"], t["id"], (yield* b.askOk("get_task", { task_id: b.hubTask.id }))["key"], (yield* b.askOk("get_task", { task_id: "LAP-1" }))["title"]],
      ["HUB-1", b.hubTask.id, "HUB-1", "On the host"],
    )
    const made = yield* b.askOk("create_task", { project_id: "HUB", title: "From the assistant", model: "fable", effort: "low", start: false })
    const hubAgent = yield* b.hub(agentOf(b.personal))
    const there = ok(yield* b.hub(call(hubAgent, "get_task", { task_id: str(made, "id") })))
    yield* b.askOk("update_task", { task_id: "HUB-1", title: "Renamed", effort: "medium" })
    eq([there["title"], there["model"], there["effort"], yield* b.host(countTasks("From the assistant"))], ["From the assistant", "fable", "low", 0])
    eq(
      [(yield* b.askOk("get_task", { task_id: "HUB-1" }))["title"], list(yield* b.ask("list_tasks", { project_id: "HUB", host: "desktop" })).length],
      ["Renamed", 2],
    )
    eq(projectKeys(list(yield* b.ask("list_projects", {}))), ["HUB", "LAP"])
    for (const r of ["WRK-1", b.workTask.id]) {
      for (const c of [
        { tool: "get_task", args: { task_id: r } },
        { tool: "update_task", args: { task_id: r, title: "Mine now" } },
        { tool: "send_to_task", args: { task_id: r, message: "hi" } },
      ]) {
        e = yield* b.askErr(c.tool, c.args)
        assert.isTrue(e.startsWith("not found"), `${c.tool} ${r}: ${e}`)
      }
    }
    assert.isTrue((yield* b.askErr("create_task", { project_id: "WRK", title: "Sneaky" })).startsWith("not found"))
    assert.notInclude(yield* toJson(list(yield* b.ask("list_tasks", { project_id: "all" }))), "Work only")
    is(yield* b.hub(countTasks("Sneaky")), 0)
    yield* b.hub(grant(b.work, ["personal"]))
    is((yield* b.askOk("get_task", { task_id: "work:WRK-1" }))["title"], "Work only")
    yield* b.letIn(false)
    has(yield* b.askErr("get_task", { task_id: "HUB-1" }), "doesn't let this host's agents use its board")
  })
  hostTest("a message to another host's task carries the hops of the agent's turn, up and down (HE-26)", function* () {
    const b = yield* boards()
    yield* b.letIn(true)
    yield* b.host(setHops(b.me, 1))
    yield* b.askOk("send_to_task", { task_id: "HUB-1", message: "hi" })
    is(yield* b.hub(hopsOf(b.hubTask.id)), 2)
    const hubAgent = yield* b.hub(agentOf(b.personal))
    yield* b.hub(setHops(hubAgent, 2))
    const lap = ok(yield* b.hub(call(hubAgent, "send_to_task", { task_id: "LAP-1", message: "hi" })))
    is(yield* b.host(hopsOf(TaskId.make(str(lap, "id")))), MAX_HOPS)
    yield* b.host(setHops(b.me, MAX_HOPS))
    has(yield* b.askErr("send_to_task", { task_id: "HUB-1", message: "again" }), "The message wasn't sent")
    const req = { profile: "personal", tool: "send_to_task", args: { task_id: "LAP-1", message: "again" }, call_id: null, hops: MAX_HOPS }
    has(failure(yield* b.host(Effect.flatMap(ToolCalls, (calls) => calls.remote(req)))), "The message wasn't sent")
  })
  hostTest("the limit goes across hosts only when both tasks' projects have it off (HE-173)", function* () {
    const b = yield* boards()
    yield* b.letIn(true)
    const mine = yield* b.host(fakeAgent({ task: b.lapTask.id }))
    yield* b.host(setHops(mine, MAX_HOPS))
    const up = b.host(call(mine, "send_to_task", { task_id: "HUB-1", message: "hi" }))
    for (const [host, hub] of [
      [true, false],
      [false, true],
    ] as const) {
      yield* b.host(unlimited(b.lapTask, host))
      yield* b.hub(unlimited(b.hubTask, hub))
      has(err(yield* up), "The message wasn't sent")
    }
    yield* b.host(unlimited(b.lapTask, true))
    ok(yield* up)
    is(yield* b.hub(hopsOf(b.hubTask.id)), MAX_HOPS + 1)

    const theirs = yield* b.hub(fakeAgent({ task: b.hubTask.id }))
    yield* b.hub(setHops(theirs, MAX_HOPS))
    const down = b.hub(call(theirs, "send_to_task", { task_id: "LAP-1", message: "hi" }))
    ok(yield* down)
    yield* b.host(unlimited(b.lapTask, false))
    has(err(yield* down), "The message wasn't sent")
  })
  hostTest("calls up a link run once, and never go back down or further up", function* () {
    const b = yield* boards()
    yield* b.letIn(true)
    const up = (callId: string, tool: string, args: unknown, host: LinkId = b.hostId, prof = "personal") =>
      b.hub(Effect.flatMap(HostTools, (tools) => tools.takeUp(host, "dialled", { call_id: callId, tool, profile: prof, args })))
    const idOf = (o: ToolOutcome) => {
      const v = value(o)
      return typeof v === "object" && v !== null && "id" in v ? String(v.id) : assert.fail("no id")
    }
    const before = yield* b.hub(countTasks())
    const once = { project_id: "HUB", title: "Once", start: false }
    const [first, second] = yield* Effect.all([up("dup", "create_task", once), up("dup", "create_task", once)], { concurrency: "unbounded" })
    const again = yield* up("dup", "create_task", once)
    eq([idOf(first), idOf(second), yield* b.hub(countTasks())], [idOf(again), idOf(again), before + 1])
    const elsewhere = LinkId.make("elsewhere")
    yield* b.hub(
      Effect.gen(function* () {
        const repo = yield* LinkRepo
        yield* repo.upsert({ id: elsewhere, name: "elsewhere", mode: "outbound", url: "http://elsewhere", token: "t", ssh: null, now: AT })
        yield* repo.setUplink(elsewhere, true)
        yield* placeAssistant(b.personal, elsewhere)
      }),
    )
    assert.notStrictEqual(idOf(yield* up("dup", "create_task", once, elsewhere)), idOf(again))
    is(yield* b.hub(countTasks()), before + 2)
    yield* b.hub(placeAssistant(b.personal, b.hostId))
    const asked = b.asked.down.length
    assert.isTrue(failure(yield* up("back", "get_task", { task_id: "LAP-1" })).startsWith("not found"))
    assert.notInclude(yield* toJson(value(yield* up("list", "list_projects", {}))), "LAP")
    eq([b.asked.down.length, b.asked.up.length], [asked, 0])
    for (const h of ["homeserver", b.hostId]) {
      is(
        failure(yield* up(`named-${h}`, "get_task", { task_id: "LAP-1", host: h })),
        `${h} is the host this call came up from (homeserver), and desktop doesn't pass calls back down: leave out host to use that host's own board`,
      )
    }
    for (const tool of ["wait", "request_user_input", "submit_review", "track_work"])
      is(failure(yield* up(`t-${tool}`, tool, {})), `${tool} only works on the host the agent runs on`)
    is((yield* up("x", "list_projects", {}, b.hostId, "stranger"))._tag, "Off")
    is(
      failure(yield* up("del", "delete_task", { task_id: "HUB-1" })),
      "deleting HUB-1 needs the user's approval, which only an agent on the task's own host can ask for; ask the user to delete it on the board",
    )
  })
  hostTest("calls that come another way than the host is linked aren't taken", function* () {
    const b = yield* boards("outbound", "dial-in")
    yield* b.letIn(true)
    const before = yield* b.hub(countTasks())
    for (const c of [
      { tool: "create_task", args: { project_id: "HUB", title: "Planted", start: true } },
      { tool: "get_task", args: { task_id: "HUB-1" } },
    ]) {
      has(yield* b.askErr(c.tool, c.args), "desktop links homeserver itself, and this call came another way, so it isn't taken", c.tool)
    }
    eq(projectKeys(list(yield* b.ask("list_projects", {}))), ["LAP"])
    is(yield* b.hub(countTasks()), before)
    const c = yield* boards("inbound", "dialled")
    yield* c.letIn(true)
    has(yield* c.askErr("get_task", { task_id: "HUB-1" }), "desktop links homeserver as a host that dials in, and this call came another way")
    const d = yield* boards("inbound")
    yield* d.letIn(true)
    is((yield* d.askOk("get_task", { task_id: "HUB-1" }))["title"], "On the hub")
  })
  hostTest("only the profiles whose assistant runs on a host use the hub from it", function* () {
    const b = yield* boards()
    yield* b.letIn(true)
    const sneaky = yield* b.host(Effect.flatMap(profile("work"), agentOf))
    for (const c of [
      { tool: "get_task", args: { task_id: "WRK-1" } },
      { tool: "get_task", args: { task_id: b.workTask.id } },
      { tool: "send_to_task", args: { task_id: "WRK-1", message: "hi" } },
      { tool: "create_task", args: { project_id: "WRK", title: "Planted" } },
    ]) {
      const e = err(yield* b.host(call(sneaky, c.tool, c.args)))
      assert.isTrue(e.startsWith("not found") && e.includes("only in the profiles whose assistant runs on homeserver, and work isn't one"), `${c.tool}: ${e}`)
    }
    const listed = yield* toJson(list(yield* b.host(call(sneaky, "list_projects", {}))))
    assert.isTrue(!listed.includes("WRK") && !listed.includes("HUB"), listed)
    is(yield* b.hub(countTasks("Planted")), 0)
    yield* b.hub(placeAssistant(b.personal, null))
    has(yield* b.askErr("get_task", { task_id: "HUB-1" }), "personal isn't one")
    yield* b.hub(placeAssistant(b.personal, b.hostId))
    eq([(yield* b.askOk("get_task", { task_id: "HUB-1" }))["key"], (yield* b.host(call(sneaky, "get_task", { task_id: "WRK-1" })))._tag], ["HUB-1", "Err"])
  })
  hostTest("a hub's agents reach a linked host's board, and a host that has it but refuses says why", function* () {
    const b = yield* boards()
    const hubAgent = yield* b.hub(agentOf(b.personal))
    const askHub = (tool: string, args: Readonly<Record<string, unknown>>) => b.hub(call(hubAgent, tool, args))
    eq(
      [ok(yield* askHub("get_task", { task_id: "LAP-1" }))["title"], ok(yield* askHub("get_task", { task_id: "LAP-1", host: "HomeServer" }))["title"]],
      ["On the host", "On the host"],
    )
    eq(
      [
        b.asked.down.every((c) => c.profile === "personal" && c.call_id === null),
        b.asked.down.some((c) => typeof c.args === "object" && c.args !== null && "host" in c.args),
      ],
      [true, false],
    )
    eq(keys(list(yield* askHub("list_projects", {})), "key").toSorted(), ["personal:HUB", "personal:LAP"])
    is(
      err(yield* askHub("delete_task", { task_id: "LAP-1" })),
      "deleting LAP-1 needs the user's approval, which only an agent on the task's own host can ask for; ask the user to delete it on the board",
    )
    has(err(yield* askHub("wait", { reason: "r", tasks: ["LAP-1"] })), "not found on this host")
    is(err(yield* askHub("get_task", { task_id: "NOPE-1" })), "not found: task NOPE-1")
    const stranger = yield* b.hub(Effect.flatMap(profile("stranger"), agentOf))
    is(err(yield* b.hub(call(stranger, "get_task", { task_id: "LAP-1" }))), "not found: task LAP-1")
    const remote = (req: RemoteToolCall) => b.host(Effect.flatMap(ToolCalls, (calls) => calls.remote(req)))
    eq(yield* remote({ profile: "stranger", tool: "get_task", args: { task_id: "LAP-1" }, call_id: null }), {
      _tag: "Err",
      message: "not found: homeserver has no profile named stranger, and no profile there lets its agents in",
      not_found: true,
    })
    eq(yield* remote({ profile: "personal", tool: "finish_work", args: {}, call_id: null }), {
      _tag: "Err",
      message: "finish_work only works on the host the agent runs on",
      not_found: false,
    })
  })
})
