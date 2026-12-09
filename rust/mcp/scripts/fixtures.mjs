#!/usr/bin/env node
// Writes huntaway-mcp's fixtures from the TypeScript server's tool definitions, so the Rust dispatcher checks a tool's
// arguments as the TypeScript's `toolHandler` does (mcp/McpServers.ts: `Schema.decodeUnknownEffect(Schema.toCodecJson(
// tool.parametersSchema))`), with Effect's own messages:
//
//   src/fixtures/params.json      [{ server, tools: [{ name, params }] }]: each tool's parameters schema, as the Rust
//                                 decoder (src/params.rs) reads it: the AST's nodes, their checks and what each expects
//   tests/fixtures/decode.json    [[server, tool, args, message]]: arguments made from each schema (valid ones and one
//                                 wrong thing at a time) and Effect's message for them (null: they decode)
//
// Run from anywhere, after `pnpm install`: `node rust/mcp/scripts/fixtures.mjs`. The servers' tools are the ones
// huntaway-prompts' src/fixtures/tools.json lists, in the same order.
import { mkdirSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import { dirname, join } from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"
import assert from "node:assert/strict"

const here = dirname(fileURLToPath(import.meta.url))
const crate = join(here, "..")
const root = join(crate, "..", "..")
const src = join(root, "apps", "server", "src")
const serverRequire = createRequire(join(root, "apps", "server", "package.json"))
const { Schema } = await import(serverRequire.resolve("effect"))
const { Tool } = await import(serverRequire.resolve("effect/ai"))
const effectDir = dirname(serverRequire.resolve("effect/package.json"))
const { getExpected } = await import(pathToFileURL(join(effectDir, "dist", "internal", "schema", "annotations.js")).href)
const { BOARD_TOOLS } = await import(join(root, "packages", "shared", "src", "boardTools.ts"))

// ---------------------------------------------------------------- the tools, by server, as tools.json has them

const toolsOf = async (...modules) => {
  const found = []
  for (const m of modules) for (const v of Object.values(await import(join(src, m)))) if (Tool.isUserDefined(v) && !found.includes(v)) found.push(v)
  return found
}
const boardModules = [
  "a2ui",
  "automations",
  "connections",
  "learning",
  "pens",
  "projects",
  "questions",
  "review",
  "suggestions",
  "tasks",
  "tracking",
  "wait",
  "workflows",
]
const board = await toolsOf(...boardModules.map((m) => `mcp/tools/${m}.ts`), "browser/renderTools.ts")
const ranked = BOARD_TOOLS.map((name) => board.find((t) => t.name === name) ?? assert.fail(`the board's tool ${name}`))
const { GH_TOOLS } = await import(join(src, "mcp", "tools", "gh.ts"))
const { DESKTOP_TOOLS } = await import(join(src, "desktop", "tools.ts"))
const { SPACES_TOOLS } = await import(join(src, "spaces", "tools.ts"))
const { BROWSER_TOOLS } = await import(join(src, "browser", "tools.ts"))
const images = await import(join(src, "images", "tools.ts"))
const IMAGE_TOOLS = [images.GenerateImage, images.EditImage, images.ListImages, images.GetImage, images.AttachImage]
const servers = { huntaway: ranked, gh: GH_TOOLS, desktop: DESKTOP_TOOLS, spaces: SPACES_TOOLS, browser: BROWSER_TOOLS, images: IMAGE_TOOLS }

// ---------------------------------------------------------------- the schemas, as the Rust decoder reads them

/** A filter's check: its representation's id and payload (none: one that passes everything, checked here), and what it expects. */
const check = (filter, where) => {
  assert.equal(filter._tag, "Filter", `${where}: a ${filter._tag}`)
  const representation = filter.annotations?.representation
  const expected = filter.annotations?.expected
  // `Blank` (mcp/tool.ts, HE-156): only the empty string, a string of no length to the Rust decoder.
  if (representation === undefined && expected === "an empty string") {
    const takes = (v) => [true, undefined].includes(filter.run(v, undefined, {}))
    assert.ok(takes("") && !["x", " ", "\0", "😀"].some(takes), `${where}: not only the empty string`)
    return { id: "isMaxLength", payload: { maxLength: 0 }, expected, ...(filter.aborted ? { aborted: true } : {}) }
  }
  if (representation === undefined) {
    // A filter only for the JSON Schema (wait's `shownBounds`): it must pass anything.
    for (const v of [0, -1, 1e9, 1.5, "", "x", true, null, [], {}])
      assert.ok(filter.run(v, undefined, {}) === true || filter.run(v, undefined, {}) === undefined, `${where}: an opaque filter that fails ${v}`)
    return { id: "none" }
  }
  const id = representation.id.replace(/^effect\/schema\//, "")
  const known = ["isInt", "isFinite", "isGreaterThanOrEqualTo", "isLessThanOrEqualTo", "isBetween", "isMinLength", "isMaxLength"]
  assert.ok(known.includes(id), `${where}: check ${id}`)
  assert.equal(typeof expected, "string", `${where}: ${id} expects nothing`)
  return { id, ...(representation.payload === null ? {} : { payload: representation.payload }), expected, ...(filter.aborted ? { aborted: true } : {}) }
}

const node = (ast, where) => {
  assert.equal(ast.encoding, undefined, `${where}: a schema with an encoding`)
  const out = { type: "", expected: getExpected(ast) }
  const checks = (ast.checks ?? []).map((c) => check(c, where))
  switch (ast._tag) {
    case "String":
    case "Number":
    case "Boolean":
    case "Null":
    case "Unknown":
    case "Never":
      out.type = ast._tag.toLowerCase()
      break
    case "Literal":
      out.type = "literal"
      out.value = ast.literal
      break
    case "Objects":
      out.type = "object"
      out.props = ast.propertySignatures.map((p) => ({
        name: String(p.name),
        optional: p.type.context?.isOptional === true,
        schema: node(p.type, `${where}.${String(p.name)}`),
      }))
      out.index = ast.indexSignatures.map((i) => {
        assert.equal(i.parameter._tag, "String", `${where}: an index of ${i.parameter._tag}`)
        return node(i.type, `${where}{}`)
      })
      break
    case "Arrays":
      out.type = "array"
      out.elements = ast.elements.map((e, n) => ({ optional: e.context?.isOptional === true, schema: node(e, `${where}[${n}]`) }))
      out.rest = ast.rest.map((r) => node(r, `${where}[]`))
      break
    case "Union":
      assert.notEqual(ast.options?.mode, "oneOf", `${where}: a oneOf union`)
      out.type = "union"
      out.members = ast.types.map((t) => node(t, `${where}|`))
      break
    default:
      assert.fail(`${where}: a ${ast._tag}`)
  }
  if (checks.length > 0) out.checks = checks
  return out
}

const catalog = Object.entries(servers).map(([server, tools]) => ({
  server,
  tools: tools.map((t) => ({ name: t.name, params: node(t.parametersSchema.ast, `${server}/${t.name}`) })),
}))

// ---------------------------------------------------------------- arguments, and what Effect says of them

/** A value the node takes. */
const valid = (n) => {
  switch (n.type) {
    case "string": {
      const min = (n.checks ?? []).find((c) => c.id === "isMinLength")
      return "x".repeat(min?.payload?.minLength ?? 1)
    }
    case "number": {
      const at = (n.checks ?? []).find((c) => ["isGreaterThanOrEqualTo", "isBetween"].includes(c.id))
      return at === undefined ? 1 : at.payload.minimum
    }
    case "boolean":
      return true
    case "null":
      return null
    case "unknown":
      return 1
    case "literal":
      return n.value
    case "union":
      return valid(n.members[0])
    case "array": {
      const min = (n.checks ?? []).find((c) => c.id === "isMinLength")
      const items = n.elements.filter((e) => !e.optional).map((e) => valid(e.schema))
      while (n.rest.length > 0 && items.length < (min?.payload?.minLength ?? 0)) items.push(valid(n.rest[0]))
      return items
    }
    case "object":
      return Object.fromEntries(n.props.filter((p) => !p.optional).map((p) => [p.name, valid(p.schema)]))
    default:
      return null
  }
}

/** Values that may break the node, by what it is and its checks. */
const wrongs = (n) => {
  const out = [5, "s", true, null, [], {}]
  for (const c of n.checks ?? []) {
    const p = c.payload ?? {}
    if (c.id === "isInt") out.push(1.5, -2.5)
    if (c.id === "isFinite") out.push("Infinity", "NaN", "-Infinity")
    if (p.minimum !== undefined) out.push(p.minimum - 1, p.minimum - 0.5)
    if (p.maximum !== undefined) out.push(p.maximum + 1, p.maximum + 0.5)
    const length = (k) => (n.type === "array" && n.rest.length > 0 ? Array.from({ length: k }, () => valid(n.rest[0])) : "x".repeat(k))
    if (p.minLength !== undefined && p.minLength > 0) out.push(length(p.minLength - 1))
    if (p.maxLength !== undefined && p.maxLength < 100000) out.push(length(p.maxLength + 1))
  }
  if (n.type === "number") out.push(0, -1, 1e9, "Infinity")
  if (n.type === "string") out.push("", "😀")
  if (n.type === "literal") out.push(`${n.value}x`)
  if (n.type === "union") for (const m of n.members) out.push(...wrongs(m).slice(6))
  if (n.type === "array" && n.rest.length > 0) for (const w of wrongs(n.rest[0])) out.push([valid(n.rest[0]), w])
  if (n.type === "object" && n.index.length > 0) for (const w of wrongs(n.index[0])) out.push({ k: w, 7: valid(n.index[0]) })
  return out
}

/** Every args object with one thing wrong at a time, at any depth (objects' props, an array's first item). */
const mutations = (n, base) => {
  const out = []
  if (n.type === "object") {
    for (const p of n.props) {
      if (!p.optional) {
        const { [p.name]: _gone, ...rest } = base
        out.push(rest)
      }
      for (const w of wrongs(p.schema)) out.push({ ...base, [p.name]: w })
      const inner = base[p.name] ?? valid(p.schema)
      for (const m of mutations(p.schema, inner)) out.push({ ...base, [p.name]: m })
    }
    // Two wrong at once: the first in order is told.
    if (n.props.length >= 2) out.push({ ...base, [n.props[0].name]: 5, [n.props[1].name]: 5 }, { ...base, [n.props[1].name]: 5, [n.props[0].name]: 5 })
    out.push({ ...base, zzz_extra: 1 })
  }
  if (n.type === "array" && n.rest.length > 0) {
    const item = valid(n.rest[0])
    for (const m of mutations(n.rest[0], item)) out.push([m], [item, m])
  }
  if (n.type === "union") for (const m of n.members) if (m.type === "object" || m.type === "array") for (const x of mutations(m, valid(m))) out.push(x)
  return out
}

const decodeMessage = (tool, args) => {
  const exit = Schema.decodeUnknownExit(Schema.toCodecJson(tool.parametersSchema))(args)
  if (exit._tag === "Success") return null
  const reason = exit.cause.reasons[0]
  assert.equal(reason?._tag, "Fail", `${tool.name}: decoding ${JSON.stringify(args)} died`)
  return reason.error.message
}

const cases = []
for (const { server, tools } of catalog) {
  for (const { name, params } of tools) {
    const tool = servers[server].find((t) => t.name === name)
    const base = valid(params)
    const seen = new Set()
    for (const args of [base, null, [], "x", 5, ...mutations(params, base)]) {
      const key = JSON.stringify(args)
      if (seen.has(key)) continue
      seen.add(key)
      cases.push([server, name, args, decodeMessage(tool, args)])
    }
    assert.equal(decodeMessage(tool, base), null, `${server}/${name}: the valid arguments decode`)
  }
}

mkdirSync(join(crate, "src", "fixtures"), { recursive: true })
mkdirSync(join(crate, "tests", "fixtures"), { recursive: true })
writeFileSync(join(crate, "src", "fixtures", "params.json"), `${JSON.stringify(catalog, null, 1)}\n`)
writeFileSync(join(crate, "tests", "fixtures", "decode.json"), `[\n${cases.map((c) => JSON.stringify(c)).join(",\n")}\n]\n`)
console.log(
  `${catalog.reduce((n, s) => n + s.tools.length, 0)} tools' parameters, ${cases.length} decoding cases (${cases.filter((c) => c[3] !== null).length} errors) written`,
)
