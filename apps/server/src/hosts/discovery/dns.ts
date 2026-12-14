import { Result, Schema } from "effect"
import { HostId } from "@huntaway/contracts"
import type { FoundHost } from "@huntaway/contracts"

export const MDNS_PORT = 5353
export const MDNS_GROUP = "224.0.0.251"
export const SERVICE = "_huntaway._tcp.local"
const [TTL, A, PTR, TXT, SRV, ANY] = [120, 1, 12, 16, 33, 255]

export interface Ad {
  readonly host_id: string
  readonly host_name: string
  readonly port: number
  readonly address?: string | undefined
  readonly version: string
  readonly protocol: number
}
export type Found = Omit<FoundHost, "linked">
export interface InterfaceAddress {
  readonly address: string
  readonly family: string | number
  readonly internal: boolean
}
export type Interfaces = Readonly<Record<string, ReadonlyArray<InterfaceAddress> | undefined>>

const ipv4Num = (ip: string): number | null => {
  const m = /^(\d+)\.(\d+)\.(\d+)\.(\d+)$/.exec(ip)
  if (m === null) return null
  const parts = m.slice(1).map(Number)
  if (parts.some((p) => p > 255)) return null
  const [a = 0, b = 0, c = 0, d = 0] = parts
  return ((a << 24) | (b << 16) | (c << 8) | d) >>> 0
}

const stripV4 = (ip: string) => (ip.startsWith("::ffff:") ? ip.slice(7) : ip)
const inNet = (ip: string, net: string, bits: number): boolean => {
  const [a, n] = [ipv4Num(stripV4(ip)), ipv4Num(net)]
  const mask = (~0 << (32 - bits)) >>> 0
  return a !== null && n !== null && (a & mask) === (n & mask)
}

export const isTailscale = (ip: string) => inNet(ip, "100.64.0.0", 10)
const PRIVATE: ReadonlyArray<readonly [string, number]> = [
  ["127.0.0.0", 8],
  ["10.0.0.0", 8],
  ["172.16.0.0", 12],
  ["192.168.0.0", 16],
  ["169.254.0.0", 16],
]
export const isPrivate = (ip: string): boolean => PRIVATE.some(([net, bits]) => inNet(ip, net, bits)) || isTailscale(ip)

const BRIDGE = /^(docker|br-|veth|virbr|vnet|cni|flannel|podman|lxc|lxd|vmnet|vboxnet)/
export const lanAddresses = (ifaces: Interfaces): Array<string> => {
  const out: Array<string> = []
  for (const [name, list] of Object.entries(ifaces)) {
    if (BRIDGE.test(name)) continue
    for (const i of list ?? [])
      if ((i.family === "IPv4" || i.family === 4) && !i.internal && !isTailscale(i.address) && !out.includes(i.address)) out.push(i.address)
  }
  return out
}

const encoder = new TextEncoder()
const decoder = new TextDecoder()
const concat = (parts: ReadonlyArray<Uint8Array>): Uint8Array => {
  const out = new Uint8Array(parts.reduce((n, p) => n + p.length, 0))
  let at = 0
  for (const p of parts) {
    out.set(p, at)
    at += p.length
  }
  return out
}
const u16 = (n: number) => Uint8Array.of((n >> 8) & 0xff, n & 0xff)
const u32 = (n: number) => Uint8Array.of((n >>> 24) & 0xff, (n >> 16) & 0xff, (n >> 8) & 0xff, n & 0xff)
const counted = (text: string, max: number) => {
  const bytes = encoder.encode(text).subarray(0, max)
  return concat([Uint8Array.of(bytes.length), bytes])
}
const encodeName = (name: string): Uint8Array =>
  concat([
    ...name
      .split(".")
      .filter(Boolean)
      .map((p) => counted(p, 63)),
    Uint8Array.of(0),
  ])

export interface Record_ {
  readonly name: string
  readonly type: number
  readonly ptr?: string
  readonly srv?: { readonly port: number; readonly target: string }
  readonly txt?: Readonly<Record<string, string>>
  readonly a?: string
}
export interface Message {
  readonly id: number
  readonly response: boolean
  readonly questions: ReadonlyArray<readonly [string, number]>
  readonly records: ReadonlyArray<Record_>
}

