const CONTEXT = 3
const MAX_CELLS = 4_000_000

const linesOf = (text: string): ReadonlyArray<string> => {
  if (text === "") return []
  const lines = text.split("\n")
  if (lines.at(-1) === "") lines.pop()
  return lines
}

type Op = { readonly t: " " | "-" | "+"; readonly line: string }

const ops = (a: ReadonlyArray<string>, b: ReadonlyArray<string>): ReadonlyArray<Op> => {
  let start = 0
  while (start < a.length && start < b.length && a[start] === b[start]) start++
  let end = 0
  while (end < a.length - start && end < b.length - start && a[a.length - 1 - end] === b[b.length - 1 - end]) end++
  const x = a.slice(start, a.length - end)
  const y = b.slice(start, b.length - end)
  const head = a.slice(0, start).map((line): Op => ({ t: " ", line }))
  const tail = a.slice(a.length - end).map((line): Op => ({ t: " ", line }))
  if (x.length * y.length > MAX_CELLS) {
    return [...head, ...x.map((line): Op => ({ t: "-", line })), ...y.map((line): Op => ({ t: "+", line })), ...tail]
  }
  const [n, m, w] = [x.length, y.length, y.length + 1]
  const table = new Uint32Array((n + 1) * w)
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      table[i * w + j] = x[i] === y[j] ? (table[(i + 1) * w + j + 1] ?? 0) + 1 : Math.max(table[(i + 1) * w + j] ?? 0, table[i * w + j + 1] ?? 0)
    }
  }
  const mid: Array<Op> = []
  let [i, j] = [0, 0]
  while (i < n || j < m) {
    if (i < n && j < m && x[i] === y[j]) {
      mid.push({ t: " ", line: x[i++] ?? "" })
      j++
    } else if (i < n && (j >= m || (table[(i + 1) * w + j] ?? 0) >= (table[i * w + j + 1] ?? 0))) mid.push({ t: "-", line: x[i++] ?? "" })
    else mid.push({ t: "+", line: y[j++] ?? "" })
  }
  return [...head, ...mid, ...tail]
}

export const unifiedDiff = (before: string | null, after: string): string => {
  const all = ops(linesOf(before ?? ""), linesOf(after))
  const changed = all.flatMap((op, k) => (op.t === " " ? [] : [k]))
  if (changed.length === 0) return ""
  const hunks: Array<[number, number]> = []
  for (const k of changed) {
    const [from, to] = [Math.max(0, k - CONTEXT), Math.min(all.length, k + CONTEXT + 1)]
    const last = hunks.at(-1)
    if (last !== undefined && from <= last[1]) last[1] = Math.max(last[1], to)
    else hunks.push([from, to])
  }
  const out: Array<string> = []
  let [oldAt, newAt, k] = [1, 1, 0]
  const advance = (until: number) => {
    for (; k < until; k++) {
      const t = all[k]?.t
      if (t !== "+") oldAt++
      if (t !== "-") newAt++
    }
  }
  for (const [from, to] of hunks) {
    advance(from)
    const body = all.slice(from, to)
    const oldCount = body.filter((o) => o.t !== "+").length
    const newCount = body.filter((o) => o.t !== "-").length
    out.push(`@@ -${oldCount === 0 ? oldAt - 1 : oldAt},${oldCount} +${newCount === 0 ? newAt - 1 : newAt},${newCount} @@`)
    for (const o of body) out.push(`${o.t}${o.line}`)
    advance(to)
  }
  return `${out.join("\n")}\n`
}
