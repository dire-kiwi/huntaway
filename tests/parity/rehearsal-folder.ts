// A rehearsal folder for tests/parity/rehearsal-check.mjs (HE-141, R9.4): `@huntaway/testing`'s `importedFolder`, an
// old board imported with `import-legacy --rehearsal --check` by the TypeScript importer (which the Rust server doesn't
// have), with a task whose worktree is in the old folder. It prints the folder as one JSON line, then keeps it until
// its stdin ends, and removes it.
//
//   node tests/parity/rehearsal-folder.ts [--switch]   # --switch: a switch's folder (rehearsal: false)
//
// Its packages are resolved from packages/testing, which depends on them (the repository's root doesn't).
import { createRequire } from "node:module"
import { pathToFileURL } from "node:url"

const from = createRequire(new URL("../../packages/testing/package.json", import.meta.url))
const load = (name: string) => import(pathToFileURL(from.resolve(name)).href)
const NodeServices = await load("@effect/platform-node/NodeServices")
const { Effect } = await load("effect")
const { importedFolder } = await load("@huntaway/testing")

process.env["GIT_CONFIG_GLOBAL"] = "/dev/null"
process.env["GIT_CONFIG_NOSYSTEM"] = "1"

const rehearsal = !process.argv.includes("--switch")

await Effect.runPromise(
  Effect.gen(function* () {
    const folder = yield* importedFolder({ rehearsal })
    process.stdout.write(`${JSON.stringify(folder)}\n`)
    // Until whoever started it is done with it.
    yield* Effect.callback((resume: (e: unknown) => void) => {
      process.stdin.on("end", () => resume(Effect.void))
      process.stdin.on("close", () => resume(Effect.void))
      process.stdin.resume()
    })
  }).pipe(Effect.scoped, Effect.provide(NodeServices.layer)),
)