const byteAt = (msg: Uint8Array, at: number): number => {
  const b = msg[at]
  if (b === undefined) throw new RangeError("runs off the end")
  return b
}
const readU16 = (msg: Uint8Array, at: number) => (byteAt(msg, at) << 8) | byteAt(msg, at + 1)

const readName = (msg: Uint8Array, start: number): readonly [string, number] => {
  const labels: Array<string> = []
  let [at, end] = [start, -1]
  for (let jumps = 0; jumps < 64; jumps++) {
    const len = byteAt(msg, at)
    if (len === 0) return [labels.join("."), end < 0 ? at + 1 : end]
    if ((len & 0xc0) === 0xc0) {
      if (end < 0) end = at + 2
      at = ((len & 0x3f) << 8) | byteAt(msg, at + 1)
    } else {
      labels.push(decoder.decode(msg.subarray(at + 1, at + 1 + len)))
      at += 1 + len
    }
  }
  throw new RangeError("name loops")
}

const rr = (name: string, type: number, data: Uint8Array, flush: boolean) =>
  concat([encodeName(name), u16(type), u16(flush ? 0x8001 : 1), u32(TTL), u16(data.length), data])
const message = (id: number, flags: number, questions: ReadonlyArray<Uint8Array>, answers: ReadonlyArray<Uint8Array>) =>
  concat([u16(id), u16(flags), u16(questions.length), u16(answers.length), u16(0), u16(0), ...questions, ...answers])

export const query = (id = 0): Uint8Array => message(id, 0, [concat([encodeName(SERVICE), u16(PTR), u16(1)])], [])

export const response = (ad: Ad, addresses: ReadonlyArray<string>, id = 0): Uint8Array => {
  const short = ad.host_id.slice(0, 8)
  const inst = `${ad.host_name.replace(/\./g, " ").slice(0, 40).trim() || "huntaway"} ${short}.${SERVICE}`
  const target = `huntaway-${short}.local`
  const txt: Record<string, string> = {
    id: ad.host_id,
    name: ad.host_name,
    v: ad.version,
    proto: String(ad.protocol),
    ...(ad.address === undefined ? {} : { address: ad.address }),
  }
  const a = (ad.address === undefined ? addresses : [ad.address]).flatMap((ip) => {
    const n = ipv4Num(ip)
    return n === null ? [] : [rr(target, A, u32(n), true)]
  })
  return message(
    id,
    0x8400,
    [],
    [
      rr(SERVICE, PTR, encodeName(inst), false),
      rr(inst, SRV, concat([u16(0), u16(0), u16(ad.port), encodeName(target)]), true),
      rr(inst, TXT, concat(Object.entries(txt).map(([k, v]) => counted(`${k}=${v}`, 255))), true),
      ...a,
    ],
  )
}

const readRecord = (msg: Uint8Array, at: number): readonly [Record_, number] => {
  const [name, next] = readName(msg, at)
  const type = readU16(msg, next)
  const len = readU16(msg, next + 8)
  const start = next + 10
  const end = start + len
  if (end > msg.length) throw new RangeError("record runs off the end")
  const data = msg.subarray(start, end)
  if (type === PTR) return [{ name, type, ptr: readName(msg, start)[0] }, end]
  if (type === SRV) return [{ name, type, srv: { port: readU16(msg, start + 4), target: readName(msg, start + 6)[0] } }, end]
  if (type === A && len === 4) return [{ name, type, a: [...data].join(".") }, end]
  if (type === TXT) {
    const txt: Record<string, string> = {}
    for (let j = 0; j < len;) {
      const n = byteAt(data, j)
      const s = decoder.decode(data.subarray(j + 1, j + 1 + n))
      j += 1 + n
      const eq = s.indexOf("=")
      if (eq > 0) txt[s.slice(0, eq).toLowerCase()] = s.slice(eq + 1)
    }
    return [{ name, type, txt }, end]
  }
  return [{ name, type }, end]
}

