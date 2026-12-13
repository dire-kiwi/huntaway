import { Effect, FileSystem, Option, Path, Stream } from "effect"
import type { PlatformError, Scope } from "effect"
import { Digest } from "effect/crypto"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { decodeJson, isRecord } from "../platform/json.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { expandTilde } from "../settings/Folders.ts"
import type { AgentConfigRow } from "./AgentConfigRepo.ts"

const keychainAccount = (user: string) => (/^[a-zA-Z0-9._-]+$/.test(user) ? user : "claude-code-user")
const SERVICE = "Claude Code-credentials"
interface Ran {
  readonly code: number
  readonly stdout: string
}

const text = (stream: Stream.Stream<Uint8Array, PlatformError.PlatformError>) =>
  Effect.map(Stream.runCollect(Stream.decodeText(stream)), (chunks) => [...chunks].join(""))
const hex = (s: string) => Array.from(new TextEncoder().encode(s), (b) => b.toString(16).padStart(2, "0")).join("")
const isLogin = (s: string) => Option.match(decodeJson(s), { onNone: () => false, onSome: isRecord })

export interface ClaudeLogin {
  readonly file: string
  readonly read: Effect.Effect<string | null>
  readonly saveInKeychain: (json: string) => Effect.Effect<void, { readonly reason: string }>
}

export const makeClaudeLogins = Effect.gen(function* () {
  const config = yield* ServerConfig
  const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
  const fs = yield* FileSystem.FileSystem
  const path = yield* Path.Path
  const digest = yield* Digest.Digest
  const mac = config.platform.startsWith("mac-")
  const account = keychainAccount(config.user)

  const security = (args: ReadonlyArray<string>, input = "") => {
    const once: Effect.Effect<Ran, PlatformError.PlatformError, Scope.Scope> = Effect.gen(function* () {
      const handle = yield* spawner.spawn(ChildProcess.make(config.securityBin, args, { stdin: Stream.make(new TextEncoder().encode(input)) }))
      const [stdout, , code] = yield* Effect.all([text(handle.stdout), text(handle.stderr), handle.exitCode], { concurrency: 3 })
      return { code: Number(code), stdout }
    })
    return once.pipe(
      Effect.scoped,
      Effect.mapError((e) => ({ reason: `security: ${e.message}` })),
      Effect.timeoutOrElse({ duration: "30 seconds", orElse: () => Effect.fail({ reason: "security took more than 30 seconds" }) }),
    )
  }

  const services = Effect.fnUntraced(function* (row: Pick<AgentConfigRow, "config_dir">) {
    const given = row.config_dir.trim()
    if (given === "") return [SERVICE]
    const dir = expandTilde(given, config.home)
    const sum = yield* digest.digestHex(Digest.sha256, new TextEncoder().encode(dir.normalize("NFC")))
    const own = `${SERVICE}-${sum.slice(0, 8)}`
    return dir.replace(/\/+$/, "") === path.join(config.home, ".claude") ? [own, SERVICE] : [own]
  })

  const readKeychain = (service: string): Effect.Effect<string | null> =>
    security(["find-generic-password", "-a", account, "-w", "-s", service]).pipe(
      Effect.map((r) => (r.code === 0 && isLogin(r.stdout.trim()) ? r.stdout.trim() : null)),
      Effect.catch((e) => Effect.as(Effect.logWarning(`reading a Claude login from the keychain: ${e.reason}`), null)),
    )

  const of = (row: Pick<AgentConfigRow, "config_dir">): ClaudeLogin => {
    const dir = expandTilde(row.config_dir.trim() === "" ? "~/.claude" : row.config_dir, config.home)
    const file = path.join(dir, ".credentials.json")
    const read = Effect.gen(function* () {
      if (mac) {
        for (const service of yield* services(row)) {
          const found = yield* readKeychain(service)
          if (found !== null) return found
        }
      }
      return yield* fs.readFileString(file).pipe(Effect.orElseSucceed(() => null))
    })
    const saveInKeychain = (json: string) =>
      Effect.flatMap(services(row), (list) =>
        Effect.forEach(
          list,
          (service) => {
            const line = `add-generic-password -U -a "${account}" -s "${service}" -X "${hex(json)}"\n`
            const add = line.length < 4000 ? security(["-i"], line) : security(["add-generic-password", "-U", "-a", account, "-s", service, "-X", hex(json)])
            return add.pipe(
              Effect.andThen(readKeychain(service)),
              Effect.filterOrFail(
                (saved) => saved === json.trim(),
                () => ({ reason: `couldn't save the login in the macOS keychain as "${service}" (is the keychain locked?)` }),
              ),
            )
          },
          { concurrency: 1, discard: true },
        ),
      )
    return { file, read, saveInKeychain }
  }

  return { mac, of }
})
