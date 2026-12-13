import { Context, Effect, FileSystem, Layer, Option, Redacted } from "effect"
import { Mac, SecureRandom } from "effect/crypto"
import { Hex } from "effect/encoding"
import type { RunId } from "@huntaway/contracts"
import { HostId as HostIdSchema } from "@huntaway/contracts"
import { DataDir } from "./DataDir.ts"
import { ServerConfig } from "./ServerConfig.ts"
import { StartupError } from "./StartupError.ts"

export const newToken = Effect.flatMap(SecureRandom.SecureRandom, (random) => Effect.map(random.randomBytes(32), Hex.encode))
const fail = (what: string) => (e: { readonly message: string }) => new StartupError({ reason: `can't read or make ${what}: ${e.message}` })

export class Identity extends Context.Service<Identity>()("huntaway-server/platform/Identity", {
  make: Effect.gen(function* () {
    const config = yield* ServerConfig
    const dataDir = yield* DataDir
    const fs = yield* FileSystem.FileSystem
    const mac = yield* Mac.Mac
    const loadOrMake = Effect.fnUntraced(function* (name: string) {
      const file = dataDir.file(name)
      const existing = yield* fs.readFileString(file).pipe(
        Effect.map((t) => t.trim()),
        Effect.option,
      )
      if (Option.isSome(existing) && existing.value !== "") return existing.value
      const value = yield* newToken
      yield* fs.writeFileString(file, `${value}\n`, { mode: 0o600 })
      yield* fs.chmod(file, 0o600)
      return value
    })
    const hostId = yield* loadOrMake("host_id").pipe(Effect.mapError(fail("host_id")))
    const hubToken = yield* loadOrMake("hub_token").pipe(Effect.mapError(fail("hub_token")))
    const token = config.token === null ? yield* loadOrMake("auth_token").pipe(Effect.mapError(fail("auth_token"))) : Redacted.value(config.token)
    const hostName =
      config.name ??
      (yield* fs.readFileString("/proc/sys/kernel/hostname").pipe(
        Effect.map((t) => t.trim()),
        Effect.orElseSucceed(() => ""),
      )) ??
      "host"
    const encoder = new TextEncoder()
    const runKey = yield* Mac.key(Mac.hmacSha256, encoder.encode(token)).pipe(Effect.orDie)
    const runSecret = (run: RunId) => mac.sign(runKey, encoder.encode(`mcp:${run}`)).pipe(Effect.map(Hex.encode), Effect.orDie)
    return {
      hostId: HostIdSchema.make(hostId),
      hostName: hostName === "" ? "host" : hostName,
      token: Redacted.make(token),
      tokenGiven: config.token !== null,
      hubToken: Redacted.make(hubToken),
      runSecret,
      isRunSecret: (run: RunId, given: string) => Effect.map(runSecret(run), (secret) => Mac.timingSafeEqual(encoder.encode(secret), encoder.encode(given))),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
