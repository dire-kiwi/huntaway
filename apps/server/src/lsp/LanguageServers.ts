import { Clock, Context, Effect, FileSystem, Layer, Path, Queue, Ref, Schema, Stream } from "effect"
import type { Cause } from "effect"
import { SecureRandom } from "effect/crypto"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import { Socket } from "effect/socket"
import { LSP_PING, Unavailable } from "@huntaway/contracts"
import type { LanguageServerTicket } from "@huntaway/contracts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { frame, UNFRAMED, unframe } from "./framing.ts"
import { rooted } from "./initialize.ts"
import type { Roots } from "./initialize.ts"
import { majorOf, serverFor } from "./servers.ts"
import type { Candidate, ServerSpec } from "./servers.ts"

export const TICKET_MS = 60_000
export const WATCH_EVERY = "30 seconds"
export const SILENT_AFTER_MS = 120_000

export class LspTicketInvalid extends Schema.TaggedError<LspTicketInvalid, { readonly brand: unique symbol }>()("LspTicketInvalid", {}) {}

export interface LspDirs {
  readonly repo: string
  readonly work: string
}

interface Ticket {
  readonly command: string
  readonly args: ReadonlyArray<string>
  readonly cwd: string
  readonly name: string
  readonly expires: number
  readonly roots: Roots
}

type End = "exited" | "closed" | "silent"
const none = (reason: string) => new Unavailable({ what: "language server", reason })

