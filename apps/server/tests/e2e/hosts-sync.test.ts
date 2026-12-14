import { assert, describe } from "@effect/vitest"
import { Effect, FileSystem, Path, Stream } from "effect"
import { LinkId } from "@huntaway/contracts"
import type { HostSettings } from "@huntaway/contracts"
import { itLive, linkHost, startBoard, untilStream } from "./helpers.ts"
import type { Board } from "./helpers.ts"

const settingsWhen = (board: Board, ready: (s: HostSettings) => boolean, what: string) =>
  untilStream(
    board("board.watch", {}).pipe(Stream.flatMap((m) => (m.type === "snapshot" || m.type === "settings_changed" ? Stream.make(m.settings) : Stream.empty))),
    ready,
    what,
  )

describe("settings sync and discovery, whole servers", () => {
  itLive(
    "a hub and its host that both sync keep a setting the same, whichever changes it",
    Effect.gen(function* () {
      const [hub, host] = [yield* startBoard(), yield* startBoard()]
      assert.include(host.info.capabilities, "settings_sync")
      yield* linkHost(hub.board, host, host.id)

      assert.isTrue((yield* host.board("settingsSync.get", undefined)).enabled)
      yield* host.board("host.updateSettings", { patch: { settings_sync: false } })
      assert.deepStrictEqual((yield* host.board("settingsSync.get", undefined)).entries, [])
      yield* host.board("host.updateSettings", { patch: { settings_sync: true } })

      yield* host.board("host.updateSettings", { patch: { default_model: "sonnet" } })
      yield* settingsWhen(hub.board, (s) => s.default_model === "sonnet", "the hub takes the host's change")
      yield* hub.board("host.updateSettings", { patch: { default_effort: "max" } })
      yield* settingsWhen(host.board, (s) => s.default_effort === "max", "the host takes the hub's change")

      const entry = (yield* host.board("settingsSync.get", undefined)).entries.find((e) => e.name === "global/default_model")
      assert.deepStrictEqual([entry?.value, entry?.changed_by], ["sonnet", host.id])

      yield* host.board("host.updateSettings", { patch: { public_url: "https://host.example.com" } })
      yield* host.board("host.updateSettings", { patch: { default_model: "haiku" } })
      assert.isNull((yield* settingsWhen(hub.board, (s) => s.default_model === "haiku", "the hub takes the next change")).public_url)
    }),
  )

  itLive(
    "a hub finds the hosts its linked hosts link, and copies a config's login to one",
    Effect.gen(function* () {
      const [hub, b, c] = [yield* startBoard(), yield* startBoard(), yield* startBoard()]
      yield* linkHost(hub.board, b, b.id)
      yield* linkHost(b.board, c, c.id)
      yield* hub.board("hub.hosts.update", { id: LinkId.make(b.id), name: "bee" })

      const found = yield* hub.board("hub.hosts.discover", undefined)
      assert.isFalse(found.tailscale)
      assert.deepStrictEqual(
        found.hosts.map((h) => [h.host_id, h.url, h.via, h.through, h.linked]),
        [[c.id, `http://127.0.0.1:${c.port}`, "mesh", "bee", false]],
      )
      assert.strictEqual(found.hosts[0]?.protocol, 1)
      assert.include(found.hosts[0]?.capabilities ?? [], "settings_sync")
      yield* linkHost(hub.board, c, c.id)
      assert.deepStrictEqual((yield* hub.board("hub.hosts.discover", undefined)).hosts, [])

      yield* hub.board("configs.create", { config: { name: "work", config_dir: "/claude/work" } })
      const before = (yield* b.board("configs.list", undefined)).length
      assert.strictEqual((yield* Effect.flip(hub.board("hub.hosts.copyConfig", { from_host: hub.id, to_host: b.id, config: "work" })))._tag, "Invalid")
      assert.strictEqual((yield* b.board("configs.list", undefined)).length, before)
      assert.strictEqual((yield* Effect.flip(hub.board("hub.hosts.copyConfig", { from_host: b.id, to_host: hub.id, config: "work" })))._tag, "NotFound")

      const [fs, path] = [yield* FileSystem.FileSystem, yield* Path.Path]
      const from = yield* fs.makeTempDirectoryScoped()
      const to = path.join(yield* fs.makeTempDirectoryScoped(), "home")
      yield* fs.writeFileString(path.join(from, ".credentials.json"), '{"token":"t"}')
      yield* fs.writeFileString(path.join(from, "settings.json"), "{}")
      yield* hub.board("configs.create", { config: { name: "home", config_dir: from } })
      const copied = yield* hub.board("hub.hosts.copyConfig", { from_host: hub.id, to_host: b.id, config: "home", config_dir: to })
      assert.deepStrictEqual([...(copied.files ?? [])].toSorted(), [".credentials.json", "settings.json"])
      assert.strictEqual((yield* b.board("configs.list", undefined)).find((config) => config.name === "home")?.config_dir, to)
      assert.strictEqual(yield* fs.readFileString(path.join(to, ".credentials.json")), '{"token":"t"}')
      assert.strictEqual((yield* Effect.flip(hub.board("hub.hosts.copyConfig", { from_host: hub.id, to_host: b.id, config: "home" })))._tag, "Invalid")
      yield* hub.board("hub.hosts.copyConfig", { from_host: hub.id, to_host: b.id, config: "home", overwrite: true })
    }),
  )
})