export const parse = (msg: Uint8Array): Message | null => {
  if (msg.length < 12) return null
  try {
    const [id, flags, qd] = [readU16(msg, 0), readU16(msg, 2), readU16(msg, 4)]
    const count = readU16(msg, 6) + readU16(msg, 8) + readU16(msg, 10)
    let at = 12
    const questions: Array<readonly [string, number]> = []
    for (let i = 0; i < qd; i++) {
      const [name, next] = readName(msg, at)
      questions.push([name, readU16(msg, next)])
      at = next + 4
    }
    const records: Array<Record_> = []
    for (let i = 0; i < count; i++) {
      const [record, next] = readRecord(msg, at)
      records.push(record)
      at = next
    }
    return { id, response: (flags & 0x8000) !== 0, questions, records }
  } catch (e) {
    if (e instanceof RangeError) return null
    throw e
  }
}

const lower = (s: string) => s.toLowerCase()
const asIpv4 = (ip: string): string | null => {
  const plain = stripV4(ip)
  return ipv4Num(plain) === null ? null : plain
}

export const hostsHeard = (msg: Uint8Array, from: string): Array<{ readonly ip: string; readonly host: Omit<Found, "via"> }> => {
  const p = parse(msg)
  if (p === null || !p.response) return []
  const out: Array<{ readonly ip: string; readonly host: Omit<Found, "via"> }> = []
  for (const ptr of p.records) {
    if (ptr.type !== PTR || lower(ptr.name) !== SERVICE || ptr.ptr === undefined) continue
    const inst = lower(ptr.ptr)
    const srv = p.records.find((r) => r.srv !== undefined && lower(r.name) === inst)?.srv
    const txt = p.records.find((r) => r.txt !== undefined && lower(r.name) === inst)?.txt
    const id = txt?.["id"]
    if (srv === undefined || txt === undefined || !id) continue
    const ip = asIpv4(txt["address"] ?? "") ?? asIpv4(from)
    if (ip === null) continue
    const protocol = Number(txt["proto"])
    out.push({
      ip,
      host: {
        host_id: HostId.make(id),
        name: txt["name"] || id,
        url: `http://${ip}:${srv.port}`,
        version: txt["v"] || null,
        protocol: txt["proto"] && Number.isInteger(protocol) ? protocol : null,
        capabilities: null,
      },
    })
  }
  return out
}

export const hostsIn = (msg: Uint8Array, from: string): Array<Omit<Found, "via">> => hostsHeard(msg, from).map((h) => h.host)
export const asksForUs = (p: Message): boolean => !p.response && p.questions.some(([name, type]) => lower(name) === SERVICE && (type === PTR || type === ANY))

export interface Peer {
  readonly name: string
  readonly ip: string
}

const decodeStatus = Schema.decodeUnknownResult(
  Schema.fromJsonString(
    Schema.Struct({
      Peer: Schema.optional(
        Schema.NullOr(
          Schema.Record(
            Schema.String,
            Schema.Struct({
              Online: Schema.optional(Schema.NullOr(Schema.Boolean)),
              TailscaleIPs: Schema.optional(Schema.NullOr(Schema.Array(Schema.String))),
              DNSName: Schema.optional(Schema.NullOr(Schema.String)),
              HostName: Schema.optional(Schema.NullOr(Schema.String)),
            }),
          ),
        ),
      ),
    }),
  ),
)

export const parseTailscaleStatus = (text: string): Array<Peer> | null => {
  const status = decodeStatus(text)
  if (Result.isFailure(status)) return null
  const out: Array<Peer> = []
  for (const p of Object.values(status.success.Peer ?? {})) {
    const ip = p.Online === true ? (p.TailscaleIPs ?? []).find((a) => ipv4Num(a) !== null) : undefined
    if (ip === undefined) continue
    const dns = typeof p.DNSName === "string" ? (p.DNSName.split(".")[0] ?? "") : ""
    out.push({ name: dns || p.HostName || ip, ip })
  }
  return out
}
