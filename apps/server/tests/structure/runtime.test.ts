import { describe, expect, it } from "vite-plus/test"
import { imports, isTest, member, parse, parseFailure, sourceFiles, walk } from "./sources.ts"

const ENTRY_FILES = new Set([
  "apps/server/src/bin.ts",
  "apps/server/src/codex-run.ts",
  "apps/server/src/acp-run.ts",
  "apps/server/src/mcp-stdio.ts",
  "apps/server/src/plugin-host.ts",
  "apps/server/src/speech-worker.ts",
  "apps/web/src/main.tsx",
])
const isEntryPoint = (p: string) => ENTRY_FILES.has(p) || p.startsWith("apps/desktop/src/main/") || p.startsWith("packages/testing/") || isTest(p)

const runsAnEffect = (object: string, property: string) =>
  (object === "Effect" && /^run[A-Z]/.test(property)) ||
  /^run(?:Promise|PromiseExit|Fork|Sync|SyncExit|Callback)$/.test(property) ||
  (object === "ManagedRuntime" && property === "make") ||
  (object.endsWith("Runtime") && property === "runMain")

const importsARunner = (specifier: string, name: string) =>
  (specifier === "effect/Effect" && /^run[A-Z]/.test(name)) ||
  (specifier === "effect/ManagedRuntime" && name === "make") ||
  (specifier.endsWith("Runtime") && name === "runMain")

const violations = (path: string): ReadonlyArray<string> => {
  const parsed = parse(path)
  if (parsed.program === undefined) return parseFailure(parsed)
  const found: Array<string> = []
  walk(parsed.program, (node) => {
    const name = member(node)
    if (name !== undefined && runsAnEffect(...name)) found.push(`${path}:${parsed.line(node.start)}: ${name.join(".")} outside an entry point`)
    return true
  })
  for (const i of imports(path)) {
    for (const name of i.names.filter((c) => importsARunner(i.specifier, c)))
      found.push(`${path}:${i.line}: imports ${name} from ${i.specifier} outside an entry point`)
  }
  return found
}

describe("runtimes", () => {
  it("only the entry points, packages/testing and tests run an Effect or make a runtime", () => {
    expect(
      sourceFiles()
        .filter((p) => !isEntryPoint(p))
        .flatMap(violations),
    ).toEqual([])
  })
})
