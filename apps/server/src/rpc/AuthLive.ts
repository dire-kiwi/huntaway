import { Context, Effect, Layer, Option, Redacted } from "effect"
import { Mac } from "effect/crypto"
import { Auth, boardScopes, Forbidden, LINK_HEADER, RequiredScope, Session, SESSION_HEADER, Unauthorized } from "@huntaway/contracts"
import type { DeviceId, SessionShape } from "@huntaway/contracts"
import { Devices } from "../hosts/Devices.ts"
import { SessionSeal } from "../hosts/SessionSeal.ts"
import { Identity } from "../platform/Identity.ts"

const encoder = new TextEncoder()

export const sameSecret = (a: string, b: string): boolean => {
  const x = encoder.encode(a)
  const y = encoder.encode(b)
  return x.length === y.length && Mac.timingSafeEqual(x, y)
}

export const bearer = (authorization: string | undefined): string | null => /^Bearer\s+(\S+)\s*$/i.exec(authorization ?? "")?.[1] ?? null

const boardSession: SessionShape = { kind: "board", scopes: boardScopes, device_id: null, via_link: null }
const hubTokenSession: SessionShape = { kind: "link", scopes: new Set(["link"]), device_id: null, via_link: null }
const deviceScopes = new Set(["read", "operate"] as const)
const deviceSession = (id: DeviceId): SessionShape => ({ kind: "device", scopes: deviceScopes, device_id: id, via_link: null })

export const AuthLive = Layer.effect(
  Auth,
  Effect.gen(function* () {
    const identity = yield* Identity
    const seal = yield* SessionSeal
    const devices = yield* Devices
    const token = Redacted.value(identity.token)
    const hubToken = Redacted.value(identity.hubToken)
    return Auth.of((effect, { headers, rpc }) => {
      const scope = Context.get(rpc.annotations, RequiredScope)
      const withSession = (session: SessionShape) =>
        scope === null || !session.scopes.has(scope) ? Effect.fail(new Forbidden({ scope: scope ?? "none" })) : Effect.provideService(effect, Session, session)
      const link = headers[LINK_HEADER]
      const sealed = headers[SESSION_HEADER]
      if (link !== undefined || sealed !== undefined)
        return Effect.flatMap(seal.open(link ?? "", sealed ?? ""), Option.match({ onNone: () => Effect.fail(new Unauthorized()), onSome: withSession }))
      const given = bearer(headers["authorization"])
      if (given !== null && sameSecret(given, token)) return withSession(boardSession)
      if (given !== null && sameSecret(given, hubToken)) return withSession(hubTokenSession)
      if (given === null) return Effect.fail(new Unauthorized())
      return Effect.flatMap(
        devices.byToken(given),
        Option.match({
          onNone: () => Effect.fail(new Unauthorized()),
          onSome: (id) => Effect.raceFirst(withSession(deviceSession(id)), Effect.andThen(devices.revoked(id), Effect.fail(new Unauthorized()))),
        }),
      )
    })
  }),
)
