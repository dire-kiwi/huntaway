import { assert, describe } from "@effect/vitest"
import { Effect, Exit, Option, Stream } from "effect"
import { LinkId } from "@huntaway/contracts"
import type { GlobalAgentTools } from "@huntaway/contracts"
import { addHost, dialIn, HOST_SERVE, hostEntry, hostsWhen, isConnected, itLive, relayedClient, relayTicket, startBoard, untilStream } from "./helpers.ts"
import type { Board } from "./helpers.ts"

const toolsWhen = (board: Board, ready: (tools: GlobalAgentTools) => boolean, what: string) =>
  untilStream(
    board("board.watch", {}).pipe(
      Stream.filter((m) => m.type === "snapshot" || m.type === "agent_tools_changed"),
      Stream.mapEffect(() => Effect.orDie(board("agentTools.get", undefined)), { concurrency: 1 }),
    ),
    ready,
    what,
  )

const HOST_SKILL = "---\nname: from-host\ndescription: A host's own.\n---\n\nKept here.\n"
const SKILL = "---\nname: deploy-notes\ndescription: How this fleet deploys.\n---\n\nUse the release script.\n"

describe("the mesh, whole servers", () => {
  itLive(
    "hosts linked in a chain by URL each show and reach every other, both ways",
    Effect.gen(function* () {
      const [a, b, c] = [yield* startBoard(), yield* startBoard(), yield* startBoard()]
      assert.include(a.info.capabilities, "mesh")
      yield* addHost(a.board, b)
      yield* addHost(b.board, c)

      const onB = yield* hostsWhen(b.board, (hs) => isConnected(a.id)(hs) && isConnected(c.id)(hs), "B shows A and C")
      assert.deepStrictEqual([hostEntry(onB, a.id)?.mode, hostEntry(onB, a.id)?.mesh, hostEntry(onB, c.id)?.mesh], ["reverse", undefined, true])
      const onC = yield* hostsWhen(c.board, (hs) => isConnected(a.id)(hs) && isConnected(b.id)(hs), "C shows A and B")
      assert.strictEqual(hostEntry(onC, b.id)?.mode, "reverse")
      assert.deepStrictEqual([hostEntry(onC, a.id)?.mode, hostEntry(onC, a.id)?.through, hostEntry(onC, a.id)?.route], ["mesh", b.id, [b.id]])
      const onA = yield* hostsWhen(a.board, isConnected(c.id), "A shows C")
      assert.deepStrictEqual([hostEntry(onA, c.id)?.mode, hostEntry(onA, c.id)?.through], ["mesh", b.id])
      assert.deepStrictEqual(onA.map((h) => h.id).toSorted(), [a.id, b.id, c.id].toSorted())

      const cToB = yield* relayedClient(c.port, null, relayTicket(c.board, b.id))
      assert.strictEqual((yield* cToB("host.info", undefined)).host_id, b.id)
      const cToA = yield* relayedClient(c.port, null, relayTicket(c.board, a.id))
      assert.strictEqual((yield* cToA("host.info", undefined)).host_id, a.id)
      assert.isArray(yield* cToA("profiles.list", undefined))
      const aToC = yield* relayedClient(a.port, null, relayTicket(a.board, c.id))
      assert.strictEqual((yield* aToC("host.info", undefined)).host_id, c.id)

      yield* b.board("host.updateSettings", { patch: { role: "access" } })
      assert.strictEqual((yield* b.board("host.info", undefined)).role, "access")
      assert.strictEqual((yield* cToB("host.info", undefined)).role, "access")

      yield* a.board("hub.hosts.update", { id: LinkId.make(b.id), mesh: false })
      yield* hostsWhen(b.board, (hs) => !isConnected(a.id)(hs), "B no longer reaches A")
      yield* hostsWhen(c.board, (hs) => hostEntry(hs, a.id) === undefined, "C no longer reaches A")
      yield* hostsWhen(a.board, (hs) => isConnected(b.id)(hs) && isConnected(c.id)(hs), "A still reaches B and C")
      assert.strictEqual((yield* Effect.flip(c.board("hub.hosts.openRelay", { host_id: a.id })))._tag, "NotFound")
    }),
    90_000,
  )

  itLive(
    "a host that dials in to a hub shares the hub's board, settings included, once the hub turns its Mesh switch on, and not after it's off",
    Effect.gen(function* () {
      const [hub, other] = [yield* startBoard(), yield* startBoard()]
      const { host } = yield* dialIn(hub)
      yield* addHost(hub.board, other)

      const onHub = yield* hostsWhen(hub.board, isConnected(host.id), "the hub shows the host")
      assert.deepStrictEqual([hostEntry(onHub, host.id)?.mode, hostEntry(onHub, host.id)?.mesh], ["inbound", false])
      assert.strictEqual((yield* Effect.flip(host.board("hub.hosts.openRelay", { host_id: hub.id })))._tag, "NotFound")

      yield* host.board("agentTools.addSkill", { project_id: null, skill: { content: HOST_SKILL } })
      yield* hub.board("agentTools.addServer", { project_id: null, server: { name: "hub-only", config: { type: "http", url: "https://hub.example.com/mcp" } } })
      yield* toolsWhen(other.board, (t) => t.mcp_servers.some((s) => s.name === "hub-only"), "the other host has the hub's server")
      assert.isFalse(
        (yield* hub.board("agentTools.get", undefined)).skills.some((s) => s.name === "from-host"),
        "the hub took the host's skill",
      )
      assert.isFalse(
        (yield* other.board("agentTools.get", undefined)).skills.some((s) => s.name === "from-host"),
        "the other host has the host's skill",
      )
      assert.isFalse(
        (yield* host.board("agentTools.get", undefined)).mcp_servers.some((s) => s.name === "hub-only"),
        "the host has the hub's server",
      )

      yield* hub.board("hub.hosts.update", { id: LinkId.make(host.id), mesh: true })
      yield* toolsWhen(host.board, (t) => t.mcp_servers.some((s) => s.name === "hub-only"), "the host has the hub's server")
      yield* toolsWhen(other.board, (t) => t.skills.some((s) => s.name === "from-host"), "the other host has the host's skill")
      assert.strictEqual(hostEntry(yield* hostsWhen(host.board, isConnected(hub.id), "the host shows the hub"), hub.id)?.mode, "hub")

      const toHub = yield* relayedClient(host.port, null, relayTicket(host.board, hub.id))
      assert.strictEqual((yield* toHub("host.info", undefined)).host_id, hub.id)

      yield* hub.board("hub.hosts.update", { id: LinkId.make(host.id), mesh: false })
      yield* hostsWhen(host.board, (hs) => !isConnected(hub.id)(hs), "the host no longer reaches the hub")
      yield* hostsWhen(hub.board, isConnected(host.id), "the hub reaches the host again")
      const after = yield* Effect.exit(toHub("host.info", undefined).pipe(Effect.timeout("10 seconds")))
      assert.isTrue(Exit.isFailure(after), "a relay the host opened while its Mesh was on still answers")
    }),
    90_000,
  )

  itLive(
    "global skills and MCP servers sync across the mesh, through a host that links neither end",
    Effect.gen(function* () {
      const [a, b, c] = [yield* startBoard(), yield* startBoard(), yield* startBoard()]
      yield* addHost(a.board, b)
      yield* addHost(c.board, b)

      const skill = yield* c.board("agentTools.addSkill", { project_id: null, skill: { content: SKILL } })
      yield* toolsWhen(a.board, (t) => t.skills.some((s) => s.name === "deploy-notes" && s.content === SKILL), "A has C's skill")
      yield* a.board("agentTools.addServer", { project_id: null, server: { name: "docs", config: { type: "http", url: "https://docs.example.com/mcp" } } })
      const onC = yield* toolsWhen(c.board, (t) => t.mcp_servers.some((s) => s.name === "docs"), "C has A's server")
      assert.strictEqual(onC.mcp_servers.find((s) => s.name === "docs")?.config.url, "https://docs.example.com/mcp")

      yield* c.board("agentTools.removeSkill", { project_id: null, id: skill.id })
      yield* toolsWhen(a.board, (t) => !t.skills.some((s) => s.name === "deploy-notes"), "A no longer has the skill")
      yield* toolsWhen(b.board, (t) => !t.skills.some((s) => s.name === "deploy-notes") && t.mcp_servers.some((s) => s.name === "docs"), "B is the same")

      yield* c.board("profiles.create", { profile: { name: "side", tint: "#7c7cf8" } })
      yield* untilStream(
        a
          .board("board.watch", {})
          .pipe(Stream.flatMap((m) => (m.type === "snapshot" || m.type === "profiles_changed" ? Stream.make(m.profiles) : Stream.empty))),
        (profiles) => profiles.some((p) => p.name === "side" && p.tint === "#7c7cf8"),
        "A has C's profile",
      )
    }),
    90_000,
  )

  itLive(
    "two linked hosts go quiet; a restart keeps the other way up; a host linked back can be a profile's assistant host",
    Effect.gen(function* () {
      const [a, b] = [yield* startBoard(), yield* startBoard()]
      yield* addHost(a.board, b)
      yield* hostsWhen(b.board, isConnected(a.id), "B shows A")
      yield* hostsWhen(a.board, isConnected(b.id), "A shows B")

      const burst = yield* a.board("hub.hosts.watch", undefined).pipe(Stream.take(10), Stream.runCount, Effect.timeoutOption("5 seconds"))
      assert.isTrue(Option.isNone(burst), "A's directory kept changing while nothing happened")

      yield* b.process.kill({ killSignal: "SIGKILL" })
      const b2 = yield* startBoard([...HOST_SERVE, "--port", String(b.port)], {}, b.dataDir)
      assert.notStrictEqual(hostEntry(yield* b2.board("hub.hosts.list", undefined), a.id)?.status, "refused")
      assert.strictEqual(hostEntry(yield* hostsWhen(b2.board, isConnected(a.id), "B shows A again"), a.id)?.mode, "reverse")

      const profile = yield* b2.board("profiles.create", { profile: { name: "assist" } })
      yield* b2.board("profiles.update", { id: profile.id, patch: { assistant_host: LinkId.make(a.id) } })
      yield* a.board("hub.hosts.update", { id: LinkId.make(b.id), mesh: false })
      yield* hostsWhen(b2.board, (hs) => !isConnected(a.id)(hs), "A no longer attaches back")
      yield* a.board("hub.hosts.update", { id: LinkId.make(b.id), mesh: true })
      yield* hostsWhen(b2.board, isConnected(a.id), "A attaches back to B")

      yield* b2.board("hub.hosts.remove", { id: LinkId.make(a.id) })
      yield* hostsWhen(b2.board, (hs) => isConnected(a.id)(hs) && hostEntry(hs, a.id)?.mode === "reverse", "A comes back to B")
    }),
    90_000,
  )
})
