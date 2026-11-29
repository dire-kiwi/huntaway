// Module hooks for record-codex.mjs (HE-141, R6.1): a TypeScript test file is run as it is, with `@effect/vitest` the
// shim beside this file, and the modules it tests (named in the data `register` is given) wrapped so every call the
// test makes of them is recorded. Only the test file's own imports are wrapped: the modules' calls of each other aren't.
import { readFileSync } from "node:fs"
import { fileURLToPath, pathToFileURL } from "node:url"
import { dirname, join } from "node:path"

const here = dirname(fileURLToPath(import.meta.url))
let wrapped = []

export const initialize = (data) => {
  // [{ test: <test file's path>, module: <specifier it imports>, name: <the fixtures' name for it> }]
  wrapped = data.wrapped
}

export const resolve = async (specifier, context, next) => {
  if (specifier === "@effect/vitest") return { url: pathToFileURL(join(here, "vitest-shim.mjs")).href, shortCircuit: true }
  const parent = context.parentURL === undefined ? "" : fileURLToPath(context.parentURL)
  const w = wrapped.find((x) => parent.endsWith(x.test) && specifier === x.module)
  if (w !== undefined) {
    const real = await next(specifier, context)
    return { url: `${real.url}?wrap=${encodeURIComponent(w.name)}`, shortCircuit: true }
  }
  return next(specifier, context)
}

export const load = async (url, context, next) => {
  const at = url.indexOf("?wrap=")
  if (at < 0) return next(url, context)
  const target = url.slice(0, at)
  const name = decodeURIComponent(url.slice(at + 6))
  const source = readFileSync(fileURLToPath(target), "utf8")
  const names = [...source.matchAll(/^export (?:const|function|class|let) (\w+)/gmu)].map((m) => m[1])
  const lines = [`import * as real from ${JSON.stringify(`${target}?real`)}`]
  for (const n of names) lines.push(`export const ${n} = globalThis.__wrap(${JSON.stringify(name)}, ${JSON.stringify(n)}, real.${n})`)
  return { format: "module", source: lines.join("\n"), shortCircuit: true }
}
