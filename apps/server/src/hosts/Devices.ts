import { Clock, Context, DateTime, Duration, Effect, Layer, Option, Ref, Stream, SubscriptionRef } from "effect"
import { Digest, Mac, SecureRandom } from "effect/crypto"
import { Base64Url } from "effect/encoding"
import { DeviceId, Invalid, NotFound, PIN_DIGITS, PIN_TRIES, PIN_TTL_SECS, Timestamp, Unavailable } from "@huntaway/contracts"
import type { Device, Pairing } from "@huntaway/contracts"
import { nowTimestamp } from "../platform/columns.ts"
import { Identity } from "../platform/Identity.ts"
import { DeviceRepo } from "./DeviceRepo.ts"
import type { StoredDevice } from "./DeviceRepo.ts"

const encoder = new TextEncoder()
const TOUCH_EVERY = Duration.toMillis(Duration.minutes(1))

export interface Mode {
  readonly pin: string
  readonly expires: number
  readonly tries: number
}
type Tried = { readonly _tag: "Off" } | { readonly _tag: "Wrong"; readonly left: number } | { readonly _tag: "Right" }

export const normalPin = (given: string): string => given.replace(/[\s-]/g, "")

const samePin = (a: string, b: string): boolean => {
  const [x, y] = [encoder.encode(a), encoder.encode(b)]
  return x.length === y.length && Mac.timingSafeEqual(x, y)
}

export const tryPin = (mode: Mode | null, given: string, now: number): readonly [Tried, Mode | null] => {
  if (mode === null || mode.expires <= now) return [{ _tag: "Off" }, null]
  if (samePin(normalPin(given), mode.pin)) return [{ _tag: "Right" }, null]
  const left = mode.tries - 1
  return left <= 0
    ? [{ _tag: "Wrong", left: 0 }, null]
    : [
        { _tag: "Wrong", left },
        { ...mode, tries: left },
      ]
}

const shown = ({ token_hash: _hash, ...device }: StoredDevice): Device => device
const pairingOf = (m: Mode): Pairing => ({ pin: m.pin, expires_at: Timestamp.make(DateTime.formatIso(DateTime.makeUnsafe(m.expires))), tries_left: m.tries })

export class Devices extends Context.Service<Devices>()("huntaway-server/hosts/Devices", {
  make: Effect.gen(function* () {
    const repo = yield* DeviceRepo
    const identity = yield* Identity
    const random = yield* SecureRandom.SecureRandom
    const digest = yield* Digest.Digest
    const hashOf = (token: string) => digest.digestHex(Digest.sha256, encoder.encode(token))
    const mode = yield* Ref.make<Mode | null>(null)
    const tokens = yield* SubscriptionRef.make<ReadonlyMap<string, DeviceId>>(new Map((yield* repo.list).map((d) => [d.token_hash, d.id])))
    const touched = yield* Ref.make<ReadonlyMap<DeviceId, number>>(new Map())

    return {
      list: Effect.fn("Devices.list")(function* (current: DeviceId | null) {
        const now = yield* Clock.currentTimeMillis
        const m = yield* Ref.get(mode)
        return { devices: (yield* repo.list).map(shown), pairing: m === null || m.expires <= now ? null : pairingOf(m), current }
      }),
      startPairing: Effect.gen(function* () {
        const now = yield* Clock.currentTimeMillis
        const n = yield* random.intBetween(0, 10 ** PIN_DIGITS, { halfOpen: true })
        const next: Mode = { pin: String(n).padStart(PIN_DIGITS, "0"), expires: now + PIN_TTL_SECS * 1000, tries: PIN_TRIES }
        yield* Ref.set(mode, next)
        yield* Effect.logInfo("pairing mode on")
        return pairingOf(next)
      }).pipe(Effect.withSpan("Devices.startPairing")),
      stopPairing: Ref.set(mode, null),
      pair: Effect.fn("Devices.pair")(function* (pin: string, name: string) {
        const now = yield* Clock.currentTimeMillis
        const tried = yield* Ref.modify(mode, (m) => tryPin(m, pin, now))
        if (tried._tag === "Off")
          return yield* new Unavailable({
            what: "pairing",
            reason: "the board isn't pairing: start pairing in Settings → Network access, then type the PIN it shows",
          })
        if (tried._tag === "Wrong") {
          yield* Effect.logWarning(`a wrong pairing PIN (${tried.left} tries left)`)
          return yield* tried.left === 0
            ? new Unavailable({ what: "pairing", reason: "too many wrong PINs: pairing has ended. Start it again on the board for a new PIN" })
            : new Invalid({ field: "pin", reason: `that isn't the PIN the board shows (${tried.left} ${tried.left === 1 ? "try" : "tries"} left)` })
        }
        const token = Base64Url.encode(yield* random.randomBytes(32))
        const device: StoredDevice = {
          id: DeviceId.make(yield* random.uuidV4().pipe(Effect.orDie)),
          name: name.trim().slice(0, 100) || "Phone",
          token_hash: yield* hashOf(token),
          created_at: yield* nowTimestamp,
          last_used_at: null,
        }
        yield* repo.insert(device)
        yield* SubscriptionRef.update(tokens, (all) => new Map(all).set(device.token_hash, device.id))
        yield* Effect.logInfo(`paired a device: ${device.name}`)
        return { token, device: shown(device), host_id: identity.hostId, host_name: identity.hostName }
      }),
      revoke: Effect.fn("Devices.revoke")(function* (id: DeviceId) {
        if (!(yield* repo.delete(id))) return yield* new NotFound({ what: "device", id })
        yield* SubscriptionRef.update(tokens, (all) => new Map([...all].filter(([, d]) => d !== id)))
        return yield* Effect.logInfo(`unpaired device ${id}`)
      }),
      byToken: Effect.fnUntraced(function* (token: string) {
        const all = yield* SubscriptionRef.get(tokens)
        const id = all.size === 0 ? undefined : all.get(yield* hashOf(token))
        if (id === undefined) return Option.none<DeviceId>()
        const now = yield* Clock.currentTimeMillis
        const due = yield* Ref.modify(touched, (seen): readonly [boolean, ReadonlyMap<DeviceId, number>] => {
          const last = seen.get(id)
          return last !== undefined && now - last < TOUCH_EVERY ? [false, seen] : [true, new Map(seen).set(id, now)]
        })
        if (due) yield* repo.touch(id, yield* nowTimestamp)
        return Option.some(id)
      }),
      revoked: (id: DeviceId): Effect.Effect<void> =>
        SubscriptionRef.changes(tokens).pipe(
          Stream.filter((all) => ![...all.values()].includes(id)),
          Stream.runHead,
          Effect.asVoid,
        ),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
