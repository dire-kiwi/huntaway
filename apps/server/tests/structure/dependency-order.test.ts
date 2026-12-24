import { describe, expect, it } from "vite-plus/test"
import { imports, isTest, listFiles, parse, parseFailure, resolveImport } from "./sources.ts"

const SRC = "apps/server/src/"

const order: ReadonlyArray<string | ReadonlyArray<string>> = [
  ..."hooks platform prompts settings profiles projects tasks threads git github agents runs permissions review merge workflows automations docs assistant lsp learning mcp plugins push hosts terminal desktop spaces browser images speech update analytics board lifecycle".split(
    " ",
  ),
  ["rpc", "http", "mcp/transport", "cli"],
  ["Main.ts", "serve.ts", "bin.ts", "entry.ts", "codex-run.ts", "acp-run.ts", "mcp-stdio.ts", "speech-worker.ts", "disk-worker.ts", "plugin-host.ts"],
]

const placeOf = (path: string) => {
  const inner = path.slice(SRC.length)
  const name = inner.startsWith("mcp/transport/") ? "mcp/transport" : (inner.split("/")[0] ?? inner)
  return { name, rank: order.findIndex((l) => (Array.isArray(l) ? l.includes(name) : l === name)) }
}

const violations = (path: string): ReadonlyArray<string> => {
  const from = placeOf(path)
  if (from.rank === -1) return [`${path}:1: ${from.name} is not in the dependency order (docs/plan/06-server.md; add it there and here)`]
  return [
    ...parseFailure(parse(path)),
    ...imports(path).flatMap((i) => {
      const target = resolveImport(path, i.specifier)
      if (target === undefined || !target.startsWith(SRC)) return []
      const to = placeOf(target)
      if (to.rank === -1) return [`${path}:${i.line}: imports ${i.specifier}: ${to.name} is not in the dependency order`]
      if (to.rank > from.rank) return [`${path}:${i.line}: ${from.name} imports ${i.specifier}: ${to.name} is below ${from.name} in the dependency order`]
      return []
    }),
  ]
}

describe("dependency order", () => {
  it("an area imports the platform and the areas above it, never one below", () => {
    expect(
      listFiles("apps/server/src")
        .filter((p) => !isTest(p))
        .flatMap(violations),
    ).toEqual([])
  })
})
