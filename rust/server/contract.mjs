// Writes the contract (packages/contracts) for the Rust server: its types as src/contract/types.rs, and what each method
// takes, answers and needs as src/contract/methods.json. And the database's migrations (apps/server/migrations), as the
// statements each runs, as src/platform/migrations.json. Run it after changing either:
//
//   node rust/server/contract.mjs            writes them
//   node rust/server/contract.mjs --check    exits 1 when they are out of date
import { spawnSync } from "node:child_process"
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import { DatabaseSync } from "node:sqlite"
import { fileURLToPath, pathToFileURL } from "node:url"

const here = (path) => fileURLToPath(new URL(path, import.meta.url))
const from = createRequire(here("../../apps/server/package.json"))
const { Context, Schema } = await import(pathToFileURL(from.resolve("effect")).href)
const C = await import(new URL("../../packages/contracts/src/index.ts", import.meta.url).href)

const groups = [C.HostRpcs, C.HubRpcs, C.LinkRpcs, C.PublicRpcs]
const methods = [...new Map(groups.flatMap((group) => [...group.requests])).entries()].toSorted(([a], [b]) => (a < b ? -1 : 1))

// --- Schemas as plain JSON, one shape for one thing

/** As JSON Schema, `optionalKey(NullOr(X))` and `optional(X)` are the same: marks the null that one may really send. */
const EXACT = "may be null"
const seen = new Set()
const mark = (ast) => {
  if (seen.has(ast)) return
  seen.add(ast)
  if (ast._tag === "Suspend") return mark(ast.thunk())
  for (const x of ast.types ?? ast.elements ?? []) mark(x)
  for (const x of ast.rest ?? []) mark(x)
  for (const x of ast.indexSignatures ?? []) mark(x.type)
  for (const link of ast.encoding ?? []) mark(link.to)
  for (const field of ast.propertySignatures ?? []) {
    mark(field.type)
    const { types = [], context } = field.type
    if (context?.isOptional !== true || !types.some((x) => x._tag === "Null") || types.some((x) => x._tag === "Undefined")) continue
    const copy = (x, more) => Object.assign(Object.create(Object.getPrototypeOf(x)), x, more)
    field.type = copy(field.type, { types: types.map((x) => (x._tag === "Null" ? copy(x, { annotations: { ...x.annotations, title: EXACT } }) : x)) })
  }
}
for (const [, rpc] of methods) for (const s of [rpc.payloadSchema, rpc.successSchema.success ?? rpc.successSchema]) if (s?.ast) mark(s.ast)
for (const x of Object.values(C)) if ((typeof x === "object" || typeof x === "function") && x !== null && "ast" in x) mark(x.ast)

const isNull = (s) => s.type === "null"
const NEVER = JSON.stringify({ not: {} })

/** Inlines references, drops what says nothing, and marks a field that may be left out apart from one that may be null. */
const plain = (s, defs) => {
  if (s.$ref) return plain(defs[s.$ref.split("/").at(-1)], defs)
  if (s.anyOf) {
    const all = s.anyOf.map((x) => plain(x, defs))
    const nulls = all.filter(isNull).length
    const exact = s.anyOf.some((x) => x.type === "null" && x.title === EXACT) && { exact: true }
    const rest = [
      ...new Map(
        all
          .filter((x) => !isNull(x))
          .flatMap((x) => (x.anyOf && !x.nullable ? x.anyOf : [x]))
          .map((x) => [JSON.stringify(x), x]),
      ).values(),
    ]
    if (rest.length === 0) return { type: "null" }
    const one = rest.length === 1 ? rest[0] : { anyOf: rest }
    return nulls === 0 ? one : { ...one, nullable: nulls + (exact ? 1 : 0), ...exact }
  }
  if (s.type === "object" && s.properties) {
    const needed = new Set(s.required ?? [])
    const fields = Object.entries(s.properties).map(([name, field]) => {
      const { nullable = 0, ...rest } = plain(field, defs)
      // An optional field is written as one that may be null, once more than it may be by itself.
      const optional = !needed.has(name)
      const exact = optional && nullable === 0
      return [name, { ...rest, ...((optional && !exact ? nullable > 1 : nullable > 0) && { nullable: true }), ...(optional && { optional: true }) }]
    })
    return { type: "object", properties: Object.fromEntries(fields) }
  }
  if (s.type === "object")
    return { type: "object", values: plain(s.additionalProperties === true || !s.additionalProperties ? {} : s.additionalProperties, defs) }
  if (s.type === "array") {
    if (s.prefixItems) return { type: "array", items: {} }
    const checks = Object.fromEntries(Object.entries(s).filter(([k]) => ["minItems", "maxItems"].includes(k)))
    return { type: "array", items: plain(s.items ?? {}, defs), ...checks }
  }
  if (s.allOf) return Object.assign({}, ...s.allOf.map((x) => plain(x, defs)), plain({ ...s, allOf: undefined }, defs))
  const { $comment: _c, description: _d, title: _t, allOf: _a, minimum, maximum, ...rest } = s
  const whole = minimum === -9007199254740991 ? {} : { minimum }
  const least = maximum === 9007199254740991 ? {} : { maximum }
  return JSON.parse(JSON.stringify({ ...rest, ...whole, ...least }))
}
const schemaOf = (schema) => {
  const { schema: json, definitions } = Schema.toJsonSchemaDocument(schema)
  return JSON.stringify(json) === NEVER ? null : plain(json, definitions)
}
const own = ({ nullable: _n, optional: _o, exact: _e, ...rest }) => rest
const same = (s) => JSON.stringify(own(s))

