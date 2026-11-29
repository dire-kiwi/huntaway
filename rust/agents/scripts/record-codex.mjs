#!/usr/bin/env node
// Records what the TypeScript Codex driver (apps/server/src/agents/codex) makes, as the golden fixtures rust/agents/
// tests/codex_*.rs hold huntaway-agents' `codex` to, byte for byte (HE-141, R6.1). Run it again when the TypeScript
// driver or its tests change:
//
//   node rust/agents/scripts/record-codex.mjs
//
// It runs the TypeScript tests themselves (fixtures.test.ts's 20 recorded sessions, translate.test.ts, launch.test.ts,
// requests.test.ts, servers.test.ts, spec.test.ts, and acp/map.test.ts, whose ACP lines the Codex translator takes) under a stand-in `@effect/vitest` (vitest-shim.mjs), with the
// modules they test wrapped (record-hooks.mjs) so every call a test makes of them is recorded with what it gave back:
// rust/agents/tests/fixtures/codex/<test file>.json, `[{test, calls: [{fn, args, out}]}]`. A test that fails here fails
// the recording. The translator's state is recorded as a number (0 the empty state, then one for each state a call
// gave back), so the Rust side replays the calls in order. Events, items and metas are written as the contract's
// schemas encode them (the wire's order of keys).
import { mkdirSync, writeFileSync } from "node:fs"
import { register } from "node:module"
import { dirname, join } from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"

const here = dirname(fileURLToPath(import.meta.url))
const root = join(here, "../../..")
const out = join(here, "../tests/fixtures/codex")
const ts = (p) => import(pathToFileURL(join(root, p)).href)
const src = "apps/server/src/agents"

const files = [
  { file: "codex/fixtures.test.ts", wrap: { "./translate.ts": "translate", "./lines.ts": "lines", "./requests.ts": "requests" }, only: /each translates/u },
  { file: "codex/translate.test.ts", wrap: { "./translate.ts": "translate", "./lines.ts": "lines" } },
  { file: "codex/launch.test.ts", wrap: { "./launch.ts": "launch" } },
  { file: "codex/requests.test.ts", wrap: { "./requests.ts": "requests" } },
  { file: "codex/servers.test.ts", wrap: { "./servers.ts": "servers", "./spec.ts": "spec" } },
  { file: "codex/spec.test.ts", wrap: { "./spec.ts": "spec", "./servers.ts": "servers" } },
  // An ACP agent's lines, as the Codex line handler reads and translates them (HE-69: every line decodes and translates).
  { file: "acp/map.test.ts", wrap: { "../codex/translate.ts": "translate", "../codex/lines.ts": "lines" }, name: "acp-map" },
]

register(pathToFileURL(join(here, "record-hooks.mjs")).href, {
  data: {
    wrapped: files.flatMap((f) => Object.entries(f.wrap).map(([module, name]) => ({ test: `${src}/${f.file}`, module, name }))),
  },
})

const { Schema, Effect, Result } = await ts("packages/contracts/node_modules/effect/dist/index.js")
const C = await ts("packages/contracts/src/index.ts")
const { ItemMeta } = await ts("apps/server/src/threads/model.ts")

const encodeSaved = Schema.encodeUnknownSync(C.SavedEvent)
const encodeItem = Schema.encodeUnknownSync(C.Item)
const encodeMeta = Schema.encodeUnknownSync(ItemMeta)
const newEvent = (e) => {
  const { thread_id: _t, seq: _s, ...rest } = encodeSaved({ ...e, thread_id: "thread", seq: 1 })
  return rest
}
const json = (v) => (v === undefined ? { __undefined: true } : JSON.parse(JSON.stringify(v)))

// ---- the translator's states, by number ----

const states = new WeakMap()
let nextState = 1
const stateRef = (s) => {
  const id = states.get(s)
  if (id === undefined) throw new Error("a state that no call gave back")
  return id
}
const madeState = (s) => {
  if (!states.has(s)) states.set(s, nextState++)
  return states.get(s)
}

// ---- encoding each call ----

const translated = (t) => ({
  state: madeState(t.state),
  events: t.events.map(newEvent),
  metas: [...t.metas].map(([id, m]) => [id, encodeMeta(m)]),
  effects: json(t.effects),
  warnings: json(t.warnings),
})

const decoded = (r) => (Result.isSuccess(r) ? { ok: json(r.success) } : { err: json(r.failure) })

const encoders = {
  "translate.translate": ([s, line, ctx], r) => ({ args: [stateRef(s), json(line), json(ctx)], out: translated(r) }),
  "translate.observe": ([s, events], r) => ({ args: [stateRef(s), events.map(newEvent)], out: madeState(r) }),
  "translate.stateFromItems": ([items], r) => ({ args: [items.map((i) => encodeItem(i))], out: madeState(r) }),
  "lines.decodeValue": ([v], r) => ({ args: [json(v)], out: decoded(r) }),
  "lines.decodeLine": ([v], r) => ({ args: [v], out: decoded(r) }),
}

let calls = null

globalThis.__wrap = (mod, name, value) => {
  if (mod === "translate" && name === "emptyState") states.set(value, 0)
  if (typeof value !== "function" || /^[A-Z]/u.test(name)) return value
  const key = `${mod}.${name}`
  return (...args) => {
    const r = value(...args)
    if (calls === null) return r
    const entry = { fn: key }
    calls.push(entry)
    const encode = encoders[key]
    if (Effect.isEffect(r)) {
      entry.args = json(args)
      return r.pipe(
        Effect.tap((v) => Effect.sync(() => (entry.out = { ok: json(v) }))),
        Effect.tapError((e) => Effect.sync(() => (entry.out = { err: json(e) }))),
      )
    }
    if (encode !== undefined) Object.assign(entry, encode(args, r))
    else Object.assign(entry, { args: json(args), out: json(r) })
    return r
  }
}

mkdirSync(out, { recursive: true })
for (const f of files) {
  globalThis.__tests = []
  await ts(`${src}/${f.file}`)
  const recorded = []
  for (const t of globalThis.__tests) {
    if (f.only !== undefined && !f.only.test(t.name)) continue
    calls = []
    try {
      await t.run()
    } catch (e) {
      console.error(`${f.file}: ${t.name}: ${e?.stack ?? e}`)
      process.exitCode = 1
    }
    recorded.push({ test: t.name, calls })
    calls = null
  }
  const name = f.name ?? f.file.replace(/^.*\//u, "").replace(/\.test\.ts$/u, "")
  writeFileSync(join(out, `${name}.json`), `${JSON.stringify(recorded)}\n`)
  console.log(`${name}: ${recorded.length} tests, ${recorded.reduce((n, t) => n + t.calls.length, 0)} calls`)
}
