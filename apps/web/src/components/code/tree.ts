export interface Folder {
  readonly name: string
  readonly path: string
  readonly folders: Map<string, Folder>
  readonly files: Array<string>
  readonly ignored: boolean
}

export interface Row {
  readonly kind: "folder" | "file"
  readonly path: string
  readonly name: string
  readonly depth: number
  readonly open: boolean
  readonly ignored: boolean
}

const newFolder = (name: string, path: string, ignored: boolean): Folder => ({ name, path, folders: new Map(), files: [], ignored })
const byName = (a: string, b: string) => a.localeCompare(b, undefined, { sensitivity: "base", numeric: true })
export const baseName = (path: string) => path.slice(path.lastIndexOf("/") + 1)

export function buildTree(paths: ReadonlyArray<string>, root: string | null, ignored: ReadonlyArray<string> = []): Folder {
  const top = newFolder("", "", false)
  const add = (p: string, isIgnored: boolean) => {
    const folder = p.endsWith("/")
    const parts = (folder ? p.slice(0, -1) : p).split("/")
    let at = top
    for (let i = 0; i < parts.length - (folder ? 0 : 1); i++) {
      const name = parts[i] ?? ""
      let next = at.folders.get(name)
      if (!next) at.folders.set(name, (next = newFolder(name, parts.slice(0, i + 1).join("/"), isIgnored)))
      at = next
    }
    if (!folder) at.files.push(p)
  }
  for (const p of paths) add(p, false)
  for (const p of ignored) add(p, true)
  if (root === null) return top
  let at: Folder | undefined = top
  for (const name of root.replace(/\/+$/, "").split("/")) at = at?.folders.get(name)
  return at ? { ...at, name: "" } : newFolder("", root.replace(/\/+$/, ""), false)
}

export const filesAsked = (showIgnored: boolean, open: ReadonlySet<string>): { readonly ignored?: true; readonly open?: ReadonlyArray<string> } =>
  showIgnored ? { ignored: true, open: [...open].toSorted() } : {}

export function rows(tree: Folder, open: ReadonlySet<string>, ignored: ReadonlySet<string> = new Set()): Array<Row> {
  const out: Array<Row> = []
  const walk = (folder: Folder, depth: number) => {
    for (const name of [...folder.folders.keys()].toSorted(byName)) {
      let f = folder.folders.get(name)
      if (!f) continue
      let label = f.name
      for (let only = f; !only.ignored && only.files.length === 0 && only.folders.size === 1;) {
        const [next] = only.folders.values()
        if (!next) break
        label = `${label}/${next.name}`
        only = f = next
      }
      const isOpen = open.has(f.path)
      out.push({ kind: "folder", path: f.path, name: label, depth, open: isOpen, ignored: f.ignored })
      if (isOpen) walk(f, depth + 1)
    }
    for (const p of folder.files.toSorted((a, b) => byName(baseName(a), baseName(b))))
      out.push({ kind: "file", path: p, name: baseName(p), depth, open: false, ignored: ignored.has(p) })
  }
  walk(tree, 0)
  return out
}

export function ancestors(path: string): Array<string> {
  const parts = path.split("/")
  return parts.slice(0, -1).map((_, i) => parts.slice(0, i + 1).join("/"))
}

export function findFiles(paths: ReadonlyArray<string>, query: string, limit = 100): Array<string> {
  const q = query.toLowerCase().replace(/\s+/g, "")
  if (!q) return []
  const scored: Array<{ readonly path: string; readonly score: number }> = []
  for (const path of paths) {
    const lower = path.toLowerCase()
    const name = lower.slice(lower.lastIndexOf("/") + 1)
    let score: number
    if (name.includes(q)) score = name.startsWith(q) ? 0 : 1
    else if (lower.includes(q)) score = 2
    else {
      let [at, spread] = [-1, 0]
      for (const ch of q) {
        const next = lower.indexOf(ch, at + 1)
        if (next < 0) {
          at = -2
          break
        }
        if (at >= 0) spread += next - at - 1
        at = next
      }
      if (at === -2) continue
      score = 3 + spread / 100
    }
    scored.push({ path, score: score + path.length / 10_000 })
  }
  return scored
    .toSorted((a, b) => a.score - b.score)
    .slice(0, limit)
    .map((s) => s.path)
}
