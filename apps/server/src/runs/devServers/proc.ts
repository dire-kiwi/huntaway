import type { TaskServer, Timestamp } from "@huntaway/contracts"
import { serverWords, shimOf } from "../../tasks/Leftovers.ts"
import type { LeftoverProc } from "../../tasks/Leftovers.ts"

export const TASK_ENV = "HUNTAWAY_TASK_ID"

export interface Listening {
  readonly inode: string
  readonly address: string
  readonly port: number
}

const chunks = (s: string, n: number): ReadonlyArray<string> => {
  const out: Array<string> = []
  for (let i = 0; i + n <= s.length; i += n) out.push(s.slice(i, i + n))
  return out
}

export const address = (hex: string): string => {
  if (hex.length === 8) {
    const b = chunks(hex, 2).map((x) => parseInt(x, 16))
    return `${b[3]}.${b[2]}.${b[1]}.${b[0]}`
  }
  const words = chunks(hex.toLowerCase(), 8).map((w) => chunks(w, 2).toReversed().join(""))
  const text = chunks(words.join(""), 4)
    .map((g) => g.replace(/^0+(?=.)/, ""))
    .join(":")
  if (text === "0:0:0:0:0:0:0:0") return "::"
  if (text === "0:0:0:0:0:0:0:1") return "::1"
  const v4 = /^0:0:0:0:0:ffff:([0-9a-f]+):([0-9a-f]+)$/.exec(text)
  if (v4 !== null) {
    const hi = parseInt(v4[1] ?? "0", 16)
    const lo = parseInt(v4[2] ?? "0", 16)
    return `${hi >> 8}.${hi & 255}.${lo >> 8}.${lo & 255}`
  }
  return text
}

export const parseTcp = (text: string): ReadonlyArray<Listening> => {
  const out: Array<Listening> = []
  for (const line of text.split("\n").slice(1)) {
    const f = line.trim().split(/\s+/)
    if (f.length < 10 || f[3] !== "0A") continue
    const [addr, port] = (f[1] ?? "").split(":")
    const inode = f[9]
    if (!addr || !port || inode === undefined) continue
    out.push({ inode, address: address(addr), port: parseInt(port, 16) })
  }
  return out
}

export const taskOf = (environ: string): string | null => {
  const prefix = `${TASK_ENV}=`
  for (const kv of environ.split("\0")) if (kv.startsWith(prefix)) return kv.slice(prefix.length) || null
  return null
}

export const parseStat = (text: string): { readonly ppid: number; readonly pgid: number; readonly sid: number } | null => {
  const f = text.slice(text.lastIndexOf(")") + 2).split(" ")
  const [ppid, pgid, sid] = [Number(f[1]), Number(f[2]), Number(f[3])]
  return Number.isInteger(ppid) && Number.isInteger(pgid) && Number.isInteger(sid) ? { ppid, pgid, sid } : null
}

export interface SessionProc {
  readonly pid: number
  readonly ppid: number
  readonly sid: number
  readonly sockets: ReadonlyArray<string>
}

export const shellsServe = (procs: ReadonlyArray<SessionProc>, listening: ReadonlySet<string>, agent: number): boolean => {
  const shells = new Set(procs.filter((p) => p.ppid === agent && p.sid === p.pid).map((p) => p.pid))
  if (shells.size === 0) return false
  const serving = new Set(procs.filter((p) => shells.has(p.sid) && p.sockets.some((i) => listening.has(i))).map((p) => p.sid))
  return serving.size === shells.size
}

export const commandLine = (cmdline: string): string => {
  const c = cmdline.split("\0").filter(Boolean).join(" ")
  return c.length > 200 ? `${c.slice(0, 199)}…` : c
}

export const socketInode = (link: string): string | null => /^socket:\[(\d+)\]$/.exec(link)?.[1] ?? null

export const sharedSince = (s: TaskServer, forwarded: Timestamp | undefined): TaskServer => {
  const plain = { port: s.port, address: s.address, pid: s.pid, pgid: s.pgid, command: s.command, since: s.since, detached: s.detached }
  return forwarded === undefined ? plain : { ...plain, forwarded }
}

export const onLocalhost = (host: string): boolean => ["127.0.0.1", "::1", "0.0.0.0", "::"].includes(host)

const same = (a: TaskServer, b: TaskServer | undefined) =>
  b !== undefined &&
  a.port === b.port &&
  a.address === b.address &&
  a.pid === b.pid &&
  a.pgid === b.pgid &&
  a.command === b.command &&
  a.since === b.since &&
  a.detached === b.detached &&
  a.forwarded === b.forwarded

export const shown = (before: ReadonlyArray<TaskServer>, found: ReadonlyArray<TaskServer>): ReadonlyArray<TaskServer> | null => {
  const list = found
    .map((f) => {
      const old = before.find((b) => b.port === f.port && b.pid === f.pid)
      const forwarded = before.find((b) => b.port === f.port)?.forwarded
      return sharedSince(
        old === undefined ? f : { port: f.port, address: f.address, pid: f.pid, pgid: f.pgid, command: f.command, since: old.since, detached: f.detached },
        forwarded,
      )
    })
    .filter((f, _, all) => f === (all.find((g) => g.port === f.port && onLocalhost(g.address)) ?? all.find((g) => g.port === f.port)))
    .toSorted((a, b) => a.port - b.port)
  return list.length === before.length && list.every((s, i) => same(s, before[i])) ? null : list
}

export const leftRunning = (
  procs: ReadonlyArray<LeftoverProc>,
  taskOfPid: ReadonlyMap<number, string | null>,
  task: string,
  self: number,
  own: ReadonlySet<number>,
): ReadonlyArray<LeftoverProc> => {
  const byPid = new Map(procs.map((p) => [p.pid, p] as const))
  const mine = new Set<number>()
  for (let p = self, i = 0; p > 1 && i < 64; i++) {
    mine.add(p)
    p = byPid.get(p)?.ppid ?? 0
  }
  const guarded = new Set(procs.filter((p) => serverWords(p) !== null || shimOf(p) !== null).map((p) => p.pid))
  guarded.add(self)
  const under = (p: LeftoverProc) => {
    for (let q: LeftoverProc | undefined = p, i = 0; q !== undefined && q.pid > 1 && i < 64; q = byPid.get(q.ppid), i++) if (guarded.has(q.pid)) return true
    return false
  }
  return procs.filter((p) => taskOfPid.get(p.pid) === task && !mine.has(p.pid) && !own.has(p.pid) && !under(p))
}
