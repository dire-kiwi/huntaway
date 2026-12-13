import { Context, Effect, Layer, Option, Redacted } from "effect"
import { SecureRandom } from "effect/crypto"
import { Invalid, NotFound } from "@huntaway/contracts"
import type { NewSignIn, ProfileId, SignInChange } from "@huntaway/contracts"
import { nowTimestamp } from "../platform/columns.ts"
import { Profiles } from "../profiles/Profiles.ts"
import { SignInRepo } from "./SignInRepo.ts"
import { fillSignIn, originOf } from "./signInFill.ts"
import { Spaces } from "./Spaces.ts"

export type SignInTab = { readonly session?: string | undefined; readonly target_id?: string | undefined; readonly tab_id?: string | undefined }
const trimmed = (s: string | null | undefined): string | null => ((s?.trim() ?? "") === "" ? null : (s?.trim() ?? null))
const site = (url: string) => {
  const origin = originOf(url)
  return origin === null ? Effect.fail(new Invalid({ field: "url", reason: "Give the site's http:// or https:// address." })) : Effect.succeed(origin)
}
const unwrap = <A>(id: string, eff: Effect.Effect<Option.Option<A>>) =>
  Effect.flatMap(eff, Option.match({ onNone: () => Effect.fail(new NotFound({ what: "sign-in", id })), onSome: Effect.succeed }))

export class SignIns extends Context.Service<SignIns>()("huntaway-server/spaces/SignIns", {
  make: Effect.gen(function* () {
    const repo = yield* SignInRepo
    const profiles = yield* Profiles
    const spaces = yield* Spaces
    const random = yield* SecureRandom.SecureRandom
    const found = (id: string) => unwrap(id, repo.get(id))

    return {
      list: (profile?: ProfileId) => repo.list(profile ?? null),
      create: Effect.fn("SignIns.create")(function* (input: NewSignIn) {
        yield* profiles.get(input.profile_id).pipe(Effect.mapError(() => new NotFound({ what: "profile", id: input.profile_id })))
        const origin = yield* site(input.url)
        const username = input.username.trim()
        if (username === "") return yield* new Invalid({ field: "username", reason: "Give the username." })
        if (Redacted.value(input.password) === "") return yield* new Invalid({ field: "password", reason: "Give the password." })
        const id = yield* random.uuidV4()
        yield* repo.insert({
          id,
          profile_id: input.profile_id,
          origin,
          login_url: new URL(input.url.trim()).href,
          username,
          password: input.password,
          label: trimmed(input.label),
          at: yield* nowTimestamp,
        })
        return yield* found(id)
      }),
      update: Effect.fn("SignIns.update")(function* (input: SignInChange) {
        const username = input.username?.trim()
        if (username === "") return yield* new Invalid({ field: "username", reason: "Give the username." })
        if (input.password !== undefined && Redacted.value(input.password) === "")
          return yield* new Invalid({ field: "password", reason: "Give the password." })
        const page = input.url === undefined ? undefined : { origin: yield* site(input.url), login_url: new URL(input.url.trim()).href }
        const set = { page, username, password: input.password, label: input.label === undefined ? undefined : trimmed(input.label), at: yield* nowTimestamp }
        if (!(yield* repo.update(input.id, set))) return yield* new NotFound({ what: "sign-in", id: input.id })
        return yield* found(input.id)
      }),
      remove: Effect.fn("SignIns.remove")(function* (id: string) {
        if (!(yield* repo.remove(id))) return yield* new NotFound({ what: "sign-in", id })
        return yield* Effect.void
      }),
      forSite: (profile: ProfileId, url: string) => Effect.flatMap(site(url), (origin) => repo.forOrigin(profile, origin)),
      signIn: Effect.fn("SignIns.signIn")(function* (
        space: string,
        key: string,
        id: string,
        at: { readonly url?: string | undefined; readonly tab?: SignInTab },
      ) {
        const s = yield* found(id)
        const password = yield* unwrap(id, repo.password(id))
        const url = at.url ?? s.login_url
        if (originOf(url) !== s.origin) return yield* new Invalid({ field: "url", reason: `${url} isn't on ${s.origin}, the sign-in's site.` })
        const done = yield* fillSignIn((tool, args) => spaces.driver(space, key, "tools/call", { name: tool, arguments: args }), {
          url,
          origin: s.origin,
          username: s.username,
          password,
          fresh: `huntaway-sign-in-${(yield* random.uuidV4()).slice(0, 8)}`,
          ...at.tab,
        })
        yield* repo.used(id, yield* nowTimestamp)
        return done
      }),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
