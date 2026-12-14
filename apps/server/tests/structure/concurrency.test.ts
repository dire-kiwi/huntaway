import { describe, expect, it } from "vite-plus/test"
import { allCode, child, children, isTest, member, nameOf, parse, parseFailure, walk } from "./sources.ts"
import type { Node } from "./sources.ts"

const takesConcurrency: Readonly<Record<string, ReadonlySet<string>>> = {
  Effect: new Set(["all", "forEach", "validate", "partition", "filter", "filterMapEffect", "replicateEffect"]),
  Stream: new Set(["mapEffect", "flatMap", "flatten", "mergeAll"]),
}

const statesConcurrency = (call: Node) =>
  children(call, "arguments")
    .slice(1)
    .some((a) => a.type === "ObjectExpression" && children(a, "properties").some((p) => p.type === "Property" && nameOf(child(p, "key")) === "concurrency"))

const violations = (path: string): ReadonlyArray<string> => {
  const parsed = parse(path)
  if (parsed.program === undefined) return parseFailure(parsed)
  const found: Array<string> = []
  walk(parsed.program, (node, parents) => {
    const name = member(node)
    if (name === undefined || takesConcurrency[name[0]]?.has(name[1]) !== true) return true
    const parent = parents.at(-1)
    if (parent?.type !== "CallExpression" || parent["callee"] !== node)
      found.push(`${path}:${parsed.line(node.start)}: ${name.join(".")} passed as a value: call it with { concurrency }`)
    else if (!statesConcurrency(parent)) found.push(`${path}:${parsed.line(node.start)}: ${name.join(".")} without { concurrency }`)
    return true
  })
  return found
}

describe("concurrency", () => {
  it("every call that takes a concurrency option passes it", () => {
    expect(
      allCode()
        .filter((p) => !isTest(p))
        .flatMap(violations),
    ).toEqual([])
  })
})
