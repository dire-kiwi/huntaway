import { assert, describe } from "@effect/vitest"
import { Effect, Schedule } from "effect"
import { LinkId } from "@huntaway/contracts"
import { ensureShim, FAKE_CLAUDE } from "@huntaway/testing"
import { addHost, hostEntry, hostsWhen, isConnected, itLive, queryDb, startBoard } from "./helpers.ts"
import type { ServerInfo } from "./helpers.ts"

const assistants = (s: ServerInfo) =>
  queryDb(s.dataDir, (sql) => sql<{ readonly n: number }>`SELECT COUNT(*) AS n FROM tasks WHERE task_type = 'assistant'`).pipe(
    Effect.map((rows) => rows[0]?.n ?? 0),
    Effect.orDie,
  )

const shim = ensureShim()

describe.skipIf(shim === null)("the assistant on a host of its own, whole servers", () => {
  itLive(
    "the hub sends a profile's assistant to its host, and the user's messages with it",
    Effect.gen(function* () {
      const [hub, host] = [yield* startBoard(), yield* startBoard(["--no-discovery", "--claude-bin", FAKE_CLAUDE])]
      const hostId = LinkId.make(host.id)
      yield* addHost(hub.board, host)
      yield* hub.board("hub.hosts.update", { id: hostId, name: "homeserver" })
      yield* hostsWhen(hub.board, isConnected(hostId))
      const personal = yield* hub.board("profiles.create", { profile: { name: "personal" } })
      yield* hub.board("profiles.update", { id: personal.id, patch: { assistant_host: hostId } })

      const none = yield* Effect.flip(hub.board("assistant.get", { profile_id: personal.id }))
      assert.strictEqual(none._tag === "Conflict" ? none.reason : none._tag, "no_profile")
      assert.include(none._tag === "Conflict" ? none.detail : "", "homeserver has no profile named personal")
      const there = yield* host.board("profiles.create", { profile: { name: "personal" } })

      const a = yield* hub.board("assistant.get", { profile_id: personal.id })
      assert.deepStrictEqual([a.host_id, a.task_type, a.profile_id], [hostId, "assistant", there.id])
      assert.strictEqual((yield* host.board("tasks.get", { id: a.id })).id, a.id)
      assert.strictEqual(yield* assistants(hub), 0)

      yield* addHost(host.board, hub)
      yield* host.board("profiles.update", { id: there.id, patch: { assistant_host: LinkId.make(hub.id) } })
      assert.strictEqual((yield* hub.board("assistant.get", { profile_id: personal.id })).id, a.id)
      assert.strictEqual(yield* assistants(hub), 0)

      const sent = yield* hub.board("assistant.send", { profile_id: personal.id, text: "Remind me at 5" })
      assert.deepStrictEqual([sent.id, sent.host_id], [a.id, hostId])
      const replied = yield* host.board("threads.page", { task_id: a.id, before: Number.MAX_SAFE_INTEGER, limit: 50 }).pipe(
        Effect.map((page) => page.items.some((i) => i.type === "assistant_message" && i.text.includes("Remind me at 5"))),
        Effect.repeat({ until: (done) => done, schedule: Schedule.spaced("100 millis"), times: 100 }),
      )
      assert.isTrue(replied)

      const own = yield* hub.board("assistant.get", { profile_id: personal.id, here: true })
      assert.strictEqual(own.host_id, hub.id)
      assert.strictEqual(yield* assistants(hub), 1)

      yield* host.process.kill({ killSignal: "SIGKILL" })
      yield* hostsWhen(hub.board, (hs) => hostEntry(hs, hostId)?.connected === false)
      for (const e of [
        yield* Effect.flip(hub.board("assistant.get", { profile_id: personal.id })),
        yield* Effect.flip(hub.board("assistant.send", { profile_id: personal.id, text: "hello" })),
      ]) {
        assert.strictEqual(e._tag === "Unavailable" ? e.reason : e._tag, "personal's assistant runs on homeserver, which is offline")
      }
      yield* hub.board("profiles.update", { id: personal.id, patch: { assistant_host: null } })
      assert.strictEqual((yield* hub.board("assistant.get", { profile_id: personal.id })).id, own.id)
    }),
  )
})
