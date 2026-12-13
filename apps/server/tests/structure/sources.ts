import { existsSync, readdirSync, readFileSync, statSync } from "node:fs"
import { isBuiltin } from "node:module"
import { join, posix } from "node:path"
import { fileURLToPath } from "node:url"
import { parseAst } from "vite/rolldown/parseAst"

export const root = fileURLToPath(new URL("../../../../", import.meta.url))
const abs = (path: string) => join(root, path)
export const exists = (path: string) => existsSync(abs(path))
const isFile = (path: string) => existsSync(abs(path)) && statSync(abs(path)).isFile()

const ignoredDirs = new Set(["node_modules", "dist", "target", "coverage", ".git", ".vite", ".vite-temp"])
const codeFile = /\.(?:[cm]?tsx?|[cm]?jsx?)$/

export const listFiles = (dir: string, skip: ReadonlySet<string> = ignoredDirs): ReadonlyArray<string> =>
  !exists(dir) || !statSync(abs(dir)).isDirectory()
    ? []
    : readdirSync(abs(dir), { withFileTypes: true })
        .toSorted((a, b) => a.name.localeCompare(b.name))
        .flatMap((e) => {
          const path = `${dir}/${e.name}`
          if (e.isDirectory()) return skip.has(e.name) ? [] : listFiles(path, skip)
          return codeFile.test(e.name) && !e.name.endsWith(".d.ts") ? [path] : []
        })

export const workspaces = (): ReadonlyArray<string> =>
  ["apps", "packages"].flatMap((top) =>
    exists(top)
      ? readdirSync(abs(top), { withFileTypes: true })
          .filter((e) => e.isDirectory() && !ignoredDirs.has(e.name))
          .map((e) => `${top}/${e.name}`)
          .toSorted()
      : [],
  )

export const sourceFiles = (): ReadonlyArray<string> => workspaces().flatMap((w) => listFiles(`${w}/src`))
export const allCode = (): ReadonlyArray<string> =>
  workspaces().flatMap((w) => ["src", "test", "tests", "migrations"].flatMap((dir) => listFiles(`${w}/${dir}`)))
export const isTest = (path: string) => /\.test\.[cm]?tsx?$/.test(path) || /(?:^|\/)(?:tests?|__tests__)\//.test(path)
export const read = (path: string) => readFileSync(abs(path), "utf8")

export interface Node {
  readonly type: string
  readonly start: number
  readonly end: number
  readonly [key: string]: unknown
}

export const isNode = (v: unknown): v is Node =>
  typeof v === "object" && v !== null && "type" in v && typeof v.type === "string" && "start" in v && typeof v.start === "number"

export const child = (node: Node, key: string): Node | undefined => (isNode(node[key]) ? node[key] : undefined)

export const children = (node: Node, key: string): ReadonlyArray<Node> => {
  const v = node[key]
  if (!Array.isArray(v)) return []
  const items: ReadonlyArray<unknown> = v
  return items.filter(isNode)
}

export const nameOf = (node: Node | undefined): string | undefined => {
  const v = node?.type === "Identifier" ? node["name"] : node?.type === "Literal" ? node["value"] : undefined
  return typeof v === "string" ? v : undefined
}

export const member = (node: Node): readonly [string, string] | undefined => {
  if (node.type !== "MemberExpression" || node["computed"] === true) return undefined
  const object = child(node, "object")
  const [o, p] = [object?.type === "Identifier" ? nameOf(object) : undefined, nameOf(child(node, "property"))]
  return o === undefined || p === undefined ? undefined : [o, p]
}

export const walk = (node: Node, visit: (node: Node, parents: ReadonlyArray<Node>) => boolean, parents: Array<Node> = []): void => {
  if (!visit(node, parents)) return
  parents.push(node)
  for (const v of Object.values(node)) {
    if (Array.isArray(v)) {
      const items: ReadonlyArray<unknown> = v
      for (const item of items) if (isNode(item)) walk(item, visit, parents)
    } else if (isNode(v)) walk(v, visit, parents)
  }
  parents.pop()
}

export const isFunction = (node: Node) => node.type === "FunctionExpression" || node.type === "FunctionDeclaration" || node.type === "ArrowFunctionExpression"

export interface Parsed {
  readonly path: string
  readonly text: string
  readonly program: Node | undefined
  readonly error: string | undefined
  readonly line: (offset: number) => number
}

const parsedFiles = new Map<string, Parsed>()

