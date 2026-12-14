import { Clock, Context, Effect, FileSystem, Layer, Path } from "effect"
import { Proc } from "../platform/Proc.ts"

export const GRACE_MILLIS = 5000

export interface LeftoverProc {
  readonly pid: number
  readonly ppid: number
  readonly pgid: number
  readonly uid: number
  readonly start: string
  readonly argv: ReadonlyArray<string> | null
  readonly cmd: string
  readonly exe: string | null
}

export interface LeftoverScope {
  readonly tmp: ReadonlyArray<string>
  readonly worktrees: ReadonlyArray<string>
  readonly data_dir: string
  readonly tmp_root: string | null
}

export const trimPath = (p: string): string => {
  let s = p.replace(/\/+/g, "/")
  while (s.length > 1 && s.endsWith("/")) s = s.slice(0, -1)
  return s
}

export const within = (p: string, bases: ReadonlyArray<string>): boolean => {
  const a = trimPath(p)
  return bases.some((b) => a === b || a.startsWith(b === "/" ? "/" : `${b}/`))
}

const names = (cmd: string, bases: ReadonlyArray<string>): boolean =>
  bases.some((b) => cmd.startsWith(`${b}/`) || cmd.includes(` ${b}/`) || cmd.includes(`=${b}/`))
const baseName = (p: string): string => p.slice(p.lastIndexOf("/") + 1)
const isAbsolute = (p: string): boolean => p.startsWith("/")

export const serverWords = (p: LeftoverProc): ReadonlyArray<string> | null => {
  const words = p.argv ?? p.cmd.split(" ")
  const i = words.indexOf("serve")
  if (i < 1 || !words.slice(0, i).some((w) => /^(huntaway|issue-agent|main\.[jt]s)$/.test(baseName(w)))) return null
  return words.slice(i + 1).some((w) => w === "--data-dir" || w.startsWith("--data-dir=")) ? words.slice(0, i) : null
}

const givenDataDir = (p: LeftoverProc): string | null => {
  if (p.argv !== null) {
    const i = p.argv.findIndex((w) => w === "--data-dir" || w.startsWith("--data-dir="))
    if (i < 0) return null
    const w = p.argv[i] ?? ""
    return w.startsWith("--data-dir=") ? w.slice("--data-dir=".length) : (p.argv[i + 1] ?? null)
  }
  return / --data-dir[= ](.+?)(?= --?[A-Za-z]|$)/.exec(p.cmd)?.[1] ?? null
}

export const shimOf = (p: LeftoverProc): { readonly exe: string; readonly run: string } | null => {
  if (p.argv !== null) {
    const i = p.argv.findIndex((w) => baseName(w) === "ia-shim")
    const exe = p.argv[i]
    const run = p.argv[i + 1]
    return i >= 0 && i < 2 && exe !== undefined && run !== undefined && run !== "" ? { exe, run } : null
  }
  const m = /^(.*?\/?ia-shim) (.+?) -- /.exec(p.cmd)
  return m?.[1] !== undefined && m[2] !== undefined ? { exe: m[1], run: m[2] } : null
}

const ancestors = (pid: number, byPid: ReadonlyMap<number, LeftoverProc>): Set<number> => {
  const out = new Set<number>()
  for (let p = byPid.get(pid); p !== undefined && !out.has(p.ppid) && p.ppid > 1; p = byPid.get(p.ppid)) out.add(p.ppid)
  return out
}

const TASK_ENV = "HUNTAWAY_TASK_ID"

export const agentMayHaveStarted = (environ: string | null): boolean => {
  if (environ === null) return true
  const vars = environ.split("\0")
  return vars.some((kv) => kv.startsWith(`${TASK_ENV}=`)) || !vars.some((kv) => kv.startsWith("HOME=") || kv.startsWith("PATH="))
}

const escape = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")

export const foldersIn = (procs: ReadonlyArray<LeftoverProc>, roots: ReadonlyArray<string>): Set<string> => {
  const out = new Set<string>()
  for (const p of procs)
    for (const r of roots)
      for (const text of [p.cmd, p.exe ?? ""])
        for (const m of text.matchAll(new RegExp(`${escape(r)}/([0-9a-f]{12})(?=/| |$)`, "g"))) if (m[1] !== undefined) out.add(m[1])
  return out
}

const PS_LINE = /^\s*(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\S{3} \S{3} [ \d]\d \d\d:\d\d:\d\d \d{4})\s(.*)$/

export const parsePs = (stdout: string, uid: number): ReadonlyArray<LeftoverProc> =>
  stdout.split("\n").flatMap((line) => {
    const m = PS_LINE.exec(line)
    return m === null || Number(m[4]) !== uid
      ? []
      : [{ pid: Number(m[1]), ppid: Number(m[2]), pgid: Number(m[3]), uid, start: m[5] ?? "", argv: null, cmd: (m[6] ?? "").trim(), exe: null }]
  })

