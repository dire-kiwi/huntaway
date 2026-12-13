export const unsnappy = (b: Uint8Array): Uint8Array | null => {
  let i = 0
  let length = 0
  for (let shift = 0; ; shift += 7) {
    const x = b[i++]
    if (x === undefined || shift > 28) return null
    length += (x & 0x7f) * 2 ** shift
    if (x < 0x80) break
  }
  const out = new Uint8Array(length)
  let o = 0
  while (i < b.length) {
    const tag = b[i++] ?? 0
    const kind = tag & 3
    if (kind === 0) {
      let len = tag >>> 2
      if (len >= 60) {
        const extra = len - 59
        len = 0
        for (let k = 0; k < extra; k++) len += (b[i + k] ?? 0) * 2 ** (8 * k)
        i += extra
      }
      len += 1
      if (i + len > b.length || o + len > length) return null
      out.set(b.subarray(i, i + len), o)
      i += len
      o += len
      continue
    }
    const len = kind === 1 ? ((tag >>> 2) & 7) + 4 : (tag >>> 2) + 1
    const offset =
      kind === 1
        ? ((tag >>> 5) << 8) | (b[i] ?? 0)
        : kind === 2
          ? (b[i] ?? 0) | ((b[i + 1] ?? 0) << 8)
          : ((b[i] ?? 0) | ((b[i + 1] ?? 0) << 8) | ((b[i + 2] ?? 0) << 16)) + (b[i + 3] ?? 0) * 0x1000000
    i += kind === 3 ? 4 : kind
    if (offset === 0 || offset > o || o + len > length) return null
    for (let k = 0; k < len; k++) out[o + k] = out[o - offset + k] ?? 0
    o += len
  }
  return o === length ? out : null
}
