export interface DiffLine {
  kind: " " | "-" | "+"
  text: string
  noEol: boolean
  old?: number
  new?: number
}

export interface Hunk {
  oldStart: number
  oldCount: number
  newStart: number
  newCount: number
  heading: string
  lines: DiffLine[]
}

export interface FileDiff {
  header: string[]
  oldPath: string | null
  newPath: string | null
  path: string
  binary: boolean
  combined: boolean
  raw: string[]
  hunks: Hunk[]
  adds: number
  dels: number
}

const ESC: Record<string, number> = { a: 7, b: 8, t: 9, n: 10, v: 11, f: 12, r: 13, '"': 34, "\\": 92 }

export function unquote(s: string): string {
  if (!s.startsWith('"')) return s
  const bytes: number[] = []
  const enc = new TextEncoder()
  for (let i = 1; i < s.length; i++) {
    const c = s[i] ?? ""
    if (c === '"') break
    if (c !== "\\") {
      bytes.push(...enc.encode(c))
      continue
    }
    const n = s[++i] ?? ""
    if (/[0-7]/.test(n)) {
      bytes.push(parseInt(s.slice(i, i + 3), 8))
      i += 2
    } else bytes.push(ESC[n] ?? n.charCodeAt(0))
  }
  return new TextDecoder().decode(new Uint8Array(bytes))
}

function headerPath(rest: string): string | null {
  const p = unquote(rest.replace(/\t.*$/, ""))
  return p === "/dev/null" ? null : p.replace(/^[ab]\//, "")
}

function gitLinePath(rest: string): string | null {
  if (rest.startsWith('"')) {
    const end = rest.indexOf('" ', 1)
    return end < 0 ? null : headerPath(rest.slice(0, end + 1))
  }
  const n = (rest.length - 5) / 2
  return Number.isInteger(n) && rest.slice(n + 2, n + 5) === " b/" ? rest.slice(2, n + 2) : null
}

const HUNK = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(.*)$/

export function parseDiff(patch: string): FileDiff[] {
  const lines = patch.split("\n")
  const files: FileDiff[] = []
  let f: FileDiff | null = null
  let i = 0
  while (i < lines.length) {
    const line = lines[i++] ?? ""
    if (line === "" && i === lines.length) break
    if (line.startsWith("diff ")) {
      const combined = line.startsWith("diff --cc ") || line.startsWith("diff --combined ")
      const p = combined ? line.replace(/^diff --(cc|combined) /, "") : gitLinePath(line.slice(11))
      files.push((f = { header: [line], oldPath: p, newPath: p, path: p ?? "", binary: false, combined, raw: [], hunks: [], adds: 0, dels: 0 }))
      continue
    }
    if (!f) continue
    if (f.combined) {
      if (!f.raw.length && !line.startsWith("@@@")) f.header.push(line)
      else {
        f.raw.push(line)
        if (/^[ +]\+/.test(line)) f.adds++
        else if (/^[ -]-/.test(line)) f.dels++
      }
      continue
    }
    const m = HUNK.exec(line)
    if (!m) {
      if (f.hunks.length) continue
      f.header.push(line)
      if (line.startsWith("--- ")) f.oldPath = headerPath(line.slice(4))
      else if (line.startsWith("+++ ")) f.newPath = headerPath(line.slice(4))
      else if (line.startsWith("rename from ")) f.oldPath = unquote(line.slice(12))
      else if (line.startsWith("rename to ")) f.newPath = unquote(line.slice(10))
      else if (line.startsWith("new file mode")) f.oldPath = null
      else if (line.startsWith("deleted file mode")) f.newPath = null
      else if (line.startsWith("Binary files ") || line === "GIT binary patch") f.binary = true
      f.path = f.newPath ?? f.oldPath ?? f.path
      continue
    }
    const h: Hunk = {
      oldStart: Number(m[1] ?? 0),
      oldCount: m[2] === undefined ? 1 : +m[2],
      newStart: Number(m[3] ?? 0),
      newCount: m[4] === undefined ? 1 : +m[4],
      heading: m[5] ?? "",
      lines: [],
    }
    f.hunks.push(h)
    let [o, n] = [0, 0]
    while (i < lines.length && (o < h.oldCount || n < h.newCount || lines[i]?.startsWith("\\"))) {
      const l = lines[i++] ?? ""
      if (l === "" && i === lines.length) break
      if (l.startsWith("\\")) {
        const last = h.lines.at(-1)
        if (last) last.noEol = true
        continue
      }
      const kind = l.startsWith("-") ? "-" : l.startsWith("+") ? "+" : " "
      const d: DiffLine = { kind, text: l.slice(1), noEol: false }
      if (kind !== "+") d.old = h.oldStart + o++
      if (kind !== "-") d.new = h.newStart + n++
      if (kind === "+") f.adds++
      if (kind === "-") f.dels++
      h.lines.push(d)
    }
  }
  return files
}
