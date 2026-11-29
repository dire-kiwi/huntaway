import { Clock, Context, Effect, FileSystem, Layer, Path, Queue, Ref, Schema, Stream } from "effect"
import type { Cause, Scope } from "effect"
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

// Language servers for the board's code editors (HE-137, docs/plan/16-learning.md, "Language servers"): a guide's
// editors ask one for what a name is, where it's defined and what's wrong with what was typed. The board runs the
// host's own (`servers.ts`: the project's TypeScript, rust-analyzer, gopls, Pyright, clangd), one process to a socket:
// `open` finds the server for a language and gives a ticket, and the socket `/api/lsp/<ticket>` (`serve`) starts it
// in the repository and relays the protocol's messages, one to a text frame, until either end goes. The process
// lives as long as its socket; the client says `ping` while it's there, and one that falls silent is closed.

/** How long a ticket opens a language server's socket. */
export const TICKET_MS = 60_000
/** How often a socket is looked at, and how long a client may say nothing before its server is stopped. */
export const WATCH_EVERY = "30 seconds"
export const SILENT_AFTER_MS = 120_000

/** A socket's ticket that was never given, was used already, or expired. */
export class LspTicketInvalid extends Schema.TaggedError<LspTicketInvalid, { readonly brand: unique symbol }>()("LspTicketInvalid", {}) {}

/** The folders a language server works in: the repository it reads, and a folder it may write (its caches, a build's output). */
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
  /** What the server is told of where it works, whatever its client says. */
  readonly roots: Roots
}

/** How a session ended: the server exited, the socket closed, the client went silent. */
type End = "exited" | "closed" | "silent"

export interface LanguageServersShape {
  /**
   * A ticket for the socket of the language server for `language` in `dirs` (single use, for a minute). `Unavailable`
   * (`what: "language server"`) when the board knows none for the language or the host has none of them installed.
   */
  readonly open: (language: string, dirs: LspDirs) => Effect.Effect<LanguageServerTicket, Unavailable>
  /**
   * The socket: `ticket` checked, then the request is upgraded (`upgrade`), the server started, and its messages
   * relayed until either ends. A server that can't start or that stops closes the socket with 1011 and the reason.
   */
  readonly serve: <E>(ticket: string, upgrade: Effect.Effect<Socket.Socket, E>) => Effect.Effect<void, LspTicketInvalid | E, Scope.Scope>
}

const none = (reason: string) => new Unavailable({ what: "language server", reason })

export class LanguageServers extends Context.Service<LanguageServers, LanguageServersShape>()("huntaway-server/lsp/LanguageServers") {
  static readonly layer = Layer.effect(
    LanguageServers,
    Effect.gen(function* () {
      const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
      const proc = yield* Proc
      const fs = yield* FileSystem.FileSystem
      const path = yield* Path.Path
      const config = yield* ServerConfig
      const random = yield* SecureRandom.SecureRandom
      const tickets = yield* Ref.make<ReadonlyMap<string, Ticket>>(new Map())

      const isFile = (at: string) => fs.exists(at).pipe(Effect.orElseSucceed(() => false))

      /** Where a candidate's program is: the repository's own, else on the host's PATH; null when it's nowhere. */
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
        const roots: Roots = { repo: dirs.repo, repoUri, workUri, options: spec.options?.(dirs) ?? null }
        const entry: Ticket = { ...found, cwd: dirs.repo, name: spec.name, expires: now + TICKET_MS, roots }
        yield* Ref.update(tickets, (m) => new Map([...[...m].filter(([, t]) => t.expires > now), [ticket, entry]]))
        const given: LanguageServerTicket = { ticket, id: spec.id, name: spec.name, languages: spec.languages, repo_uri: repoUri, work_uri: workUri }
        return given
      })

      /** The ticket's server, once: it's gone after. */
      const redeem = Effect.fnUntraced(function* (ticket: string) {
        const now = yield* Clock.currentTimeMillis
        const found = yield* Ref.modify(tickets, (m) => {
          const t = m.get(ticket)
          const next = new Map(m)
          next.delete(ticket)
          return [t, next] as const
        })
        if (found === undefined || found.expires <= now) return yield* new LspTicketInvalid()
        return found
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
            // What it says of itself goes nowhere but the reason it stopped.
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
            const there = Effect.gen(function* () {
              yield* Effect.sleep(WATCH_EVERY)
              return (yield* Clock.currentTimeMillis) - (yield* Ref.get(heard)) <= SILENT_AFTER_MS
            })
            const watch = there.pipe(Effect.repeat({ while: (alive) => alive }), Effect.as<End>("silent"))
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

      return LanguageServers.of({ open, serve })
    }),
  )
}
