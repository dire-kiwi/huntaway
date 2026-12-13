import { unsnappy } from "./snappy.ts"

export interface KeyValue {
  readonly key: Uint8Array
  readonly value: Uint8Array | null
  readonly seq: number
}

const u32 = (b: Uint8Array, at: number) => ((b[at] ?? 0) | ((b[at + 1] ?? 0) << 8) | ((b[at + 2] ?? 0) << 16)) + (b[at + 3] ?? 0) * 0x1000000

const varint = (b: Uint8Array, at: number): readonly [number, number] | null => {
  let v = 0
  for (let i = at, mul = 1; i < b.length && i < at + 10; i++, mul *= 0x80) {
    const x = b[i] ?? 0
    v += (x & 0x7f) * mul
    if (x < 0x80) return [v, i + 1]
  }
  return null
}

const LOG_BLOCK = 32768
const LOG_HEADER = 7

const logRecords = (b: Uint8Array): Array<Uint8Array> => {
  const out: Array<Uint8Array> = []
  let partial: Array<Uint8Array> = []
  for (let at = 0; at + LOG_HEADER <= b.length;) {
    const inBlock = LOG_BLOCK - (at % LOG_BLOCK)
    if (inBlock < LOG_HEADER) {
      at += inBlock
      continue
    }
    const len = (b[at + 4] ?? 0) | ((b[at + 5] ?? 0) << 8)
    const type = b[at + 6] ?? 0
    const start = at + LOG_HEADER
    if (start + len > b.length) break
    const payload = b.subarray(start, start + len)
    at = start + len
    if (type === 1) out.push(payload)
    else if (type === 2) partial = [payload]
    else if (type === 3) partial.push(payload)
    else if (type === 4) {
      partial.push(payload)
      const whole = new Uint8Array(partial.reduce((n, p) => n + p.length, 0))
      let o = 0
      for (const p of partial) {
        whole.set(p, o)
        o += p.length
      }
      out.push(whole)
      partial = []
    }
  }
  return out
}

const batchEntries = (b: Uint8Array): Array<KeyValue> => {
  const out: Array<KeyValue> = []
  const seq0 = u32(b, 0) + u32(b, 4) * 0x100000000
  const count = u32(b, 8)
  for (let n = 0, at = 12; n < count && at < b.length; n++) {
    const type = b[at++] ?? 0
    const k = varint(b, at)
    if (k === null) break
    const key = b.subarray(k[1], k[1] + k[0])
    at = k[1] + k[0]
    if (type === 1) {
      const v = varint(b, at)
      if (v === null) break
      out.push({ key, value: b.subarray(v[1], v[1] + v[0]), seq: seq0 + n })
      at = v[1] + v[0]
    } else out.push({ key, value: null, seq: seq0 + n })
  }
  return out
}

export const readLog = (b: Uint8Array): Array<KeyValue> => logRecords(b).flatMap(batchEntries)

const handle = (b: Uint8Array, at: number): readonly [number, number, number] | null => {
  const off = varint(b, at)
  const size = off === null ? null : varint(b, off[1])
  return off !== null && size !== null ? [off[0], size[0], size[1]] : null
}

const rawEntries = (block: Uint8Array): Array<{ readonly key: Uint8Array; readonly value: Uint8Array }> => {
  const out: Array<{ readonly key: Uint8Array; readonly value: Uint8Array }> = []
  const end = block.length - 4 - u32(block, block.length - 4) * 4
  let last = new Uint8Array(0)
  for (let at = 0; at < end;) {
    const s = varint(block, at)
    const ns = s === null ? null : varint(block, s[1])
    const vl = ns === null ? null : varint(block, ns[1])
    if (s === null || ns === null || vl === null) break
    const key = new Uint8Array(s[0] + ns[0])
    key.set(last.subarray(0, s[0]), 0)
    key.set(block.subarray(vl[1], vl[1] + ns[0]), s[0])
    const vp = vl[1] + ns[0]
    out.push({ key, value: block.subarray(vp, vp + vl[0]) })
    last = key
    at = vp + vl[0]
  }
  return out
}

const readBlock = (b: Uint8Array, off: number, size: number): Uint8Array | null =>
  off + size > b.length ? null : (b[off + size] ?? 0) === 1 ? unsnappy(b.subarray(off, off + size)) : b.subarray(off, off + size)

export const readTable = (b: Uint8Array): Array<KeyValue> => {
  if (b.length < 48) return []
  const footer = b.subarray(b.length - 48)
  if (u32(footer, 40) !== 0x8b80fb57 || u32(footer, 44) !== 0xdb477524) return []
  const meta = handle(footer, 0)
  const index = meta === null ? null : handle(footer, meta[2])
  const indexBlock = index === null ? null : readBlock(b, index[0], index[1])
  if (indexBlock === null) return []
  return rawEntries(indexBlock).flatMap((e) => {
    const h = handle(e.value, 0)
    const data = h === null ? null : readBlock(b, h[0], h[1])
    return data === null
      ? []
      : rawEntries(data).flatMap(({ key, value }) => {
          const t = key.length - 8
          if (t < 0) return []
          const seq =
            (key[t + 1] ?? 0) + (key[t + 2] ?? 0) * 0x100 + (key[t + 3] ?? 0) * 0x10000 + (key[t + 4] ?? 0) * 0x1000000 + (key[t + 5] ?? 0) * 0x100000000
          return [{ key: key.subarray(0, t), value: (key[t] ?? 0) === 0 ? null : value, seq }]
        })
  })
}

export const latest = (files: ReadonlyArray<ReadonlyArray<KeyValue>>): Map<string, Uint8Array> => {
  const best = new Map<string, { value: Uint8Array | null; seq: number }>()
  for (const file of files) {
    for (const e of file) {
      let s = ""
      for (let i = 0; i < e.key.length; i += 0x8000) s += String.fromCharCode(...e.key.subarray(i, i + 0x8000))
      const had = best.get(s)
      if (had === undefined || e.seq >= had.seq) best.set(s, { value: e.value, seq: e.seq })
    }
  }
  return new Map([...best].flatMap(([k, v]) => (v.value === null ? [] : [[k, v.value] as const])))
}