const signal = (pid: number, sig: "SIGTERM" | "SIGKILL") =>
  Effect.sync(() => {
    try {
      process.kill(pid, sig)
    } catch {
      // already gone or not ours
    }
  })

export class Leftovers extends Context.Service<Leftovers>()("huntaway-server/tasks/Leftovers", {
  make: Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const path = yield* Path.Path
    const proc = yield* Proc
    const linux = process.platform === "linux"
    const me = process.geteuid?.() ?? -1

    const readProc = (pid: number): Effect.Effect<LeftoverProc | null> =>
      Effect.gen(function* () {
        const d = `/proc/${pid}`
        const uid = (yield* fs.stat(d)).uid
        if (uid._tag === "None" || uid.value !== me) return null
        const stat = yield* fs.readFileString(`${d}/stat`)
        const f = stat.slice(stat.lastIndexOf(")") + 2).split(" ")
        const raw = yield* fs.readFile(`${d}/cmdline`)
        if (raw.length === 0) return null
        const argv = new TextDecoder().decode(raw).replace(/\0$/, "").split("\0")
        const exe = yield* fs.readLink(`${d}/exe`).pipe(
          Effect.map((e) => e.replace(/ \(deleted\)$/, "")),
          Effect.orElseSucceed(() => null),
        )
        return { pid, ppid: Number(f[1]), pgid: Number(f[2]), uid: me, start: f[19] ?? "", argv, cmd: argv.join(" "), exe }
      }).pipe(Effect.orElseSucceed(() => null))

    const listProc = Effect.gen(function* () {
      const pids = (yield* fs.readDirectory("/proc"))
        .filter((n) => /^\d+$/.test(n))
        .map(Number)
        .toSorted((x, y) => x - y)
      return (yield* Effect.forEach(pids, readProc, { concurrency: 16 })).filter((p): p is LeftoverProc => p !== null)
    })

    const listPs = Effect.gen(function* () {
      const o = yield* proc
        .run("ps", ["-axww", "-o", "pid=,ppid=,pgid=,uid=,lstart=,command="], { env: { LC_ALL: "C" }, timeout: "20 seconds" })
        .pipe(Effect.orDie)
      if (o.code !== 0) return yield* Effect.die(new Error(`ps: ${o.stderr.trim() || `exit ${o.code}`}`))
      return parsePs(o.stdout, me)
    })

    const listing: Effect.Effect<ReadonlyArray<LeftoverProc>, unknown> = linux ? listProc : listPs
    const list: Effect.Effect<ReadonlyArray<LeftoverProc> | null> = listing.pipe(
      Effect.catchCause((cause) => Effect.as(Effect.logWarning("listing processes", cause), null)),
    )

    const readCwd = (p: LeftoverProc): Effect.Effect<string | null> =>
      linux
        ? fs.readLink(`/proc/${p.pid}/cwd`).pipe(Effect.orElseSucceed(() => null))
        : proc.run("lsof", ["-a", "-p", String(p.pid), "-d", "cwd", "-Fn"], { timeout: "10 seconds" }).pipe(
            Effect.map(
              (o) =>
                o.stdout
                  .split("\n")
                  .find((l) => l.startsWith("n"))
                  ?.slice(1) ?? null,
            ),
            Effect.orElseSucceed(() => null),
          )

    const readEnviron = (p: LeftoverProc): Effect.Effect<string | null> =>
      fs.readFile(`/proc/${p.pid}/environ`).pipe(
        Effect.map((raw) => new TextDecoder().decode(raw)),
        Effect.orElseSucceed(() => null),
      )

    const variants = (p: string) =>
      Effect.gen(function* () {
        const out = [trimPath(p)]
        const real = yield* fs.realPath(p).pipe(Effect.orElseSucceed(() => null))
        if (real !== null && !out.includes(trimPath(real))) out.push(trimPath(real))
        return out
      })
    const allVariants = (ps: ReadonlyArray<string>) => Effect.map(Effect.forEach(ps, variants, { concurrency: 1 }), (vs) => [...new Set(vs.flat())])

    const find = Effect.fn("Leftovers.find")(function* (procs: ReadonlyArray<LeftoverProc>, s: LeftoverScope) {
      const tmp = yield* allVariants(s.tmp)
      const wts = yield* allVariants(s.worktrees)
      const board = yield* variants(s.data_dir)
      const boardRuns = board.map((d) => `${d}/runs`)
      const roots = s.tmp_root === null ? [] : yield* variants(s.tmp_root)
      const byPid = new Map(procs.map((p) => [p.pid, p]))
      const cwds = new Map<number, string | null>()
      const cwd = (p: LeftoverProc) =>
        Effect.gen(function* () {
          const known = cwds.get(p.pid)
          if (known !== undefined) return known
          const c = yield* readCwd(p)
          cwds.set(p.pid, c)
          return c
        })
      const keep = ancestors(process.pid, byPid)
      keep.add(process.pid)
      const candidates = procs.filter((p) => !keep.has(p.pid))

      const servers: Array<LeftoverProc> = []
      const dataDirs: Array<string> = []
      for (const p of candidates) {
        const words = serverWords(p)
        const given = words === null ? null : givenDataDir(p)
        if (words === null || given === null || given === "") continue
        let d: string
        if (isAbsolute(given)) d = trimPath(given)
        else {
          const c = yield* cwd(p)
          if (c === null) continue
          d = path.resolve(c, given)
        }
        const dv = yield* variants(d)
        if (dv.some((v) => board.includes(v))) continue
        let ours = tmp.length > 0 && within(d, tmp)
        if (!ours && wts.length > 0 && !(roots.length > 0 && within(d, roots))) {
          const c = yield* cwd(p)
          const exeIn = (p.exe !== null && within(p.exe, wts)) || words.some((w) => within(c !== null && !isAbsolute(w) ? path.resolve(c, w) : w, wts))
          ours = exeIn || names(words.join(" "), wts) || (c !== null && within(c, wts))
        }
        if (ours) {
          servers.push(p)
          dataDirs.push(...dv)
        }
      }

      const shims: Array<LeftoverProc> = []
      for (const p of candidates) {
        const sh = shimOf(p)
        if (sh === null || within(sh.run, boardRuns)) continue
        const built = wts.length > 0 && (within(sh.exe, wts) || (p.exe !== null && within(p.exe, wts))) && !(roots.length > 0 && within(sh.run, roots))
        if (within(sh.run, dataDirs) || (tmp.length > 0 && within(sh.run, tmp)) || built) shims.push(p)
      }

      const picked = new Set([...servers, ...shims].map((p) => p.pid))
      const agents = new Set<number>()
      for (const p of candidates) if (picked.has(p.ppid) && shims.some((sh) => sh.pid === p.ppid)) agents.add(p.pgid === p.pid ? p.pgid : p.pid)
      const under: Array<LeftoverProc> = []
      for (const p of candidates) {
        if (picked.has(p.pid)) continue
        const up = ancestors(p.pid, byPid)
        if (servers.some((sv) => up.has(sv.pid)) || agents.has(p.pgid) || shims.some((sh) => up.has(sh.pid))) under.push(p)
      }

      if (tmp.length === 0 || !linux) return [...servers, ...under, ...shims]
      const taken = new Set([...picked, ...under.map((p) => p.pid)])
      const others = new Set(candidates.filter((p) => !picked.has(p.pid) && (serverWords(p) !== null || shimOf(p) !== null)).map((p) => p.pid))
      const free = candidates.filter((p) => !taken.has(p.pid) && !others.has(p.pid) && ![...ancestors(p.pid, byPid)].some((a) => others.has(a)))
      const named = free.filter((p) => (p.exe !== null && within(p.exe, tmp)) || names(p.cmd, tmp))
      const environs = yield* Effect.forEach(named, readEnviron, { concurrency: 16 })
      const programs = new Set(named.filter((_, i) => agentMayHaveStarted(environs[i] ?? null)).map((p) => p.pid))
      const fromPrograms = free.filter((p) => programs.has(p.pid) || [...ancestors(p.pid, byPid)].some((a) => programs.has(a)))
      return [...servers, ...under, ...fromPrograms, ...shims]
    })

    const running = (procs: ReadonlyArray<LeftoverProc>) =>
      Effect.gen(function* () {
        if (linux) {
          const now = yield* Effect.forEach(procs, (p) => readProc(p.pid), { concurrency: 16 })
          return procs.filter((p, i) => now[i]?.start === p.start)
        }
        const now = new Map((yield* listPs.pipe(Effect.orElseSucceed((): ReadonlyArray<LeftoverProc> => []))).map((q) => [q.pid, q.start] as const))
        return procs.filter((p) => now.get(p.pid) === p.start)
      })

    const stop = Effect.fn("Leftovers.stop")(function* (procs: ReadonlyArray<LeftoverProc>, graceMillis: number = GRACE_MILLIS) {
      yield* Effect.forEach(procs, (p) => signal(p.pid, "SIGTERM"), { concurrency: 1, discard: true })
      const since = yield* Clock.currentTimeMillis
      let left = procs
      for (;;) {
        left = yield* running(left)
        if (left.length === 0 || (yield* Clock.currentTimeMillis) - since >= graceMillis) break
        yield* Effect.sleep("100 millis")
      }
      if (left.length > 0) yield* Effect.forEach(left, (p) => signal(p.pid, "SIGKILL"), { concurrency: 1, discard: true })
    })

    const stopTask = Effect.fn("Leftovers.stopTask")(function* (scope: LeftoverScope, what: string, procs?: ReadonlyArray<LeftoverProc>) {
      const all = procs ?? (yield* list)
      if (all === null) return []
      const found = yield* find(all, scope)
      if (found.length === 0) return []
      for (const p of found) yield* Effect.logInfo(`${what}: stopping pid ${p.pid}, left running by the task: ${p.cmd.slice(0, 300)}`)
      yield* stop(found)
      return found
    })

    return { list, listPs, variants, find, stop, stopTask }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