export class LanguageServers extends Context.Service<LanguageServers>()("huntaway-server/lsp/LanguageServers", {
  make: Effect.gen(function* () {
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const proc = yield* Proc
    const fs = yield* FileSystem.FileSystem
    const path = yield* Path.Path
    const config = yield* ServerConfig
    const random = yield* SecureRandom.SecureRandom
    const tickets = yield* Ref.make<ReadonlyMap<string, Ticket>>(new Map())

    const isFile = (at: string) => fs.exists(at).pipe(Effect.orElseSucceed(() => false))

    const locate = Effect.fnUntraced(function* (c: Candidate, repo: string) {
      const bin = path.join(repo, "node_modules", ".bin", c.command)
      if (c.typescript7 === true) {
        const pkg = yield* fs.readFileString(path.join(repo, "node_modules", "typescript", "package.json")).pipe(Effect.orElseSucceed(() => ""))
        return (majorOf(pkg) ?? 0) >= 7 && (yield* isFile(bin)) ? bin : null
      }
      if (c.local === true && (yield* isFile(bin))) return bin
      const found = yield* proc
        .run("sh", ["-c", 'command -v -- "$1"', "sh", c.command], { env: config.agentEnv, timeout: "10 seconds" })
        .pipe(Effect.orElseSucceed(() => ({ code: 1, stdout: "", stderr: "" })))
      const at = found.stdout.trim().split("\n")[0] ?? ""
      return found.code === 0 && at.startsWith("/") ? at : null
    })

    const find = Effect.fnUntraced(function* (spec: ServerSpec, repo: string) {
      for (const c of spec.candidates) {
        const at = yield* locate(c, repo)
        if (at !== null) return { command: at, args: c.args }
      }
      return null
    })

    const uriOf = (dir: string) =>
      path.toFileUrl(dir).pipe(
        Effect.map((u) => u.href),
        Effect.orElseSucceed(() => `file://${dir}`),
      )

    const open = Effect.fn("LanguageServers.open")(function* (language: string, dirs: LspDirs) {
      const spec = serverFor(language)
      if (spec === null) return yield* none(`The board knows no language server for ${language}`)
      const found = yield* find(spec, dirs.repo)
      if (found === null) return yield* none(`This host has no language server for ${spec.name}: install ${spec.install}`)
      const ticket = Array.from(yield* random.randomBytes(24), (b) => b.toString(16).padStart(2, "0")).join("")
      const now = yield* Clock.currentTimeMillis
      const repoUri = yield* uriOf(dirs.repo)
      const workUri = yield* uriOf(dirs.work)
      const entry: Ticket = {
        ...found,
        cwd: dirs.repo,
        name: spec.name,
        expires: now + TICKET_MS,
        roots: { repo: dirs.repo, repoUri, workUri, options: spec.options?.(dirs) ?? null },
      }
      yield* Ref.update(tickets, (m) => new Map([...[...m].filter(([, t]) => t.expires > now), [ticket, entry]]))
      return { ticket, id: spec.id, name: spec.name, languages: spec.languages, repo_uri: repoUri, work_uri: workUri } satisfies LanguageServerTicket
    })

    const redeem = Effect.fnUntraced(function* (ticket: string) {
      const now = yield* Clock.currentTimeMillis
      const found = yield* Ref.modify(tickets, (m) => {
        const next = new Map(m)
        next.delete(ticket)
        return [m.get(ticket), next] as const
      })
      return found === undefined || found.expires <= now ? yield* new LspTicketInvalid() : found
    })

    const serve = <E>(ticket: string, upgrade: Effect.Effect<Socket.Socket, E>) =>
      Effect.gen(function* () {
        const t = yield* redeem(ticket)
        const sock = yield* upgrade
        const reader = yield* sock.reader.pipe(Effect.orDie)
        const writer = yield* sock.writer
        const close = (code: number, why: string) => writer.write(new Socket.CloseEvent(code, Array.from(why).slice(0, 120).join(""))).pipe(Effect.ignore)
        const session = Effect.gen(function* () {
          const writes = yield* Queue.unbounded<Uint8Array, Cause.Done>()
          const handle = yield* spawner.spawn(
            ChildProcess.make(t.command, t.args, {
              cwd: t.cwd,
              env: config.agentEnv,
              extendEnv: true,
              detached: false,
              stdin: { stream: Stream.fromQueue(writes), endOnDone: true },
              stdout: "pipe",
              stderr: "pipe",
            }),
          )
          const said = yield* Ref.make("")
          yield* handle.stderr.pipe(
            Stream.decodeText(),
            Stream.runForEach((chunk) => Ref.update(said, (all) => (all + chunk).slice(-2000))),
            Effect.ignore,
            Effect.forkScoped,
          )
          const output = handle.stdout.pipe(
            Stream.mapAccum(() => UNFRAMED, unframe),
            Stream.runForEach((message) => writer.write(message)),
            Effect.as<End>("exited"),
            Effect.catchTag("SocketError", () => Effect.succeed<End>("closed")),
            Effect.orElseSucceed((): End => "exited"),
          )
          const heard = yield* Ref.make(yield* Clock.currentTimeMillis)
          const take = (data: Uint8Array | string) =>
            Effect.gen(function* () {
              yield* Ref.set(heard, yield* Clock.currentTimeMillis)
              const text = typeof data === "string" ? data : new TextDecoder().decode(data)
              if (text !== LSP_PING) yield* Queue.offer(writes, frame(rooted(text, t.roots)))
            })
          const input = reader.pull.pipe(
            Effect.flatMap((frames) => Effect.forEach(frames, take, { concurrency: 1, discard: true })),
            Effect.forever,
            Effect.orElseSucceed((): End => "closed"),
          )
          const watch = Effect.sleep(WATCH_EVERY).pipe(
            Effect.andThen(Effect.map(Effect.all([Clock.currentTimeMillis, Ref.get(heard)], { concurrency: 1 }), ([n, h]) => n - h <= SILENT_AFTER_MS)),
            Effect.repeat({ while: (alive) => alive }),
            Effect.as<End>("silent"),
          )
          const end = yield* Effect.raceAllFirst([output, input, watch])
          yield* Queue.end(writes)
          if (end === "silent") yield* close(1001, "The board stopped answering")
          else if (end === "exited") {
            const last = (yield* Ref.get(said)).trim().split("\n").at(-1) ?? ""
            yield* close(1011, last === "" ? `${t.name} stopped` : `${t.name} stopped: ${last}`)
          }
        })
        return yield* Effect.scoped(session).pipe(
          Effect.catch((e) =>
            Effect.andThen(Effect.logWarning(`language server ${t.name}: ${e.message}`), close(1011, `${t.name} couldn't start: ${e.message}`)),
          ),
          Effect.catchCause((cause) => Effect.andThen(Effect.logError(`language server ${t.name}`, cause), close(1011, "the language server failed"))),
        )
      }).pipe(Effect.withSpan("LanguageServers.serve"), Effect.annotateLogs({ module: "lsp" }))

    return { open, serve }
  }),
}) {
  static readonly layer = Layer.effect(LanguageServers, LanguageServers.make)
}
