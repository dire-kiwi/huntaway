import { describe, expect, it } from "vite-plus/test"
import { importGraph, imports, isEffect, isNodeModule, isTest, listFiles, parse, parseFailure, resolveImport } from "./sources.ts"
import type { Import } from "./sources.ts"

const entries = listFiles("apps/server/src/hooks").filter((p) => !isTest(p) && p.split("/").length === 5)

const refusal = (path: string, i: Import): string | undefined => {
  if (isEffect(i.specifier)) return "a hook does not load effect"
  if (isNodeModule(i.specifier)) return undefined
  if (resolveImport(path, i.specifier) === undefined) return "a hook imports only node: modules, @huntaway/shared and its own files"
  if (i.specifier.startsWith("@huntaway/") && i.specifier !== "@huntaway/shared") return "a hook imports only @huntaway/shared of the packages"
  return undefined
}

const violations = () =>
  importGraph(entries, (p, i) => !i.typeOnly && refusal(p, i) === undefined).flatMap(({ path, chain }) =>
    parseFailure(parse(path)).concat(
      imports(path).flatMap((i) => {
        const why = i.typeOnly ? undefined : refusal(path, i)
        return why === undefined ? [] : [`${path}:${i.line}: imports ${i.specifier} (${chain}): ${why}`]
      }),
    ),
  )

describe("hook commands", () => {
  it(`the hooks' import graphs do not reach effect${entries.length === 0 ? " (no hooks yet)" : ""}`, () => {
    expect(violations()).toEqual([])
  })
})
