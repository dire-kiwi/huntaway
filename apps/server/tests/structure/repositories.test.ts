import { describe, expect, it } from "vite-plus/test"
import { imports, isTest, listFiles, member, parse, parseFailure, resolveImport, walk } from "./sources.ts"
import type { Import } from "./sources.ts"

const isRepository = (p: string) => !isTest(p) && (/(?:Repo|Store)\.tsx?$/.test(p) || p.includes("/store/"))
const ioModule =
  /^(?:effect\/(?:process|http|socket|FileSystem)|@effect\/platform-node|(?:node:)?(?:fs|fs\/promises|child_process|net|http|https|http2|dgram|tls))(?:\/|$)/
const ioServices = new Set(["FileSystem", "ChildProcess", "ChildProcessSpawner", "HttpClient", "Socket"])

const ioImport = (path: string, i: Import): string | undefined => {
  if (ioModule.test(i.specifier)) return i.specifier
  const names = i.names.filter((n) => ioServices.has(n))
  if (names.length > 0) return `${names.join(", ")} from ${i.specifier}`
  return resolveImport(path, i.specifier) === "apps/server/src/platform/Proc.ts" ? i.specifier : undefined
}

const violations = (path: string): ReadonlyArray<string> => {
  const parsed = parse(path)
  if (parsed.program === undefined) return parseFailure(parsed)
  const found = imports(path).flatMap((i) => {
    const io = ioImport(path, i)
    return io === undefined ? [] : [`${path}:${i.line}: a repository imports ${io}`]
  })
  walk(parsed.program, (node) => {
    const name = member(node)
    if (name?.[0] === "Effect" && (name[1] === "sleep" || name[1] === "delay"))
      found.push(`${path}:${parsed.line(node.start)}: a repository waits (${name.join(".")})`)
    return true
  })
  return found
}

describe("repositories", () => {
  it("a repository does no I/O and does not sleep", () => {
    expect(listFiles("apps/server/src").filter(isRepository).flatMap(violations)).toEqual([])
  })
})
