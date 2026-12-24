import { assert, describe } from "@effect/vitest"
import { Effect, FileSystem, Schema } from "effect"
import { LinkId } from "@huntaway/contracts"
import type { ProfileId } from "@huntaway/contracts"
import { boardClient, dialIn, hostsWhen, isConnected, itLiveHttp, linkHost, mcpCaller, seedMcpRun, startBoard } from "./helpers.ts"
import type { Board, ServerInfo } from "./helpers.ts"

const Found = Schema.fromJsonString(Schema.Struct({ key: Schema.String, title: Schema.String, host: Schema.String }))

const boardWith = (s: ServerInfo & { readonly board: Board }, name: string, key: string, title: string) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const profile = yield* s.board("profiles.create", { profile: { name } })
    const folder = `${s.dataDir}/${key.toLowerCase()}`
    yield* fs.makeDirectory(folder, { recursive: true })
    const project = yield* s.board("projects.create", { project: { profile_id: profile.id, name: key.toLowerCase(), key, repo_path: folder } })
    yield* s.board("tasks.create", { task: { project_id: project.id, title, use_worktree: false, start: false } })
    return profile
  })

/** Both at once: settings sync makes a profile of one on the other soon after, and the name would be taken. */
const bothBoards = (hub: ServerInfo & { readonly board: Board }, host: ServerInfo & { readonly board: Board }) =>
  Effect.all([boardWith(hub, "personal", "HUB", "On the hub"), boardWith(host, "personal", "LAP", "On the host")], { concurrency: 2 })

const agentOn = (s: ServerInfo, profileId: ProfileId, run: string) =>
  Effect.gen(function* () {
    yield* seedMcpRun(s.dataDir, run, { profileId, taskType: "scratch" })
    const mcp = yield* mcpCaller(s, run)
    return (name: string, args: unknown) => mcp.call(name, args).pipe(Effect.orDie)
  })

describe("board tools across hosts, whole servers", () => {
  itLiveHttp(
    "a hub's agent finds a task on the host it dials, and the host's assistant uses the hub's board once it may",
    Effect.gen(function* () {
      const [hub, host] = [yield* startBoard(), yield* startBoard()]
      yield* linkHost(hub.board, host, host.id)
      const [onHub, onHost] = yield* bothBoards(hub, host)

      const hubAgent = yield* agentOn(hub, onHub.id, "hub-run")
      const found = yield* hubAgent("get_task", { task_id: "LAP-1" })
      assert.isFalse(found.error, found.text)
      const task = yield* Schema.decodeEffect(Found)(found.text)
      assert.deepStrictEqual([task.key, task.title], ["LAP-1", "On the host"])
      const listed = yield* hubAgent("list_projects", {})
      assert.include(listed.text, '"LAP"')
      assert.include(listed.text, '"HUB"')

      const hostAgent = yield* agentOn(host, onHost.id, "host-run")
      const off = yield* hostAgent("get_task", { task_id: "HUB-1" })
      assert.isTrue(off.error)
      assert.include(off.text, "doesn't let this host's agents use its board")
      yield* hub.board("hub.hosts.update", { id: LinkId.make(host.id), uplink: true })
      assert.include((yield* hostAgent("get_task", { task_id: "HUB-1" })).text, "personal isn't one")
      yield* hub.board("profiles.update", { id: onHub.id, patch: { assistant_host: LinkId.make(host.id) } })
      const up = yield* hostAgent("get_task", { task_id: "HUB-1" })
      assert.isFalse(up.error, up.text)
      assert.strictEqual((yield* Schema.decodeEffect(Found)(up.text)).title, "On the hub")
      assert.include((yield* hostAgent("wait", { reason: "r", tasks: ["HUB-1"] })).text, "not found on this host")
    }),
  )

  itLiveHttp(
    "a host that dialled in passes its assistant's calls up on its own connection, and the hub takes no other",
    Effect.gen(function* () {
      const hub = yield* startBoard()
      const { host, hubToken } = yield* dialIn(hub)
      yield* hostsWhen(hub.board, isConnected(host.id))
      const [onHub, onHost] = yield* bothBoards(hub, host)
      yield* hub.board("hub.hosts.update", { id: LinkId.make(host.id), uplink: true })
      yield* hub.board("profiles.update", { id: onHub.id, patch: { assistant_host: LinkId.make(host.id) } })

      const hostAgent = yield* agentOn(host, onHost.id, "host-run")
      const up = yield* hostAgent("get_task", { task_id: "HUB-1" })
      assert.isFalse(up.error, up.text)
      assert.strictEqual((yield* Schema.decodeEffect(Found)(up.text)).title, "On the hub")
      const made = yield* hostAgent("create_task", { project_id: "HUB", title: "From the host", start: false })
      assert.isFalse(made.error, made.text)
      assert.include((yield* hostAgent("list_tasks", { project_id: "HUB" })).text, "From the host")
      const hubAgent = yield* agentOn(hub, onHub.id, "hub-run")
      assert.include((yield* hubAgent("get_task", { task_id: "LAP-1" })).text, "On the host")

      const stranger = yield* boardClient({ port: hub.port, token: hubToken })
      assert.strictEqual((yield* stranger("tools.call", { profile: "personal", tool: "list_projects", args: {}, call_id: "x", up: true }))._tag, "Off")
      assert.strictEqual((yield* stranger("tools.call", { profile: "personal", tool: "list_projects", args: {}, call_id: null, up: false }))._tag, "Off")
    }),
  )
})
