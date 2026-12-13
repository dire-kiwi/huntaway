import { assert, describe, it } from "@effect/vitest"
import { Effect, Layer } from "effect"
import type { RemoteToolCall, ToolOutcome } from "@huntaway/contracts"
import { TestBoard } from "@huntaway/testing"
import { mcpLayer } from "../Main.ts"
import { McpHooks } from "./McpHooks.ts"
import { OtherHosts } from "./OtherHosts.ts"
import type { OtherHost } from "./OtherHosts.ts"
import { agentOf, at, bound, deep, eq, inc, nth, profile, project, task } from "./tools/tests/board.ts"

const scripted = (id: string, name: string, answer: (call: RemoteToolCall) => ToolOutcome) => {
  const asked: Array<RemoteToolCall> = []
  const host: OtherHost = {
    id,
    name,
    call: (c) =>
      Effect.sync(() => {
        asked.push(c)
        return answer(c)
      }),
  }
  return { host, asked }
}
const notFound = (what: string): ToolOutcome => ({ _tag: "Err", message: `not found: ${what}`, not_found: true })
const taskOf = (c: RemoteToolCall) => (typeof c.args === "object" && c.args !== null && "task_id" in c.args ? String(c.args.task_id) : "")
const over = (links: ReadonlyArray<OtherHost>, hubs: ReadonlyArray<OtherHost>) =>
  mcpLayer(McpHooks.layerNone).pipe(
    Layer.provideMerge(Layer.succeed(OtherHosts, OtherHosts.of({ links: Effect.succeed(links), hubs: Effect.succeed(hubs) }))),
    Layer.provideMerge(TestBoard({ name: "mybox" })),
  )

const laptop = scripted("l1", "Laptop", (c) =>
  ["LAP-1", "t-lap"].includes(taskOf(c))
    ? { _tag: "Ok", value: { id: "t-lap", key: "LAP-1", title: "On the laptop", status: "todo" } }
    : notFound(`task ${taskOf(c)}`),
)
const strict = scripted("l2", "strict", (c) =>
  taskOf(c) === "STR-1" ? { _tag: "Err", message: "deleting STR-1 needs the user's approval", not_found: false } : notFound(`task ${taskOf(c)}`),
)
const lists: Record<string, ToolOutcome> = {
  l1: { _tag: "Ok", value: [{ id: "p-lap", key: "LAP" }] },
  hub: {
    _tag: "Ok",
    value: [
      { id: "p-lap", key: "LAP" },
      { id: "p-hub", key: "HUB" },
    ],
  },
}
const lister = (id: string, name: string) => scripted(id, name, () => lists[id] ?? notFound("?"))

describe("board tools across hosts", () => {
  it.effect("falls back across links and hubs, reports refusals, and tracks remote tasks", () => {
    const off = scripted("hub", "desktop", () => ({ _tag: "Off", why: null }))
    return Effect.gen(function* () {
      const m = bound(yield* agentOf(yield* profile("personal")))
      eq((yield* m.ok("get_task", { task_id: "LAP-1" }))["title"], "On the laptop")
      deep(laptop.asked.at(-1), { profile: "personal", tool: "get_task", args: { task_id: "LAP-1" }, call_id: null, hops: 0 })
      eq(yield* m.err("delete_task", { task_id: "STR-1" }), "deleting STR-1 needs the user's approval")
      eq(
        yield* m.err("get_task", { task_id: "NOPE-1" }),
        `not found: task NOPE-1 (desktop doesn't let this host's agents use its board; the user can switch on "Let this host's agents use this board" for mybox in Settings → Hosts there)`,
      )
      assert.isTrue((off.asked.at(-1)?.call_id ?? "").length > 0)
      yield* task(yield* project(yield* profile("other"), "kiwi", "KIW"), "Mine")
      const asked = laptop.asked.length
      assert.isTrue((yield* m.err("get_task", { task_id: "KIW-1" })).startsWith("not found"))
      eq(laptop.asked.length, asked + 1)

      const tracked = yield* m.ok("track_work", { title: "The laptop's task", task: "LAP-1" })
      deep([at(tracked, "item", "task_id"), at(tracked, "item", "task_key")], ["t-lap", "LAP-1"])
      const first = nth((yield* m.ok("list_tracked_work", {}))["items"])
      deep(
        ["key", "title", "status"].map((k) => at(first, "task", k)),
        ["LAP-1", "On the laptop", "todo"],
      )
      inc(yield* m.err("track_work", { title: "Lost", task: "NOPE-1" }), "task NOPE-1: not found: task NOPE-1")
    }).pipe(Effect.provide(over([laptop.host, strict.host], [off.host])))
  })

  it.effect("merges lists from links/hubs, routes explicit host names, and rejects unknown host without a hub", () => {
    const [link, hub] = [lister("l1", "Laptop"), lister("hub", "desktop")]
    return Effect.gen(function* () {
      const p = yield* profile("personal")
      yield* project(p, "web", "WEB")
      const m = bound(yield* agentOf(p))
      deep(
        (yield* m.list("list_projects", {})).map((r) => r["key"]),
        ["WEB", "LAP", "HUB"],
      )
      const asked = link.asked.length
      yield* m.list("list_tasks", { project_id: "WEB" })
      eq(link.asked.length, asked)
      yield* m.list("list_tasks", { project_id: "all" })
      eq(link.asked.length, asked + 1)

      deep([(yield* m.list("list_projects", { host: "LAPTOP" })).length, link.asked.at(-1)?.args], [1, {}])
      eq((yield* m.list("list_projects", { host: "l1" })).length, 1)
      deep([(yield* m.list("list_projects", { host: "far-away" })).length, hub.asked.at(-1)?.args], [2, { host: "far-away" }])
      deep(
        (yield* m.list("list_projects", { host: "MyBox" })).map((r) => r["key"]),
        ["WEB"],
      )
    }).pipe(Effect.provide(over([link.host], [hub.host])))
  })

  it.effect("with no hub, a host it doesn't link isn't one", () =>
    Effect.gen(function* () {
      const m = bound(yield* agentOf(yield* profile("personal")))
      eq(yield* m.err("list_projects", { host: "far-away" }), "no linked host named far-away")
    }).pipe(Effect.provide(over([], []))),
  )
})