const parseProgram = (path: string, text: string): { readonly program: Node | undefined; readonly error: string | undefined } => {
  const lang = /\.[cm]?tsx$/.test(path) ? "tsx" : /\.[cm]?ts$/.test(path) ? "ts" : /\.[cm]?jsx$/.test(path) ? "jsx" : "js"
  try {
    const program: unknown = parseAst(text, { lang, sourceType: "module" }, path)
    return isNode(program) ? { program, error: undefined } : { program: undefined, error: "no program" }
  } catch (error) {
    return { program: undefined, error: error instanceof Error ? error.message.split("\n")[0] : "does not parse" }
  }
}

export const parse = (path: string): Parsed => {
  const cached = parsedFiles.get(path)
  if (cached !== undefined) return cached
  const text = read(path)
  const starts = [0]
  for (let i = text.indexOf("\n"); i !== -1; i = text.indexOf("\n", i + 1)) starts.push(i + 1)
  const line = (offset: number) => {
    let [low, high] = [0, starts.length - 1]
    while (low < high) {
      const mid = Math.ceil((low + high) / 2)
      if ((starts[mid] ?? 0) <= offset) low = mid
      else high = mid - 1
    }
    return low + 1
  }
  const parsed: Parsed = { path, text, line, ...parseProgram(path, text) }
  parsedFiles.set(path, parsed)
  return parsed
}

export const parseFailure = (parsed: Parsed): ReadonlyArray<string> =>
  parsed.program === undefined ? [`${parsed.path}:1: does not parse: ${parsed.error}`] : []

export interface Import {
  readonly specifier: string
  readonly names: ReadonlyArray<string>
  readonly typeOnly: boolean
  readonly line: number
}

const importedNames = (decl: Node): ReadonlyArray<string> =>
  children(decl, "specifiers").flatMap((s) => {
    if (s.type === "ImportDefaultSpecifier") return ["default"]
    if (s.type === "ImportNamespaceSpecifier") return ["*"]
    const name = nameOf(child(s, s.type === "ExportSpecifier" ? "local" : "imported"))
    return name === undefined ? [] : [name]
  })

export const imports = (path: string): ReadonlyArray<Import> => {
  const parsed = parse(path)
  if (parsed.program === undefined) return []
  const found: Array<Import> = []
  walk(parsed.program, (node) => {
    const isDecl = node.type === "ImportDeclaration" || node.type === "ExportNamedDeclaration" || node.type === "ExportAllDeclaration"
    if (!isDecl && node.type !== "ImportExpression") return true
    const src = child(node, "source")
    const specifier = src?.type === "Literal" ? nameOf(src) : undefined
    if (specifier !== undefined) {
      found.push({
        specifier,
        names: node.type === "ExportAllDeclaration" ? ["*"] : importedNames(node),
        typeOnly: node["importKind"] === "type" || node["exportKind"] === "type",
        line: parsed.line(node.start),
      })
    }
    return true
  })
  return found
}

export const isEffect = (s: string) => s === "effect" || s.startsWith("effect/") || s.startsWith("@effect/")
export const isNodeModule = (s: string) => isBuiltin(s)

export const resolveImport = (from: string, specifier: string): string | undefined => {
  if (specifier.startsWith(".")) {
    const target = posix.normalize(posix.join(posix.dirname(from), specifier))
    return target.startsWith("../") ? undefined : [target, `${target}.ts`, `${target}.tsx`, `${target}/index.ts`, `${target}/index.tsx`].find(isFile)
  }
  const ws = /^@huntaway\/([^/]+)$/.exec(specifier)
  const index = ws === null ? undefined : `packages/${ws[1]}/src/index.ts`
  return index !== undefined && isFile(index) ? index : undefined
}

export const importGraph = (
  entries: ReadonlyArray<string>,
  follow: (from: string, imported: Import) => boolean,
): ReadonlyArray<{ readonly path: string; readonly chain: string }> => {
  const reached = new Map(entries.map((path) => [path, { path, chain: path }]))
  const queue = [...entries]
  for (let next = queue.shift(); next !== undefined; next = queue.shift()) {
    const from = reached.get(next)
    for (const imported of imports(next)) {
      if (!follow(next, imported)) continue
      const target = resolveImport(next, imported.specifier)
      if (target === undefined || reached.has(target)) continue
      reached.set(target, { path: target, chain: `${from?.chain ?? next} -> ${target}` })
      queue.push(target)
    }
  }
  return [...reached.values()]
}
