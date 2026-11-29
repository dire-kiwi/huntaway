// `@effect/vitest` as record-codex.mjs runs a test file (HE-141, R6.1): `describe` and `it` (with `it.effect` and
// `it.live`) collect the tests, which the recorder runs one at a time; `assert` is chai's, as vitest's is.
import { dirname, join } from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"

const root = join(dirname(fileURLToPath(import.meta.url)), "../../..")
const { assert } = await import(pathToFileURL(join(root, "node_modules/.pnpm/chai@6.3.0/node_modules/chai/index.js")).href)
const { Effect } = await import(pathToFileURL(join(root, "packages/contracts/node_modules/effect/dist/index.js")).href)

export { assert }

const stack = []
const tests = { push: (t) => (globalThis.__tests ??= []).push(t) }

export const describe = (name, fn) => {
  stack.push(name)
  try {
    fn()
  } finally {
    stack.pop()
  }
}

const named = (name) => [...stack, name].join(" > ")

export const it = (name, fn) => tests.push({ name: named(name), run: async () => fn() })
it.effect = (name, fn) => tests.push({ name: named(name), run: () => Effect.runPromise(Effect.scoped(fn())) })
it.live = it.effect
it.skip = () => {}
it.effect.skip = () => {}