// --- Names

const pascal = (text) =>
  text
    .replace(/([a-z\d])([A-Z])/g, "$1 $2")
    .split(/[^A-Za-z\d]+/)
    .filter(Boolean)
    .map((w) => w[0].toUpperCase() + w.slice(1))
    .join("")
const snake = (text) => text.replace(/([a-z\d])([A-Z])/g, "$1_$2").toLowerCase()

const isStruct = (s) => s.type === "object" && s.properties !== undefined
const isEnum = (s) => s.type === "string" && s.enum !== undefined && s.enum.length > 1
const tagOf = (s) => {
  if (!s.anyOf?.every(isStruct)) return null
  return (
    ["type", "_tag", "kind"].find(
      (tag) => s.anyOf.every((x) => x.properties[tag]?.enum?.length === 1) && new Set(s.anyOf.map((x) => x.properties[tag].enum[0])).size === s.anyOf.length,
    ) ?? null
  )
}
const isNamed = (s) => isStruct(s) || isEnum(s) || tagOf(s) !== null

const names = new Map()
const taken = new Map()
/** What is one of a union that has a name, and needs none of its own. */
const variants = new Set()
const TAKEN = new Set(["Option", "Vec", "String", "Box", "Result", "Some", "None", "Ok", "Err", "Default", "Map", "Value"])
const give = (name, schema) => {
  const key = same(schema)
  if (names.has(key)) return names.get(key)
  let free = TAKEN.has(name) ? `${name}_` : name
  for (let n = 2; taken.has(free); n++) free = `${name}${n}`
  names.set(key, free)
  taken.set(free, own(schema))
  if (tagOf(schema) !== null) for (const x of schema.anyOf) variants.add(same(x))
  return free
}
const isSchema = (v) => (typeof v === "object" || typeof v === "function") && v !== null && "ast" in v
const exported = Object.entries(C)
  .filter(([name, value]) => /^[A-Z][A-Za-z]+$/.test(name) && isSchema(value))
  .flatMap(([name, value]) => {
    try {
      const schema = schemaOf(value)
      return schema === null ? [] : [[name, schema]]
    } catch {
      return []
    }
  })
for (const [name, schema] of exported) if (isNamed(schema)) give(name, schema)

/** Names what is inside `schema` after where it is, and says whether it is part of what a client sends. */
const sent = new Set()
const walk = (schema, name, isSent) => {
  const s = own(schema)
  if (isNamed(s)) {
    const key = same(s)
    if (isSent) sent.add(key)
    name = give(name, s)
  }
  for (const [i, x] of (s.anyOf ?? []).entries()) {
    const said = ["type", "_tag", "kind"].map((tag) => x.properties?.[tag]?.enum).find((e) => e?.length === 1)?.[0]
    if (tagOf(s) || variants.has(same(x))) for (const [f, v] of Object.entries(x.properties)) walk(v, name + pascal(f), isSent)
    else walk(x, name + (said ? pascal(said) : i + 1), isSent)
  }
  if (s.properties) for (const [f, v] of Object.entries(s.properties)) walk(v, name + pascal(f), isSent)
  if (s.items) walk(s.items, name.endsWith("s") ? name.slice(0, -1) : `${name}Item`, isSent)
  if (s.values) walk(s.values, `${name}Value`, isSent)
}

const calls = methods.map(([method, rpc]) => {
  // A stream's answer and its refusals are inside one schema.
  const stream = Schema.isSchema(rpc.successSchema) ? null : rpc.successSchema
  const inner = stream?.success ?? rpc.successSchema.success ?? null
  const streams = inner !== null
  return {
    method,
    scope: Context.get(rpc.annotations, C.RequiredScope),
    streams,
    payload: schemaOf(rpc.payloadSchema),
    success: schemaOf(streams ? inner : rpc.successSchema),
    error: schemaOf(streams ? (rpc.successSchema.error ?? rpc.errorSchema) : rpc.errorSchema),
  }
})
for (const c of calls) {
  walk(c.payload, `${pascal(c.method)}Payload`, true)
  walk(c.success, `${pascal(c.method)}Answer`, false)
}
for (const [name, schema] of exported) walk(schema, name, false)

