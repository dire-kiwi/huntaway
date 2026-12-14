const SERVICE = "/cua.env.v1.TeleportService"
export const GET_MANIFEST = `${SERVICE}/GetManifest`
export const IMPORT_SESSION = `${SERVICE}/ImportSession`
export const WIPE_IMPORT = `${SERVICE}/WipeImport`
export const CHUNK_BYTES = 1024 * 1024
export const BUNDLE_VERSION = 1
export const NOT_FOUND = "5"
const SCOPE_SESSION = 1

const encoder = new TextEncoder()
const decoder = new TextDecoder()

export const varint = (n: number): Array<number> => {
  const out: Array<number> = []
  let v = Math.max(0, Math.floor(n))
  while (v >= 0x80) {
    out.push((v % 0x80) | 0x80)
    v = Math.floor(v / 0x80)
  }
  out.push(v)
  return out
}
export const pbKey = (no: number, wire: number) => varint(no * 8 + wire)
const uint = (no: number, n: number): Array<number> => (n === 0 ? [] : [...pbKey(no, 0), ...varint(n)])
export const pbBytes = (no: number, value: Uint8Array | ReadonlyArray<number>): Array<number> =>
  value.length === 0 ? [] : [...pbKey(no, 2), ...varint(value.length), ...value]
const text = (no: number, s: string) => pbBytes(no, encoder.encode(s))
export const pbFrame = (head: ReadonlyArray<number>, tail: Uint8Array = new Uint8Array(0)): Uint8Array => {
  const n = head.length + tail.length
  const out = new Uint8Array(5 + n)
  out.set([0, (n >>> 24) & 0xff, (n >>> 16) & 0xff, (n >>> 8) & 0xff, n & 0xff], 0)
  out.set(head, 5)
  out.set(tail, 5 + head.length)
  return out
}

export const manifestRequest = (app: string): Uint8Array => pbFrame([...text(1, app), ...uint(2, SCOPE_SESSION)])
export type ImportChunk = {
  readonly importId: string
  readonly app: string
  readonly offset: number
  readonly data: Uint8Array
  readonly commit: { readonly sha256: string; readonly expiresAtMs: number } | null
}
export const importRequest = (c: ImportChunk): Uint8Array =>
  pbFrame(
    [
      ...text(1, c.importId),
      ...text(2, c.app),
      ...uint(3, SCOPE_SESSION),
      ...uint(4, c.offset),
      ...(c.commit === null ? [] : [...pbKey(6, 0), 1, ...text(7, c.commit.sha256), ...pbBytes(8, uint(4, c.commit.expiresAtMs))]),
      ...(c.data.length === 0 ? [] : [...pbKey(5, 2), ...varint(c.data.length)]),
    ],
    c.data,
  )
export const wipeRequest = (importId: string): Uint8Array => pbFrame(text(1, importId))

export type Fields = Map<number, Array<number | Uint8Array>>
export const readFields = (b: Uint8Array): Fields | null => {
  const out: Fields = new Map()
  let i = 0
  const readV = (): number | null => {
    let v = 0
    for (let mul = 1; ; mul *= 0x80) {
      const x = b[i++]
      if (x === undefined) return null
      v += (x & 0x7f) * mul
      if (x < 0x80) return v
    }
  }
  const add = (no: number, v: number | Uint8Array) => out.set(no, [...(out.get(no) ?? []), v])
  while (i < b.length) {
    const k = readV()
    if (k === null) return null
    const no = Math.floor(k / 8)
    const wire = k % 8
    if (wire === 0) {
      const v = readV()
      if (v === null) return null
      add(no, v)
    } else if (wire === 2) {
      const len = readV()
      if (len === null || i + len > b.length) return null
      add(no, b.subarray(i, i + len))
      i += len
    } else if (wire === 1 || wire === 5) i += wire === 1 ? 8 : 4
    else return null
  }
  return out
}
export const intOf = (f: Fields, no: number): number => {
  const v = f.get(no)?.at(-1)
  return typeof v === "number" ? v : 0
}
export const bytesOf = (f: Fields, no: number): Uint8Array | null => {
  const v = f.get(no)?.at(-1)
  return v instanceof Uint8Array ? v : null
}
const textsOf = (f: Fields, no: number): Array<string> => (f.get(no) ?? []).flatMap((v) => (v instanceof Uint8Array ? [decoder.decode(v)] : []))
export const percentDecoded = (s: string): string => {
  try {
    return decodeURIComponent(s)
  } catch {
    return s
  }
}
export const headerRefusal = (headers: Readonly<Record<string, string | undefined>>): string | null => {
  const status = headers["grpc-status"]
  if (status === undefined || status === "0") return null
  const said = headers["grpc-message"]
  return `${status}${said === undefined || said === "" ? "" : `: ${percentDecoded(said)}`}`
}
export const unframeRaw = (body: Uint8Array): { readonly message: Uint8Array | null } | { readonly refused: string } | { readonly bad: true } => {
  let at = 0
  let message: Uint8Array | null = null
  let trailers = ""
  while (at + 5 <= body.length) {
    const flag = body[at] ?? 0
    const len = (body[at + 1] ?? 0) * 0x1000000 + (body[at + 2] ?? 0) * 0x10000 + (body[at + 3] ?? 0) * 0x100 + (body[at + 4] ?? 0)
    if (at + 5 + len > body.length) return { bad: true }
    const payload = body.subarray(at + 5, at + 5 + len)
    if ((flag & 0x80) === 0) message ??= payload
    else trailers = decoder.decode(payload)
    at += 5 + len
  }
  const status = /grpc-status:\s*(\d+)/u.exec(trailers)?.[1]
  if (status !== undefined && status !== "0") {
    const said = /grpc-message:\s*(.*)/u.exec(trailers)?.[1]?.trim()
    return { refused: `${status}${said === undefined || said === "" ? "" : `: ${percentDecoded(said)}`}` }
  }
  return { message }
}
export const unframe = (body: Uint8Array): { readonly message: Uint8Array } | { readonly refused: string } => {
  const r = unframeRaw(body)
  return "bad" in r ? { refused: "the answer didn't parse" } : "refused" in r ? r : { message: r.message ?? new Uint8Array(0) }
}
export type Manifest = {
  readonly supported: boolean
  readonly limitation: string
  readonly bundleVersion: number
  readonly supportedApps: ReadonlyArray<string>
}
export const parseManifest = (m: Uint8Array): Manifest | null => {
  const f = readFields(m)
  return f === null ? null : { supported: intOf(f, 1) !== 0, limitation: textsOf(f, 2)[0] ?? "", bundleVersion: intOf(f, 5), supportedApps: textsOf(f, 7) }
}
export type ImportAnswer = {
  readonly receivedBytes: number
  readonly result: { readonly imported: ReadonlyArray<string>; readonly skipped: ReadonlyArray<string> } | null
}
export const parseImport = (m: Uint8Array): ImportAnswer | null => {
  const f = readFields(m)
  if (f === null) return null
  const raw = bytesOf(f, 3)
  const r = raw === null ? null : readFields(raw)
  return { receivedBytes: intOf(f, 1), result: r === null ? null : { imported: textsOf(r, 1), skipped: textsOf(r, 2) } }
}
export type WipeAnswer = { readonly wiped: ReadonlyArray<string>; readonly removedPaths: number; readonly cookieRowsRemoved: number }
export const parseWipe = (m: Uint8Array): WipeAnswer | null => {
  const f = readFields(m)
  return f === null ? null : { wiped: textsOf(f, 1), removedPaths: (f.get(2) ?? []).length, cookieRowsRemoved: intOf(f, 4) }
}
