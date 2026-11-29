#!/usr/bin/env node
// Golden fixtures for huntaway-protocol (HE-141): for every type and every method's payload and success that gen.mjs
// listed in tests/fixtures/types.json, sample values with Effect's Arbitrary (seeded, so the files only change when the
// contracts do), encode them with the contract's own JSON codec (`Schema.toCodecJson`, what Effect RPC puts on the
// wire) and write each as `<name>\t<JSON.stringify of it>` to tests/fixtures/types/<module>.tsv. tests/golden.rs
// decodes each line's JSON through the Rust type and checks that it encodes back to the same bytes.
//
//   node rust/protocol/scripts/fixtures.mjs
//
// A sample is left out when Rust can't hold it: a string with a lone UTF-16 surrogate (JSON.stringify writes it as
// `\udXXX`, which no Rust String holds). Each type gets a sample at the smallest size, which leaves optional fields out,
// and a few larger ones, up to a size budget per line.
import { readFileSync, writeFileSync, mkdirSync, readdirSync, statSync, rmSync } from "node:fs"
import { dirname, join } from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"

const here = dirname(fileURLToPath(import.meta.url))
const root = join(here, "../../..")
const contracts = join(root, "packages/contracts/src")
const E = join(root, "packages/contracts/node_modules/effect/dist/")
const { Schema, Effect } = await import(pathToFileURL(E + "index.js").href)
const Arbitrary = await import(pathToFileURL(E + "Arbitrary.js").href)
const RpcSchema = await import(pathToFileURL(E + "rpc/RpcSchema.js").href)

const types = JSON.parse(readFileSync(join(root, "rust/protocol/tests/fixtures/types.json"), "utf8"))

function tsFiles(dir) {
  const out = []
  for (const f of readdirSync(dir).sort()) {
    const p = join(dir, f)
    if (statSync(p).isDirectory()) out.push(...tsFiles(p))
    else if (f.endsWith(".ts") && f !== "index.ts") out.push(p)
  }
  return out
}
const modules = new Map()
const rpcs = new Map()
for (const file of tsFiles(contracts)) {
  const rel = file.slice(contracts.length + 1).replace(/\.ts$/, "")
  const ns = await import(pathToFileURL(file).href)
  modules.set(rel, ns)
  for (const v of Object.values(ns)) if (v && v.requests instanceof Map) for (const [tag, rpc] of v.requests) rpcs.set(tag, rpc)
}

function schemaOf(t) {
  if (t.export) return modules.get(t.module)[t.export]
  const rpc = rpcs.get(t.rpc)
  if (t.side === "payload") return rpc.payloadSchema
  return RpcSchema.isStreamSchema(rpc.successSchema) ? RpcSchema.getStreamSchemas(rpc.successSchema).value.success : rpc.successSchema
}

// A seed per name, so one type's samples don't move when another is added.
const seedOf = (name) => {
  let h = 2166136261
  for (const c of name) h = Math.imul(h ^ c.charCodeAt(0), 16777619) >>> 0
  return h
}
// A value as TypeScript code makes it: an optional key it leaves out, rather than one it sets to `undefined`, which the
// JSON codec writes as `null` and Rust reads as absent (docs/plan/rust/01-crates.md, The protocol's types).
function withoutUndefined(v) {
  if (Array.isArray(v)) return v.map(withoutUndefined)
  if (v && typeof v === "object" && Object.getPrototypeOf(v) === Object.prototype) {
    const out = {}
    for (const [k, x] of Object.entries(v)) if (x !== undefined) out[k] = withoutUndefined(x)
    return out
  }
  return v
}
const LONE_SURROGATE = /\\ud[89a-f][0-9a-f]{2}/i
const MAX_LINE = 6000

const byModule = new Map()
let lines = 0
let skipped = []
for (const t of types) {
  const schema = schemaOf(t)
  if (schema.ast._tag === "Void" || schema.ast._tag === "Undefined") continue // `()`: nothing to sample
  const codec = Schema.toCodecJson(schema)
  const encode = Schema.encodeSync(codec)
  const out = []
  const seen = new Set()
  for (const [size, count] of [
    [0, 2],
    [4, 3],
    [12, 3],
  ]) {
    let values
    try {
      values = await Effect.runPromise(Arbitrary.sampleEffect(Arbitrary.schema(schema), { count, size, seed: seedOf(t.name) + size }))
    } catch (e) {
      skipped.push(`${t.name}: ${e.message ?? e}`)
      break
    }
    for (const v of values) {
      let json
      try {
        json = JSON.stringify(encode(withoutUndefined(v)))
      } catch {
        continue // a value the codec refuses once its undefined keys are gone (an Unknown that held only them)
      }
      if (json === undefined || LONE_SURROGATE.test(json) || seen.has(json)) continue
      if (json.length > MAX_LINE && out.length > 0) continue
      seen.add(json)
      out.push(json)
    }
  }
  if (out.length === 0) skipped.push(`${t.name}: no sample`)
  const file = t.module.replace(/\//g, "_")
  if (!byModule.has(file)) byModule.set(file, [])
  for (const json of out) byModule.get(file).push(`${t.name}\t${json}`)
  lines += out.length
}

const dir = join(root, "rust/protocol/tests/fixtures/types")
rmSync(dir, { recursive: true, force: true })
mkdirSync(dir, { recursive: true })
for (const [file, ls] of byModule) writeFileSync(join(dir, `${file}.tsv`), ls.join("\n") + "\n")
console.error(`${lines} samples of ${types.length} types in ${byModule.size} files`)
if (skipped.length) console.error(`not sampled:\n  ${skipped.join("\n  ")}`)
