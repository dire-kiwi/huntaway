import { Clock, Context, Effect, Layer, Option, Redacted, Result, Schema } from "effect"
import { Mac } from "effect/crypto"
import { Base64Url } from "effect/encoding"
import { AssertedSession, boardScopes, LinkId } from "@huntaway/contracts"
import type { Scope, SessionShape } from "@huntaway/contracts"
import { Identity } from "../platform/Identity.ts"

const encoder = new TextEncoder()
const decoder = new TextDecoder()
const SEALED = /^([A-Za-z0-9_-]{1,4096})\.([A-Za-z0-9_-]{43})$/
const LINK = /^[A-Za-z0-9_-]{1,200}$/
const AssertedJson = Schema.fromJsonString(AssertedSession)
const decodeAsserted = Schema.decodeUnknownOption(AssertedJson)
const encodeAsserted = Schema.encodeEffect(AssertedJson)
const keyOf = (token: Redacted.Redacted) => Mac.key(Mac.hmacSha256, encoder.encode(Redacted.value(token))).pipe(Effect.orDie)

const allowedScopes = (kind: AssertedSession["kind"]): ReadonlySet<Scope> =>
  kind === "link" ? new Set<Scope>([...boardScopes, "link"]) : kind === "device" ? new Set<Scope>(["read", "operate"]) : boardScopes

export const sessionOf = (asserted: AssertedSession, via: LinkId): SessionShape => {
  const allowed = allowedScopes(asserted.kind)
  return {
    kind: asserted.kind,
    scopes: new Set(asserted.scopes.filter((scope) => allowed.has(scope))),
    device_id: asserted.kind === "device" ? asserted.device_id : null,
    via_link: via,
  }
}

export class SessionSeal extends Context.Service<SessionSeal>()("huntaway-server/hosts/SessionSeal", {
  make: Effect.gen(function* () {
    const mac = yield* Mac.Mac
    const own = yield* keyOf((yield* Identity).token)
    return {
      seal: Effect.fn("SessionSeal.seal")(function* (token: Redacted.Redacted, session: AssertedSession) {
        const payload = Base64Url.encode(yield* encodeAsserted(session).pipe(Effect.orDie))
        const tag = yield* mac.sign(yield* keyOf(token), encoder.encode(payload)).pipe(Effect.orDie)
        return `${payload}.${Base64Url.encode(tag)}`
      }),
      open: Effect.fn("SessionSeal.open")(function* (link: string, sealed: string): Effect.fn.Return<Option.Option<SessionShape>> {
        const parts = SEALED.exec(sealed)
        if (!LINK.test(link) || parts === null) return Option.none()
        const [, payload = "", tagText = ""] = parts
        const tag = Base64Url.decode(tagText)
        if (Result.isFailure(tag) || !(yield* mac.verify(own, tag.success, encoder.encode(payload)).pipe(Effect.orElseSucceed(() => false))))
          return Option.none()
        const bytes = Base64Url.decode(payload)
        const asserted = Result.isFailure(bytes) ? Option.none() : decodeAsserted(decoder.decode(bytes.success))
        if (Option.isNone(asserted) || asserted.value.exp <= (yield* Clock.currentTimeMillis)) return Option.none()
        return Option.some(sessionOf(asserted.value, LinkId.make(link)))
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
