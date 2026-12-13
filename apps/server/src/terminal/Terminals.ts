import { Clock, Context, Effect, FileSystem, Layer, Ref, Schedule, Schema } from "effect"
import { SecureRandom } from "effect/crypto"
import { Socket } from "effect/socket"
import type { Task, TaskId, TerminalStatus, TerminalTool } from "@huntaway/contracts"
import { Worktrees } from "../git/Worktrees.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { LaunchFacts } from "../runs/LaunchFacts.ts"
import { HostSettings } from "../settings/HostSettings.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound } from "../tasks/Tasks.ts"
import { TaskTmp } from "../tasks/TaskTmp.ts"
import { READY, relay } from "./attach.ts"
import { Pty } from "./Pty.ts"
import { parseSession, parseSessions, serverArgs, sessionName, socketPath, socketProblem, target, tmuxEnv, TOOL_WRAPPER } from "./tmux.ts"

export const TOOL_LEASE_MS = 90_000
export const REAP_EVERY = "30 seconds"
export const TICKET_MS = 60_000
export class TerminalUnavailable extends Schema.TaggedError<TerminalUnavailable, { readonly brand: unique symbol }>()("TerminalUnavailable", {
  reason: Schema.String,
}) {}
export class ToolNotFound extends Schema.TaggedError<ToolNotFound, { readonly brand: unique symbol }>()("ToolNotFound", { id: Schema.String }) {}
export class TicketInvalid extends Schema.TaggedError<TicketInvalid, { readonly brand: unique symbol }>()("TicketInvalid", {}) {}
export type TerminalSize = { readonly cols: number; readonly rows: number }
type Ticket = { readonly task: TaskId; readonly tool: TerminalTool | null; readonly expires: number }

