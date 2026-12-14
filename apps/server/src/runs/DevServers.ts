import { Clock, Context, DateTime, Effect, FiberSet, FileSystem, Layer, Ref, Schedule, Semaphore } from "effect"
import { SqlClient } from "effect/sql"
import { Conflict, Invalid, NotFound, TaskId, Timestamp } from "@huntaway/contracts"
import type { TaskServer } from "@huntaway/contracts"
import { Db } from "../platform/Db.ts"
import { Events } from "../platform/Events.ts"
import { Leftovers } from "../tasks/Leftovers.ts"
import { TaskRepo } from "../tasks/TaskRepo.ts"
import { TaskNotFound } from "../tasks/Tasks.ts"
import { commandLine, leftRunning, onLocalhost, parseStat, parseTcp, shellsServe, shown, socketInode, taskOf } from "./devServers/proc.ts"
import type { Listening, SessionProc } from "./devServers/proc.ts"
import { RunDir } from "./RunDir.ts"
import { RunRepo } from "./RunRepo.ts"

export const SCAN_EVERY = "4 seconds"
export const AFTER_RUN_MS = 5 * 60_000
export const STOP_GRACE = "5 seconds"
export const RESCAN_AFTER_STOP = "500 millis"
export const SUPPORTED = process.platform === "linux"

type Signal = "SIGTERM" | "SIGKILL"

const procPids = (fs: FileSystem.FileSystem) =>
  fs.readDirectory("/proc").pipe(
    Effect.map((names) => names.filter((n) => /^\d+$/.test(n)).map(Number)),
    Effect.orElseSucceed((): ReadonlyArray<number> => []),
  )

const readProcText = (fs: FileSystem.FileSystem, path: string) => fs.readFileString(path).pipe(Effect.orElseSucceed(() => null))

const readSockets = (fs: FileSystem.FileSystem, pid: number) =>
  Effect.gen(function* () {
    const dir = `/proc/${pid}/fd`
    const out: Array<string> = []
    for (const fd of yield* fs.readDirectory(dir).pipe(Effect.orElseSucceed((): ReadonlyArray<string> => []))) {
      const inode = socketInode(yield* fs.readLink(`${dir}/${fd}`).pipe(Effect.orElseSucceed(() => "")))
      if (inode !== null) out.push(inode)
    }
    return out
  })

const readListening = (fs: FileSystem.FileSystem) =>
  Effect.gen(function* () {
    const all = new Map<string, Listening>()
    for (const file of ["/proc/net/tcp", "/proc/net/tcp6"]) {
      const text = yield* readProcText(fs, file)
      if (text !== null) for (const l of parseTcp(text)) all.set(l.inode, l)
    }
    return all
  })

export const shellsListen = (fs: FileSystem.FileSystem, agent: number): Effect.Effect<boolean> =>
  Effect.gen(function* () {
    if (!SUPPORTED || agent <= 1) return false
    const stats = new Map<number, { readonly ppid: number; readonly sid: number }>()
    for (const pid of yield* procPids(fs)) {
      const text = yield* readProcText(fs, `/proc/${pid}/stat`)
      const st = text === null ? null : parseStat(text)
      if (st !== null) stats.set(pid, st)
    }
    const shells = new Set([...stats].filter(([pid, st]) => st.ppid === agent && st.sid === pid).map(([pid]) => pid))
    if (shells.size === 0) return false
    const listening = new Set((yield* readListening(fs)).keys())
    const procs: Array<SessionProc> = []
    for (const [pid, st] of stats) {
      if (shells.has(st.sid)) procs.push({ pid, ppid: st.ppid, sid: st.sid, sockets: yield* readSockets(fs, pid) })
    }
    return shellsServe(procs, listening, agent)
  })

const signal = (target: number, sig: Signal) =>
  Effect.sync(() => {
    try {
      process.kill(target, sig)
    } catch {
      // Gone already, or not ours.
    }
  })

