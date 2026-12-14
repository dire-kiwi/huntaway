import { posix } from "node:path"
import { describe, expect, it } from "vite-plus/test"
import { exists, imports, isNodeModule, listFiles, parse, parseFailure, resolveImport } from "./sources.ts"
import type { Import } from "./sources.ts"

const check = (dir: string, allowed: (from: string, imported: Import) => boolean, why: string): ReadonlyArray<string> =>
  listFiles(dir).flatMap((path) =>
    parseFailure(parse(path)).concat(
      imports(path)
        .filter((i) => !allowed(path, i))
        .map((i) => `${path}:${i.line}: imports ${i.specifier} (${why})`),
    ),
  )

const staysIn = (dir: string) => (from: string, i: Import) => i.specifier.startsWith(".") && (resolveImport(from, i.specifier)?.startsWith(`${dir}/`) ?? false)

const leavesFor = (from: string, specifier: string, dir: string) =>
  specifier.startsWith(".") && posix.normalize(posix.join(posix.dirname(from), specifier)).startsWith(dir)

describe("package boundaries", () => {
  it("packages/contracts imports only effect, @huntaway/shared and itself", () => {
    expect(
      check(
        "packages/contracts/src",
        (from, i) =>
          i.specifier === "effect" ||
          (i.specifier.startsWith("effect/") && !i.specifier.startsWith("effect/internal")) ||
          i.specifier === "@huntaway/shared" ||
          staysIn("packages/contracts")(from, i),
        "contracts import only effect, @huntaway/shared and themselves",
      ),
    ).toEqual([])
  })

  it("packages/client imports no app and no Node module", () => {
    expect(
      check(
        "packages/client/src",
        (from, i) => !isNodeModule(i.specifier) && !/^huntaway-(?:server|web)(?:\/|$)/.test(i.specifier) && !leavesFor(from, i.specifier, "apps/"),
        "the client runs anywhere and imports no app",
      ),
    ).toEqual([])
  })

  it(`apps/web/src/components imports no RPC or HTTP module and no client internal${exists("apps/web/src/components") ? "" : " (no components yet)"}`, () => {
    expect(
      check(
        "apps/web/src/components",
        (from, i) =>
          !/^effect\/(?:rpc|http)(?:\/|$)/.test(i.specifier) &&
          !i.specifier.startsWith("@huntaway/client/") &&
          !leavesFor(from, i.specifier, "packages/client/"),
        "components read @huntaway/client's public atoms; they do not call the server",
      ),
    ).toEqual([])
  })

  it("packages/shared imports nothing but itself", () => {
    expect(check("packages/shared/src", staysIn("packages/shared"), "shared is plain TypeScript the hooks load per tool call")).toEqual([])
  })
})