// --- Rust

const KEYWORDS = new Set(
  "abstract as async await become box break const continue crate dyn else enum extern false final fn for gen if impl in let loop match mod move mut override priv pub ref return self static struct super trait true try type typeof unsafe unsized use virtual where while yield".split(
    " ",
  ),
)
const ident = (name) => (KEYWORDS.has(name) ? `r#${name}` : name)

const rust = (schema) => {
  const s = own(schema)
  const inner = () => {
    if (isNamed(s)) return names.get(same(s))
    if (s.anyOf) return "Value"
    switch (s.type) {
      case "string":
        return "String"
      case "integer":
        return "i64"
      case "number":
        return "f64"
      case "boolean":
        return "bool"
      case "null":
        return "()"
      case "array":
        return `Vec<${rust(s.items)}>`
      case "object":
        // What is of any kind keeps the order it came in, as a tool's input that the user edited.
        const values = rust(s.values)
        return values === "Value" ? "serde_json::Map<String, Value>" : `BTreeMap<String, ${values}>`
      default:
        return "Value"
    }
  }
  return schema.nullable ? `Option<${inner()}>` : inner()
}

const field = (name, s, isSent, pub) => {
  const attrs = []
  const at = snake(name)
  if (at !== name) attrs.push(`rename = ${JSON.stringify(name)}`)
  let type = rust(s)
  if (s.optional && s.nullable && isSent) {
    type = `Option<${type}>`
    attrs.push("default", 'skip_serializing_if = "Option::is_none"', 'with = "super::given"')
  } else if (s.optional && s.nullable) {
    attrs.push("default")
  } else if (s.optional) {
    type = `Option<${type}>`
    attrs.push("default", 'skip_serializing_if = "Option::is_none"')
  } else if (s.nullable) {
    attrs.push("default")
  }
  return `${attrs.length ? `    #[serde(${attrs.join(", ")})]\n` : ""}    ${pub ? "pub " : ""}${ident(at)}: ${type},`
}

const recursive = "#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]"
const variant = (text) => {
  const name = pascal(text === "" ? "empty" : /^\d/.test(text) ? `n${text}` : text)
  return name === "Self" ? "Self_" : name
}
const declare = (name, s) => {
  const isSent = sent.has(same(s))
  if (isEnum(s)) {
    const lines = s.enum.map((v, i) => `${i === 0 ? "    #[default]\n" : ""}    #[serde(rename = ${JSON.stringify(v)})]\n    ${variant(v)},`)
    const arms = s.enum.map((v) => `            Self::${variant(v)} => ${JSON.stringify(v)},`)
    return `#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum ${name} {
${lines.join("\n")}
}

impl ${name} {
    pub const ALL: &'static [Self] = &[${s.enum.map((v) => `Self::${variant(v)}`).join(", ")}];

    pub fn as_str(self) -> &'static str {
        match self {
${arms.join("\n")}
        }
    }
}
super::word!(${name});`
  }
  if (isStruct(s)) {
    // Only a patch tells a null from what was left out.
    const said = (v) => (v.exact && isSent && !name.endsWith("Patch") ? { ...v, nullable: false } : v)
    const fields = Object.entries(s.properties).map(([f, v]) => field(f, said(v), isSent, true))
    return `${recursive.replace("Debug, ", "Debug, Default, ")}\npub struct ${name} {\n${fields.join("\n")}\n}`
  }
  const tag = tagOf(s)
  const body = (x) => Object.entries(x.properties).filter(([f]) => f !== tag)
  const lines = s.anyOf.map((x) => {
    const said = x.properties[tag].enum[0]
    const fields = body(x).map(([f, v]) => field(f, v.exact ? { ...v, nullable: false } : v, isSent, false).replace(/^/gm, "    "))
    return `    #[serde(rename = ${JSON.stringify(said)})]\n    ${variant(said)}${fields.length ? ` {\n${fields.join("\n")}\n    }` : ""},`
  })
  const [first] = s.anyOf
  const blank = body(first).map(([f]) => `${ident(snake(f))}: Default::default()`)
  return `${recursive}
#[serde(tag = ${JSON.stringify(tag)})]
pub enum ${name} {
${lines.join("\n")}
}

impl Default for ${name} {
    fn default() -> Self {
        Self::${variant(first.properties[tag].enum[0])}${blank.length ? ` { ${blank.join(", ")} }` : ""}
    }
}`
}