export class DevServers extends Context.Service<DevServers>()("huntaway-server/runs/DevServers", {
  make: Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const sql = yield* SqlClient.SqlClient
    const db = yield* Db
    const events = yield* Events
    const tasks = yield* TaskRepo
    const runs = yield* RunRepo
    const dirs = yield* RunDir
    const leftovers = yield* Leftovers
    const ended = yield* Ref.make<ReadonlyMap<TaskId, number>>(new Map())
    const envCache = yield* Ref.make<ReadonlyMap<number, string | null>>(new Map())
    const scanning = yield* Semaphore.make(1)
    const later = yield* FiberSet.make()

    const readText = (path: string) => readProcText(fs, path)
    const pids = procPids(fs)
    const stat = (pid: number) => Effect.map(readText(`/proc/${pid}/stat`), (text) => (text === null ? null : parseStat(text)))
    const listening = readListening(fs)
    const sockets = (pid: number) => readSockets(fs, pid)

    const processes = Effect.fnUntraced(function* (wanted: ReadonlySet<string>) {
      const all = yield* pids
      const live = new Set(all)
      const cache = new Map([...(yield* Ref.get(envCache))].filter(([pid]) => live.has(pid)))
      const byTask = new Map<string, Array<number>>()
      for (const pid of all) {
        let task = cache.get(pid)
        if (task === undefined) {
          const environ = yield* readText(`/proc/${pid}/environ`)
          task = environ === null ? null : taskOf(environ)
          cache.set(pid, task)
        }
        if (task !== null && wanted.has(task)) byTask.set(task, [...(byTask.get(task) ?? []), pid])
      }
      yield* Ref.set(envCache, cache)
      return byTask
    })

    const runPids = Effect.fnUntraced(function* (task: TaskId) {
      const out: Array<number> = []
      for (const run of yield* runs.active) {
        if (run.task_id !== task) continue
        const p = yield* dirs.pids(run.id)
        for (const pid of [p.agent, p.shim]) if (pid !== null && pid > 1) out.push(pid)
        if (p.agent === null || p.agent <= 1 || !(yield* dirs.isAcp(run.id))) continue
        for (const pid of yield* pids) if ((yield* stat(pid))?.ppid === p.agent) out.push(pid)
      }
      return out
    })

    const descends = Effect.fnUntraced(function* (pid: number, ancestor: number) {
      for (let p = pid, i = 0; p > 1 && i < 64; i++) {
        if (p === ancestor) return true
        const s = yield* stat(p)
        if (s === null) return false
        p = s.ppid
      }
      return false
    })

    const tree = Effect.fnUntraced(function* (pid: number) {
      const parent = new Map<number, number>()
      for (const p of yield* pids) parent.set(p, (yield* stat(p))?.ppid ?? 0)
      const out = [pid]
      for (let i = 0; i < out.length; i++) for (const [p, pp] of parent) if (pp === out[i] && !out.includes(p)) out.push(p)
      return out
    })

    const wanted = Effect.gen(function* () {
      const ids = new Set<TaskId>((yield* runs.active).map((r) => r.task_id))
      const cutoff = (yield* Clock.currentTimeMillis) - AFTER_RUN_MS
      const recent = new Map([...(yield* Ref.get(ended))].filter(([, at]) => at >= cutoff))
      yield* Ref.set(ended, recent)
      for (const id of recent.keys()) ids.add(id)
      const listed = yield* sql<{ readonly id: string }>`SELECT id FROM tasks WHERE servers IS NOT NULL AND servers != '[]'`.pipe(Effect.orDie)
      for (const r of listed) ids.add(TaskId.make(r.id))
      return ids
    })

    const show = (task: TaskId, found: ReadonlyArray<TaskServer>) =>
      db.tx(
        Effect.gen(function* () {
          const before = yield* tasks.get(task)
          if (before === null) return
          const list = shown(before.servers, found)
          if (list === null) return
          yield* tasks.write(task, { servers: list }, Timestamp.make(DateTime.formatIso(yield* DateTime.now)))
          const after = yield* tasks.get(task)
          if (after !== null) yield* events.emit({ type: "task", task: after })
        }),
      )

    const scanOnce = Effect.gen(function* () {
      const ids = yield* wanted
      if (ids.size === 0) return
      const now = yield* listening
      const byTask = now.size > 0 ? yield* processes(ids) : new Map<string, Array<number>>()
      const since = Timestamp.make(DateTime.formatIso(yield* DateTime.now))
      for (const task of ids) {
        const found: Array<TaskServer> = []
        const own = yield* runPids(task)
        const agent = own[0] ?? null
        for (const pid of byTask.get(task) ?? []) {
          if (own.includes(pid) || pid === process.pid) continue
          const held = (yield* sockets(pid)).flatMap((inode) => now.get(inode) ?? [])
          for (const l of held) {
            if (found.some((f) => f.port === l.port && f.pid === pid)) continue
            found.push({
              port: l.port,
              address: held.find((h) => h.port === l.port && onLocalhost(h.address))?.address ?? l.address,
              pid,
              pgid: (yield* stat(pid))?.pgid ?? pid,
              command: commandLine((yield* readText(`/proc/${pid}/cmdline`)) ?? ""),
              since,
              detached: agent === null || !(yield* descends(pid, agent)),
            })
          }
        }
        yield* show(task, found)
      }
    })

    const scan = SUPPORTED ? Semaphore.withPermits(scanning, 1)(scanOnce).pipe(Effect.withSpan("DevServers.scan")) : Effect.void
    const scanLogged = scan.pipe(Effect.catchCause((cause) => Effect.logWarning("looking for tasks' servers", cause)))

    const stopLeftNow = Effect.fnUntraced(function* (task: TaskId, why: string) {
      const all = yield* leftovers.list
      if (all === null) return
      const named = new Map<number, string | null>()
      for (const p of all) {
        const environ = yield* readText(`/proc/${p.pid}/environ`)
        named.set(p.pid, environ === null ? null : taskOf(environ))
      }
      const found = leftRunning(all, named, task, process.pid, new Set(yield* runPids(task)))
      if (found.length === 0) return
      for (const p of found) yield* Effect.logInfo(`task ${task}: ${why}; stopping pid ${p.pid}, which its agent left running: ${p.cmd.slice(0, 300)}`)
      yield* leftovers.stop(found)
      yield* scanLogged
    })

    return {
      notifyRunEnded: Effect.fn("DevServers.notifyRunEnded")(function* (task: TaskId) {
        const at = yield* Clock.currentTimeMillis
        yield* Ref.update(ended, (m) => new Map([...m, [task, at]]))
      }),
      scan,
      stop: Effect.fn("DevServers.stop")(function* (task: TaskId, port: number) {
        if (!Number.isInteger(port) || port <= 0 || port > 65535) return yield* new Invalid({ field: "port", reason: "bad port" })
        const row = yield* tasks.get(task)
        if (row === null) return yield* new TaskNotFound({ id: task })
        const server = row.servers.find((s) => s.port === port)
        if (server === undefined) return yield* new NotFound({ what: "server", id: String(port) })
        const environ = (yield* readText(`/proc/${server.pid}/environ`)) ?? ""
        const holds = yield* sockets(server.pid)
        const now = yield* listening
        if (taskOf(environ) !== task || !holds.some((i) => now.get(i)?.port === port)) {
          yield* scan
          return yield* new Conflict({ reason: "changed_meanwhile", detail: "that server isn't running any more" })
        }
        const own = new Set([...(yield* runPids(task)), process.pid])
        const pgid = (yield* stat(server.pid))?.pgid ?? server.pid
        const groups = new Set<number>([process.pid])
        for (const p of own) groups.add((yield* stat(p))?.pgid ?? p)
        const targets = pgid > 1 && !groups.has(pgid) && !own.has(pgid) ? [-pgid] : (yield* tree(server.pid)).filter((p) => !own.has(p))
        yield* Effect.logInfo(
          `task ${task}: stopping its server on port ${port} (pid ${server.pid}, ${(targets[0] ?? 0) < 0 ? `group ${pgid}` : `pids ${targets.join(" ")}`})`,
        )
        const send = (sig: Signal) => Effect.forEach(targets, (t) => signal(t, sig), { concurrency: 1, discard: true })
        yield* send("SIGTERM")
        yield* FiberSet.run(later, Effect.sleep(RESCAN_AFTER_STOP).pipe(Effect.andThen(scanLogged)))
        yield* FiberSet.run(later, Effect.sleep(STOP_GRACE).pipe(Effect.andThen(send("SIGKILL")), Effect.andThen(scanLogged)))
        return row
      }),
      stopLeft: Effect.fn("DevServers.stopLeft")(function* (task: TaskId, why: string) {
        if (!SUPPORTED) return
        yield* FiberSet.run(
          later,
          stopLeftNow(task, why).pipe(Effect.catchCause((cause) => Effect.logWarning(`task ${task}: stopping what its agents left running`, cause))),
        )
      }),
    }
  }).pipe(Effect.annotateLogs({ module: "servers" })),
}) {
  static readonly layer = Layer.effect(this, this.make)
  static readonly scanner = Layer.effectDiscard(
    Effect.gen(function* () {
      if (!SUPPORTED) return
      const servers = yield* DevServers
      const pass = servers.scan.pipe(Effect.catchCause((cause) => Effect.logWarning("looking for tasks' servers", cause)))
      yield* Effect.forkScoped(pass.pipe(Effect.repeat(Schedule.spaced(SCAN_EVERY)), Effect.annotateLogs({ module: "servers" })))
    }),
  )
}
