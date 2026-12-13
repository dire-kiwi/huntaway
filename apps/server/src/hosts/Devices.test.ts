import { assert, describe, it } from "@effect/vitest"
import { Effect, Exit, Fiber, Layer, Option } from "effect"
import { TestClock } from "effect/testing"
import { PIN_DIGITS, PIN_TRIES, PIN_TTL_SECS } from "@huntaway/contracts"
import { TestPlatform } from "@huntaway/testing"
import { DeviceRepo } from "./DeviceRepo.ts"
import { Devices, normalPin, tryPin } from "./Devices.ts"

const eq = (a: unknown, b: unknown) => assert.deepStrictEqual(a, b)
const is = (a: unknown, b: unknown) => assert.strictEqual(a, b)
const TestDevices = Devices.layer.pipe(Layer.provideMerge(DeviceRepo.layer), Layer.provideMerge(TestPlatform()))
const outcome = <A, E extends { readonly _tag: string }>(eff: Effect.Effect<A, E>) =>
  Effect.map(Effect.exit(eff), (exit) => (Exit.isSuccess(exit) ? "ok" : Exit.findErrorOption(exit).pipe((e) => (e._tag === "Some" ? e.value._tag : "defect"))))
const other = (pin: string) => (pin === "000000" ? "111111" : "000000")
const devTest = <A>(name: string, f: () => Generator<Effect.Effect<unknown, object | string | void, Devices | DeviceRepo>, A, never>) =>
  it.effect(name, () => Effect.gen(f).pipe(Effect.provide(TestDevices)))

describe("tryPin", () => {
  const mode = { pin: "123456", expires: 1000, tries: 2 }
  it("takes the PIN with spaces or dashes, and ends the mode", () => {
    is(normalPin(" 123-456 "), "123456")
    eq(tryPin(mode, "123 456", 0), [{ _tag: "Right" }, null])
  })
  it("counts a wrong PIN, and ends the mode with the last try", () => {
    const [first, after] = tryPin(mode, "654321", 0)
    eq(first, { _tag: "Wrong", left: 1 })
    eq(tryPin(after, "654321", 0), [{ _tag: "Wrong", left: 0 }, null])
  })
  it("is off once the PIN has expired, or with none", () => {
    eq(tryPin(mode, "123456", 1000), [{ _tag: "Off" }, null])
    eq(tryPin(null, "123456", 0), [{ _tag: "Off" }, null])
  })
})

describe("Devices", () => {
  devTest("pairs one phone per PIN, keeps its token as a hash only, and knows the token", function* () {
    const devices = yield* Devices
    const pairing = yield* devices.startPairing
    assert.match(pairing.pin, new RegExp(`^\\d{${PIN_DIGITS}}$`))
    const paired = yield* devices.pair(pairing.pin, "  Pixel 8 ")
    const listed = yield* devices.list(null)
    const row = yield* (yield* DeviceRepo).get(paired.device.id)
    eq(
      [pairing.tries_left, paired.device.name, yield* outcome(devices.pair(pairing.pin, "Another")), listed.pairing],
      [PIN_TRIES, "Pixel 8", "Unavailable", null],
    )
    eq(
      listed.devices.map((d) => d.id),
      [paired.device.id],
    )
    eq([yield* devices.byToken(paired.token), (yield* devices.byToken(`${paired.token}x`))._tag], [Option.some(paired.device.id), "None"])
    assert.notInclude(Object.values(row ?? {}).map(String), paired.token)
    assert.match(row?.token_hash ?? "", /^[0-9a-f]{64}$/)
  })
  devTest("ends pairing mode after the wrong PINs it takes, and when its time is up", function* () {
    const devices = yield* Devices
    const { pin } = yield* devices.startPairing
    for (let i = 1; i < PIN_TRIES; i++) is(yield* outcome(devices.pair(other(pin), "x")), "Invalid")
    eq([yield* outcome(devices.pair(other(pin), "x")), yield* outcome(devices.pair(pin, "x"))], ["Unavailable", "Unavailable"])
    const again = yield* devices.startPairing
    yield* TestClock.adjust(`${PIN_TTL_SECS} seconds`)
    eq([yield* outcome(devices.pair(again.pin, "x")), (yield* devices.list(null)).pairing], ["Unavailable", null])
  })
  devTest("a new PIN replaces the one showing; stopping pairing ends it", function* () {
    const devices = yield* Devices
    const [first, second] = [yield* devices.startPairing, yield* devices.startPairing]
    if (first.pin !== second.pin) is(yield* outcome(devices.pair(first.pin, "x")), "Invalid")
    yield* devices.stopPairing
    is(yield* outcome(devices.pair(second.pin, "x")), "Unavailable")
  })
  devTest("unpairing refuses the token from then on and ends `revoked`", function* () {
    const devices = yield* Devices
    const paired = yield* devices.pair((yield* devices.startPairing).pin, "Phone")
    const waiting = yield* Effect.forkChild(devices.revoked(paired.device.id))
    yield* devices.revoke(paired.device.id)
    yield* Fiber.join(waiting)
    eq([(yield* devices.byToken(paired.token))._tag, yield* outcome(devices.revoke(paired.device.id))], ["None", "NotFound"])
    eq((yield* devices.list(null)).devices, [])
  })
})