export class Terminals extends Context.Service<Terminals>()("huntaway-server/terminal/Terminals", {
  make: Effect.gen(function* () {
    const proc = yield* Proc
    const pty = yield* Pty
    const tasks = yield* TaskRepo
    const settings = yield* HostSettings
    const facts = yield* LaunchFacts
    const taskTmp = yield* TaskTmp
    const fs = yield* FileSystem.FileSystem
    const random = yield* SecureRandom.SecureRandom
    const socket = socketPath((yield* DataDir).root)
    const env = tmuxEnv((yield* ServerConfig).agentEnv)
    const leases = yield* Ref.make<ReadonlyMap<string, number>>(new Map())
    const tickets = yield* Ref.make<ReadonlyMap<string, Ticket>>(new Map())

    const tmux = (args: ReadonlyArray<string>) => proc.run("tmux", [...serverArgs(socket), ...args], { env, timeout: "30 seconds" })
    const installed = yield* Effect.cached(
      proc.run("tmux", ["-V"], { env, timeout: "10 seconds" }).pipe(
        Effect.map((o) => o.code === 0),
        Effect.orElseSucceed(() => false),
      ),
    )
    const unavailable = Effect.map(installed, (ok) => socketProblem(socket) ?? (ok ? null : "tmux is not installed on this host"))
    const setLease = (name: string, at: number | null) =>
      Ref.update(leases, (m) => {
        const next = new Map(m)
        if (at === null) next.delete(name)
        else next.set(name, at)
        return next
      })
    const touch = (name: string) => Effect.flatMap(Clock.currentTimeMillis, (now) => setLease(name, now))
    const load = Effect.fnUntraced(function* (id: TaskId) {
      return (yield* tasks.get(id)) ?? (yield* new TaskNotFound({ id }))
    })
    const findTool = Effect.fnUntraced(function* (id: string | null) {
      return id === null || id === "" ? null : ((yield* settings.get).terminal_tools.find((t) => t.id === id) ?? (yield* new ToolNotFound({ id })))
    })
    const exists = Effect.fnUntraced(function* (task: string, tool: string | null) {
      return (yield* unavailable) !== null
        ? false
        : yield* tmux(["has-session", "-t", target(task, tool)]).pipe(
            Effect.map((o) => o.code === 0),
            Effect.orElseSucceed(() => false),
          )
    })
    const sessions = tmux(["list-sessions", "-F", "#{session_name} #{session_attached}"]).pipe(
      Effect.map((o) => (o.code === 0 ? parseSessions(o.stdout) : [])),
      Effect.orElseSucceed(() => []),
    )
    const killSession = (name: string) => Effect.andThen(Effect.ignore(tmux(["kill-session", "-t", `=${name}`])), setLease(name, null))

    const ensure = Effect.fnUntraced(function* (task: Task, tool: TerminalTool | null, size: TerminalSize) {
      const toolId = tool?.id ?? null
      if (yield* exists(task.id, toolId)) return yield* Effect.void
      const work = yield* facts.workEnv(task)
      yield* Effect.ignore(fs.makeDirectory(work.cwd, { recursive: true }))
      const tmp = task.status === "done" ? null : yield* taskTmp.ensure(task)
      const vars = [
        ...Object.entries(work.env).map(([k, v]) => `${k}=${v}`),
        ...(tmp === null ? [] : [`TMPDIR=${tmp}`]),
        ...(tool === null ? [] : [`IA_TOOL_NAME=${tool.name}`, `IA_TOOL_COMMAND=${tool.command}`]),
      ]
      const name = sessionName(task.id, toolId)
      const args = [
        "new-session",
        "-d",
        "-s",
        name,
        "-c",
        work.cwd,
        "-x",
        String(size.cols),
        "-y",
        String(size.rows),
        ...vars.flatMap((v) => ["-e", v]),
        ...(tool === null ? [] : ["--", "/bin/sh", "-c", TOOL_WRAPPER]),
      ]
      if (tool !== null) yield* touch(name)
      const made = yield* tmux(args).pipe(Effect.mapError((e) => new TerminalUnavailable({ reason: e.reason })))
      if (made.code !== 0 && !(yield* exists(task.id, toolId)))
        return yield* new TerminalUnavailable({ reason: `tmux new-session failed: ${made.stderr.trim()}` })
      const t = `${target(task.id, toolId)}:`
      return yield* Effect.ignore(tmux(["set-option", "-t", t, "status", "off", ";", "set-option", "-t", t, "mouse", "on"]))
    })

    return {
      status: Effect.fn("Terminals.status")(function* (id: TaskId, toolId: string | null) {
        const task = yield* load(id)
        const tool = yield* findTool(toolId)
        const reason = yield* unavailable
        if (reason !== null) return { available: false, running: false, cwd: null, reason, tool } satisfies TerminalStatus
        return {
          available: true,
          running: yield* exists(task.id, tool?.id ?? null),
          cwd: (yield* facts.workEnv(task)).cwd,
          reason: null,
          tool,
        } satisfies TerminalStatus
      }),
      open: Effect.fn("Terminals.open")(function* (id: TaskId, toolId: string | null) {
        const task = yield* load(id)
        const tool = yield* findTool(toolId)
        const reason = yield* unavailable
        if (reason !== null) return yield* new TerminalUnavailable({ reason })
        const ticket = Array.from(yield* random.randomBytes(24), (b) => b.toString(16).padStart(2, "0")).join("")
        const now = yield* Clock.currentTimeMillis
        yield* Ref.update(tickets, (m) => new Map([...[...m].filter(([, t]) => t.expires > now), [ticket, { task: task.id, tool, expires: now + TICKET_MS }]]))
        return ticket
      }),
      serve: <E>(ticket: string, size: TerminalSize, upgrade: Effect.Effect<Socket.Socket, E>) =>
        Effect.gen(function* () {
          const now = yield* Clock.currentTimeMillis
          const t = yield* Ref.modify(tickets, (m) => {
            const next = new Map(m)
            next.delete(ticket)
            return [m.get(ticket), next] as const
          })
          if (t === undefined || t.expires <= now) return yield* new TicketInvalid()
          const task = yield* load(t.task)
          const reason = yield* unavailable
          if (reason !== null) return yield* new TerminalUnavailable({ reason })
          const sock = yield* upgrade
          const reader = yield* Effect.orDie(sock.reader)
          const writer = yield* sock.writer
          const close = (code: number, why: string) => Effect.ignore(writer.write(new Socket.CloseEvent(code, Array.from(why).slice(0, 120).join(""))))
          const toolId = t.tool?.id ?? null
          return yield* Effect.scoped(
            Effect.gen(function* () {
              yield* ensure(task, t.tool, size)
              const tg = target(task.id, toolId)
              const args = [
                ...serverArgs(socket),
                "set-option",
                "-q",
                "-s",
                "set-clipboard",
                "external",
                ";",
                "set-option",
                "-t",
                `${tg}:`,
                "detach-on-destroy",
                "on",
                ";",
                "attach-session",
                "-t",
                tg,
              ]
              const term = yield* pty.spawn("tmux", args, { env, cols: size.cols, rows: size.rows })
              yield* writer.write(READY)
              const end = yield* relay(term, reader, writer, toolId === null ? Effect.void : touch(sessionName(task.id, toolId)))
              if (end === "ended") yield* Effect.andThen(term.exited, close(1000, "Session ended"))
              else if (end === "silent") yield* close(1001, "The board stopped answering")
            }),
          ).pipe(
            Effect.catchTag("SocketError", () => Effect.void),
            Effect.catch((e) => Effect.andThen(Effect.logWarning(`terminal (task ${task.id}): ${e.reason}`), close(1011, e.reason))),
            Effect.catchCause((cause) => Effect.andThen(Effect.logError(`terminal (task ${task.id})`, cause), close(1011, "the terminal failed"))),
          )
        }).pipe(Effect.withSpan("Terminals.serve"), Effect.annotateLogs({ module: "terminal" })),
      kill: Effect.fn("Terminals.kill")(function* (id: TaskId, tool: string | null) {
        yield* load(id)
        const t = tool === "" ? null : tool
        if (yield* exists(id, t)) yield* Effect.ignore(tmux(["kill-session", "-t", target(id, t)]))
        if (t !== null) yield* setLease(sessionName(id, t), null)
      }),
      killAll: Effect.fn("Terminals.killAll")(function* (id: TaskId) {
        if ((yield* unavailable) !== null) return
        for (const s of yield* sessions) if (parseSession(s.name)?.task === id) yield* killSession(s.name)
      }),
      keepalive: Effect.fn("Terminals.keepalive")(function* (id: TaskId, tool: string) {
        yield* load(id)
        yield* touch(sessionName(id, tool))
      }),
      reap: Effect.gen(function* () {
        if ((yield* unavailable) !== null) return
        const now = yield* Clock.currentTimeMillis
        const live = yield* sessions
        const names = new Set(live.map((s) => s.name))
        yield* Ref.update(leases, (m) => new Map([...m].filter(([name]) => names.has(name))))
        for (const s of live) {
          const of = parseSession(s.name)
          if (of === null) continue
          if ((yield* tasks.get(of.task)) === null) {
            yield* Effect.logInfo(`ending ${s.name}: its task is gone`)
            yield* killSession(s.name)
            continue
          }
          if (of.tool === null) continue
          const lease = (yield* Ref.get(leases)).get(s.name)
          if (lease === undefined || s.attached > 0) yield* setLease(s.name, now)
          else if (now - lease > TOOL_LEASE_MS) {
            yield* Effect.logInfo(`ending ${s.name}: no board has it open`)
            yield* killSession(s.name)
          }
        }
      }).pipe(Effect.withSpan("Terminals.reap"), Effect.annotateLogs({ module: "terminal" })),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
  static readonly registered = Layer.effectDiscard(Effect.flatMap(Worktrees, (w) => Effect.flatMap(Terminals, (t) => w.beforeTeardown(t.killAll))))
  static readonly reaper = Layer.effectDiscard(
    Effect.flatMap(Terminals, (t) =>
      t.reap.pipe(
        Effect.catchCause((cause) => Effect.logWarning("ending tool terminals no board has open", cause)),
        Effect.repeat(Schedule.spaced(REAP_EVERY)),
        Effect.forkScoped,
      ),
    ),
  )
}