const types = [...taken].toSorted(([a], [b]) => (a < b ? -1 : 1)).map(([name, s]) => declare(name, s))
const head = `//! Written by rust/server/contract.mjs from packages/contracts: don't change it by hand.
#![allow(clippy::derivable_impls, clippy::enum_variant_names, clippy::large_enum_variant)]

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PROTOCOL: i64 = ${C.PROTOCOL};
pub const EXPERIMENTS: &[&str] = &[${C.EXPERIMENTS.map((e) => JSON.stringify(e.id)).join(", ")}];
/// The same with their names and descriptions, as JSON.
pub const EXPERIMENTS_TOLD: &str = r##"${JSON.stringify(C.EXPERIMENTS)}"##;
`
const format = (code) => {
  const done = spawnSync("rustfmt", ["--edition", "2024", "--config-path", here(".")], { input: code, encoding: "utf8", maxBuffer: 1 << 28 })
  if (done.status !== 0) throw new Error(`rustfmt: ${done.stderr}`)
  return done.stdout
}

// The schemas, with what has a name said once.
const refer = (schema) => {
  const { nullable, optional, ...s } = schema
  const flags = { ...(nullable && { nullable: true }), ...(optional && { optional: true }) }
  const name = isNamed(s) ? names.get(same(s)) : undefined
  return name === undefined ? { ...inside(s), ...flags } : { ref: name, ...flags }
}
const inside = (s) => ({
  ...s,
  ...(s.anyOf && { anyOf: s.anyOf.map(refer) }),
  ...(s.properties && { properties: Object.fromEntries(Object.entries(s.properties).map(([f, v]) => [f, refer(v)])) }),
  ...(s.items && { items: refer(s.items) }),
  ...(s.values && { values: refer(s.values) }),
})
const tagged = (s) => (s.anyOf ? { ...s, anyOf: s.anyOf.map((x) => inside(x)) } : inside(s))
const about = {
  methods: Object.fromEntries(
    calls.map((c) => [
      c.method,
      {
        scope: c.scope,
        ...(c.streams && { streams: true }),
        payload: refer(c.payload),
        success: refer(c.success),
        errors: c.error === null ? [] : (c.error.anyOf ?? [c.error]).map((e) => e.properties._tag.enum[0]),
      },
    ]),
  ),
  types: Object.fromEntries([...taken].toSorted(([a], [b]) => (a < b ? -1 : 1)).map(([name, s]) => [name, tagged(s)])),
}
const lines = (o) =>
  `{\n${Object.entries(o)
    .map(([k, v]) => `    ${JSON.stringify(k)}: ${JSON.stringify(v, (key, x) => (key === "exact" ? undefined : x))}`)
    .join(",\n")}\n  }`

// --- The migrations: each run on an empty database, with what it changes written down

const { Effect } = await import(pathToFileURL(from.resolve("effect")).href)
const { SqlClient } = await import(pathToFileURL(from.resolve("effect/sql")).href)
const folder = new URL("../../apps/server/migrations/", import.meta.url)
const db = new DatabaseSync(":memory:")
db.exec("CREATE TABLE migrations (name TEXT PRIMARY KEY, applied_at TEXT NOT NULL) STRICT")
const migrations = []
for (const file of readdirSync(folder)
  .filter((f) => /^\d{4}-\d{2}-\d{2}-.+\.ts$/.test(f))
  .toSorted()) {
  const { default: migration } = await import(new URL(file, folder).href)
  const statements = []
  const run = (text) =>
    Effect.sync(() => {
      if (/^\s*SELECT\b/i.test(text)) return db.prepare(text).all()
      statements.push(text.trim())
      return db.exec(text)
    })
  const sql = Object.assign((strings) => run(strings.join("")), { unsafe: run })
  if (migration.foreignKeys === false) db.exec("PRAGMA foreign_keys = OFF")
  Effect.runSync(Effect.provideService(migration.run, SqlClient.SqlClient, sql))
  if (migration.foreignKeys === false) db.exec("PRAGMA foreign_keys = ON")
  migrations.push({ name: file.replace(/\.ts$/, ""), after: migration.after ?? [], foreign_keys: migration.foreignKeys !== false, statements })
}

const files = {
  "src/platform/migrations.json": `${JSON.stringify(migrations, null, 2)}\n`,
  "src/contract/types.rs": format(`${head}\n${types.join("\n\n")}\n`),
  "src/contract/methods.json": `{\n  "methods": ${lines(about.methods)},\n  "types": ${lines(about.types)}\n}\n`,
}
const stale = Object.entries(files).filter(([path, text]) => !existsSync(here(path)) || readFileSync(here(path), "utf8") !== text)
if (process.argv.includes("--check")) {
  for (const [path] of stale) console.error(`rust/server/${path} is out of date: run node rust/server/contract.mjs`)
  process.exit(stale.length === 0 ? 0 : 1)
}
for (const [path, text] of stale) writeFileSync(here(path), text)
console.log(`${methods.length} methods, ${taken.size} types${stale.length ? `; wrote ${stale.map(([p]) => p).join(", ")}` : ""}`)
