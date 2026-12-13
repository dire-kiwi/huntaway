import { assert, describe } from "@effect/vitest"
import { Effect, Exit } from "effect"
import { Capability } from "@huntaway/contracts"
import { boardClient, itLive, linkHost, relayedClient, startBoard } from "./helpers.ts"

const failedWith = <A, E extends { readonly _tag: string }>(effect: Effect.Effect<A, E>) =>
  Effect.map(Effect.exit(effect), (exit) =>
    Exit.isSuccess(exit) ? "ok" : Exit.findErrorOption(exit).pipe((e) => (e._tag === "Some" ? e.value._tag : "defect")),
  )

describe("paired devices, whole servers (HE-91)", () => {
  itLive(
    "a phone pairs by PIN, reaches the hub and its linked host as a device, and unpairing it cuts it off",
    Effect.gen(function* () {
      const [hub, host] = [yield* startBoard(), yield* startBoard()]
      yield* linkHost(hub.board, host, host.id)

      const stranger = yield* boardClient({ port: hub.port, token: "" })
      const health = yield* stranger("public.health", undefined)
      assert.include(health.capabilities, Capability.devicePairing)
      assert.isString(health.name)
      assert.strictEqual(yield* failedWith(stranger("public.pair", { pin: "000000", name: "Phone" })), "Unavailable")

      const { pin } = yield* hub.board("hub.devices.startPairing", undefined)
      const paired = yield* stranger("public.pair", { pin, name: "Pixel 8" })
      assert.strictEqual(paired.host_id, hub.id)
      const listed = yield* hub.board("hub.devices.list", undefined)
      assert.deepStrictEqual([listed.devices.map((d) => d.name), listed.pairing], [["Pixel 8"], null])

      const phone = yield* boardClient({ port: hub.port, token: paired.token })
      assert.isArray(yield* phone("hub.hosts.list", undefined))
      assert.isArray(yield* phone("profiles.list", undefined))
      assert.strictEqual(yield* failedWith(phone("hub.devices.list", undefined)), "Forbidden")
      assert.strictEqual(yield* failedWith(phone("profiles.create", { profile: { name: "Nope" } })), "Forbidden")
      assert.strictEqual(yield* failedWith(phone("hub.devices.startPairing", undefined)), "Forbidden")

      const { ticket } = yield* phone("hub.hosts.openRelay", { host_id: host.id })
      const relayed = yield* relayedClient(hub.port, paired.token, Effect.succeed(ticket), false)
      assert.strictEqual((yield* relayed("host.info", undefined)).host_id, host.id)
      assert.strictEqual(yield* failedWith(relayed("profiles.create", { profile: { name: "Nope" } })), "Forbidden")

      yield* hub.board("hub.devices.revoke", { id: paired.device.id })
      assert.strictEqual(yield* failedWith(phone("hub.hosts.list", undefined)), "Unauthorized")
      assert.notStrictEqual(yield* failedWith(relayed("host.info", undefined).pipe(Effect.timeout("10 seconds"))), "ok")

      const second = yield* stranger("public.pair", { pin: (yield* hub.board("hub.devices.startPairing", undefined)).pin, name: "Tablet" })
      const tablet = yield* boardClient({ port: hub.port, token: second.token })
      yield* tablet("hub.devices.unpair", undefined)
      assert.strictEqual(yield* failedWith(tablet("hub.hosts.list", undefined)), "Unauthorized")
      assert.strictEqual(yield* failedWith(hub.board("hub.devices.unpair", undefined)), "Invalid")
      assert.deepStrictEqual((yield* hub.board("hub.devices.list", undefined)).devices, [])
    }),
  )
})
