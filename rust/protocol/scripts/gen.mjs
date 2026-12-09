#!/usr/bin/env node
// Generates huntaway-protocol's contract types and RPC catalog from packages/contracts (HE-141), by walking the Effect
// Schema ASTs of everything the contracts export:
//
//   rust/protocol/src/contracts/**   one Rust module per TypeScript file: its structs, enums and unions, in serde
//   rust/protocol/src/rpc/<file>.rs  one per file of contracts/src/rpc: each method's payload, success, errors, scope
//   rust/protocol/src/rpc/catalog.rs the table of every method
//   rust/protocol/tests/registry.rs  the golden test's map from a fixture's type name to its Rust type
//   rust/protocol/tests/fixtures/types.json   what the fixtures script samples (name → TS module, export, schema path)
//
// Run it after changing packages/contracts: `node rust/protocol/scripts/gen.mjs`, then `node
// rust/protocol/scripts/fixtures.mjs` and `cargo test -p huntaway-protocol`. A test fails when the generated files are
// older than the contracts (tests/generated.rs runs `gen.mjs --check`).
//
// How a schema becomes Rust (the encoded side, which is the wire's):
//   Struct            a struct, fields in the schema's order (Effect writes them in that order)
//   optional key      Option<T>, left out when None; optional and NullOr: Option<Option<T>>, absent and null apart
//   NullOr            Option<T>, written as null
//   Literals          an enum of unit variants with as_str, parse and ALL
//   a single Literal  a zero-sized type in contracts::lit that writes and only reads that literal
//   Union of structs  told apart by a literal field (`type`, `_tag`, `kind`): an internally tagged enum when that field
//                     comes first in every member and the members are inline, otherwise newtype variants decoded by
//                     the field's value; any other union is untagged (tried in order, as Effect does)
//   Int / Finite      i64 / f64 written as JavaScript writes numbers (crate::json::js_number)
//   Record            IndexMap (key order kept); a struct with rest keys gets them in a flattened map
//   Unknown           serde_json::Value
//   TaggedError       crate::errors::RpcError
import { readFileSync, readdirSync, writeFileSync, mkdirSync, statSync } from "node:fs"
import { dirname, join, relative } from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"

const here = dirname(fileURLToPath(import.meta.url))
const root = join(here, "../../..")
const contracts = join(root, "packages/contracts/src")
const E = join(root, "packages/contracts/node_modules/effect/dist/")
const { Schema, SchemaAST } = await import(pathToFileURL(E + "index.js").href)
const RpcSchema = await import(pathToFileURL(E + "rpc/RpcSchema.js").href)
const check = process.argv.includes("--check")

// ---- the TypeScript modules ------------------------------------------------------------------------------------

function tsFiles(dir) {
  const out = []
  for (const f of readdirSync(dir).sort()) {
    const p = join(dir, f)
    if (statSync(p).isDirectory()) out.push(...tsFiles(p))
    else if (f.endsWith(".ts") && f !== "index.ts") out.push(p)
  }
  return out
}

const snake = (s) =>
  s
    .replace(/([a-z0-9])([A-Z])/g, "$1_$2")
    .replace(/([A-Z]+)([A-Z][a-z])/g, "$1_$2")
    .replace(/[^A-Za-z0-9]+/g, "_")
    .replace(/^_+|_+$/g, "")
    .toLowerCase()
const pascal = (s) => {
  const words = String(s)
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .split(/[^A-Za-z0-9]+/)
    .filter(Boolean)
  let p = words.map((w) => w[0].toUpperCase() + w.slice(1)).join("")
  if (p === "") p = "Empty"
  if (/^[0-9]/.test(p)) p = "V" + p
  return p
}
const KEYWORDS = new Set(
  "as async await break const continue crate dyn else enum extern false fn for gen if impl in let loop match mod move mut pub ref return self Self static struct super trait true try type unsafe use where while yield abstract become box do final macro override priv typeof unsized virtual".split(
    " ",
  ),
)
const rustIdent = (s) => {
  const n = snake(s) || "field"
  if (n === "self" || n === "super" || n === "crate" || n === "Self") return n + "_"
  if (KEYWORDS.has(n)) return "r#" + n
  if (/^[0-9]/.test(n)) return "f" + n
  return n
}
// Names a generated type may not take: they would shadow what the generated code itself names.
const RESERVED = new Set([
  "Option",
  "Result",
  "String",
  "Vec",
  "Box",
  "Value",
  "Map",
  "IndexMap",
  "Default",
  "Serialize",
  "Deserialize",
  "Some",
  "None",
  "Ok",
  "Err",
  "Self",
])
const typeName = (s) => (RESERVED.has(s) ? s + "Type" : s)

// A module of the contracts: its TS file, its Rust path, and what it defines in order.
class Module {
  constructor(file) {
    this.file = file
    const rel = relative(contracts, file).replace(/\.ts$/, "")
    this.rel = rel
    this.isRpc = rel.startsWith("rpc/")
    const parts = rel.split("/").map(snake)
    this.rustParts = this.isRpc ? parts.slice(1) : parts
    this.rustPath = this.isRpc ? `crate::rpc::${this.rustParts.join("::")}` : `crate::contracts::${this.rustParts.join("::")}`
    this.items = [] // rust source of each item, in order
    this.names = new Set()
    this.source = readFileSync(file, "utf8")
    this.docs = docsOf(this.source)
    this.literalUse = false
  }
}

function docsOf(source) {
  const docs = new Map()
  const re = /(\/\*\*(?:(?!\*\/)[\s\S])*\*\/)\s*export (?:const|class) (\w+)/g
  for (const m of source.matchAll(re)) docs.set(m[2], cleanDoc(m[1]))
  return docs
}
function cleanDoc(c) {
  return c
    .replace(/^\/\*\*\s?/, "")
    .replace(/\s*\*\/$/, "")
    .split("\n")
    .map((l) => l.replace(/^\s*\* ?/, ""))
    .join("\n")
    .trim()
}
function rustDoc(doc, indent = "") {
  if (!doc) return ""
  return (
    doc
      .split("\n")
      .map((l) => `${indent}///${l ? " " + l.replace(/\s+$/, "") : ""}`)
      .join("\n") + "\n"
  )
}
function exportOrder(source) {
  const order = new Map()
  const re = /export (?:const|class) (\w+)/g
  for (const m of source.matchAll(re)) if (!order.has(m[1])) order.set(m[1], m.index)
  return order
}

const modules = []
const exportsOf = new Map() // module → [[name, value]] in source order
for (const file of tsFiles(contracts)) {
  const mod = new Module(file)
  const ns = await import(pathToFileURL(file).href)
  const order = exportOrder(mod.source)
  const entries = Object.entries(ns).sort((a, b) => (order.get(a[0]) ?? 1e9) - (order.get(b[0]) ?? 1e9))
  modules.push(mod)
  exportsOf.set(mod, entries)
}

// ---- names of schemas ------------------------------------------------------------------------------------------

// Effect copies an AST node to make a field optional (`optionalKey`) or to annotate it, so a schema is known by what
// its copies share: a struct's property list, a union's member list, a declaration's parser.
function identity(ast) {
  switch (ast._tag) {
    case "Objects":
      return ast.propertySignatures.length ? ast.propertySignatures : ast.indexSignatures.length ? ast.indexSignatures : ast
    case "Union":
      return ast.types
    case "Arrays":
      return ast.rest.length ? ast.rest : ast.elements.length ? ast.elements : ast
    case "Declaration":
      return ast.run
    default:
      return null // primitives are shared by every schema of their kind: never named by identity
  }
}

const named = new Map() // identity → { name, mod }
const errorTags = new Map() // TaggedError identity → its tag
const errorTagSet = new Set()
const errorDefs = [] // every TaggedError, in module order: the variants of RpcError
const isError = (ast) => ast._tag === "Declaration" && (errorTags.has(ast.run) || errorTagSet.has(tagOfError(ast)))

function tagOfError(ast) {
  const enc = SchemaAST.toEncoded(ast)
  const p = enc.propertySignatures?.find((p) => p.name === "_tag")
  return p?.type?.literal
}

const globalNames = new Map() // rust name → module, for the contracts' flat namespace
function claim(mod, want) {
  let name = typeName(want)
  const taken = (n) => mod.names.has(n) || (!mod.isRpc && globalNames.has(n) && globalNames.get(n) !== mod)
  if (taken(name)) {
    let i = 2
    while (taken(name + i)) i++
    name = name + i
  }
  mod.names.add(name)
  if (!mod.isRpc) globalNames.set(name, mod)
  return name
}

const groups = [] // { mod, name, group }
for (const mod of modules) {
  for (const [name, value] of exportsOf.get(mod)) {
    if (value && value.requests instanceof Map) {
      // Where it is made, not where it is re-exported.
      if (new RegExp(`(class|const) ${name}\\b`).test(mod.source)) groups.push({ mod, name, group: value })
      continue
    }
    if (!Schema.isSchema(value)) continue
    const ast = value.ast
    if (ast._tag === "Declaration") {
      const tag = tagOfError(ast)
      if (tag && value.prototype instanceof Error) {
        errorTags.set(ast.run, tag)
        errorTagSet.add(tag)
        errorDefs.push({ mod, name, ast, tag })
        continue
      }
    }
    const id = identity(ast)
    if (id && !named.has(id) && !isNullable(ast)) {
      named.set(id, { name: claim(mod, name), mod, pending: true, ast })
    }
  }
}

// ---- Rust types ------------------------------------------------------------------------------------------------

const lits = new Map() // literal key → rust name
const litNames = new Set()
function literalType(value) {
  const key = typeof value + ":" + String(value)
  if (lits.has(key)) return `lit::${lits.get(key)}`
  let base =
    typeof value === "string"
      ? pascal(value)
      : typeof value === "boolean"
        ? value
          ? "True"
          : "False"
        : "N" + String(value).replace("-", "Minus").replace(".", "_")
  let name = base
  let i = 2
  while (litNames.has(name)) name = base + i++
  litNames.add(name)
  lits.set(key, name)
  return `lit::${name}`
}

const isInt = (ast) => ast._tag === "Number" && (ast.checks ?? []).some((c) => c.annotations?.expected === "an integer")
function stripUndefined(ast) {
  if (ast._tag === "Union") {
    const types = ast.types.filter((t) => t._tag !== "Undefined")
    if (types.length !== ast.types.length) return types.length === 1 ? types[0] : { ...ast, _tag: "Union", types, _stripped: ast }
  }
  return ast
}
function isNullable(ast) {
  return ast._tag === "Union" && ast.types.some((t) => t._tag === "Null" || isNullable(t))
}
// A nullable union without its null: the T of Option<T>.
function withoutNull(ast) {
  const types = []
  for (const t of ast.types) {
    if (t._tag === "Null") continue
    if (t._tag === "Union" && isNullable(t) && !named.has(identity(t))) {
      const inner = withoutNull(t)
      types.push(...(inner._tag === "Union" && !named.has(identity(inner)) ? inner.types : [inner]))
    } else types.push(t)
  }
  return types.length === 1 ? types[0] : { _tag: "Union", types, _synthetic: true, annotations: ast.annotations }
}

// The Rust type of `ast` in `mod`, defining what it needs. `hint` names an anonymous type.
function rty(ast, mod, hint) {
  ast = stripUndefined(ast)
  const id = identity(ast)
  if (id && named.has(id)) {
    const n = named.get(id)
    if (n.pending) defineNamed(n)
    return ref(n, mod)
  }
  if (isError(ast)) return "crate::errors::RpcError"
  switch (ast._tag) {
    case "String":
    case "TemplateLiteral":
      return "String"
    case "Number":
      return isInt(ast) ? "i64" : "f64"
    case "Boolean":
      return "bool"
    case "Unknown":
    case "Any":
    case "ObjectKeyword":
      return "Value"
    case "Void":
    case "Undefined":
    case "Null":
      return "()"
    case "Literal":
      mod.literalUse = true
      return literalType(ast.literal)
    case "Declaration":
      return rty(SchemaAST.toEncoded(ast), mod, hint)
    case "Suspend":
      return `Box<${rty(ast.thunk(), mod, hint)}>`
    case "Arrays": {
      if (ast.elements.length === 0 && ast.rest.length === 1) return `Vec<${rty(ast.rest[0], mod, hint + "Item")}>`
      if (ast.elements.length === 1 && ast.rest.length === 1) return `Vec<${rty(ast.rest[0], mod, hint + "Item")}>`
      if (ast.rest.length === 0) return `(${ast.elements.map((e, i) => rty(e, mod, hint + i)).join(", ")},)`
      throw new Error(`${hint}: an array of ${ast.elements.length} elements and a rest`)
    }
    case "Objects": {
      if (ast.propertySignatures.length === 0 && ast.indexSignatures.length === 1) {
        const ix = ast.indexSignatures[0]
        return `IndexMap<String, ${rty(ix.type, mod, hint + "Value")}>`
      }
      return anonymous(ast, mod, hint, () => defineStruct(ast, mod, hint))
    }
    case "Union": {
      if (isNullable(ast)) return `Option<${rty(withoutNull(ast), mod, hint)}>`
      const types = ast.types
      if (types.length === 1) return rty(types[0], mod, hint)
      return anonymous(ast, mod, hint, (name) => defineUnion(ast, mod, name))
    }
    default:
      throw new Error(`${hint}: no Rust type for ${ast._tag}`)
  }
}

const anonymousNames = new Map()
function anonymous(ast, mod, hint, define) {
  const id = identity(ast) ?? ast
  const key = ast._synthetic ? null : id
  if (key && anonymousNames.has(key)) return ref(anonymousNames.get(key), mod)
  const name = claim(mod, hint)
  const entry = { name, mod }
  if (key) anonymousNames.set(key, entry)
  define(name)
  return ref(entry, mod)
}
// A struct or union defined from a name already claimed.
function defineStruct(ast, mod, name) {
  emitStruct(ast, mod, mod.names.has(name) ? name : claim(mod, name), "")
}

function ref(entry, mod) {
  if (entry.mod === mod) return entry.name
  if (!entry.mod.isRpc && !mod.isRpc) return entry.name // the contracts share one namespace
  if (!entry.mod.isRpc) return `crate::contracts::${entry.name}` // in an rpc module, a method may have a type's name
  return `${entry.mod.rustPath}::${entry.name}`
}

function defineNamed(n) {
  n.pending = false
  const { ast, mod, name } = n
  const doc = mod.docs.get(n.tsName ?? name) ?? mod.docs.get(name.replace(/Type\d*$|\d+$/, ""))
  const a = stripUndefined(ast)
  if (a._tag === "Objects" && !(a.propertySignatures.length === 0 && a.indexSignatures.length === 1)) return emitStruct(a, mod, name, doc)
  if (a._tag === "Union" && !isNullable(a) && a.types.length > 1) return defineUnion(a, mod, name, doc)
  // Anything else is an alias of its structure.
  const saved = named.get(identity(ast))
  named.delete(identity(ast))
  const ty = rty(ast, mod, name)
  named.set(identity(ast), saved)
  mod.items.push(`${rustDoc(doc)}pub type ${name} = ${ty};\n`)
}

// ---- structs ---------------------------------------------------------------------------------------------------

// How a field holding `ty` is written, beyond serde's default: f64s as JavaScript does.
function numberWith(ty) {
  const m = {
    f64: "crate::json::js_number",
    "Option<f64>": "crate::json::js_number::option",
    "Option<Option<f64>>": "crate::json::js_number::nullable",
    "Vec<f64>": "crate::json::js_number::vec",
  }
  if (ty in m) return m[ty]
  if (/\bf64\b/.test(ty)) throw new Error(`no js_number writer for ${ty}`)
  return null
}

function fieldLines(ast, mod, owner, indent, pub) {
  const lines = []
  const used = new Set()
  for (const p of ast.propertySignatures) {
    const tsName = String(p.name)
    let ident = rustIdent(tsName)
    while (used.has(ident)) ident += "_"
    used.add(ident)
    const optional = !!p.type.context?.isOptional
    const t = stripUndefined(p.type)
    const nullable = isNullable(t)
    let ty = rty(t, mod, owner + pascal(tsName))
    const attrs = []
    if (ident.replace(/^r#/, "") !== tsName) attrs.push(`rename = "${tsName}"`)
    if (optional) {
      ty = `Option<${ty}>`
      attrs.push("default", `skip_serializing_if = "Option::is_none"`)
      if (nullable && !numberWith(ty)) attrs.push(`deserialize_with = "crate::json::nullable::deserialize"`)
      // An optional Unknown that came as null is null, not absent.
      else if (ty === "Option<Value>") attrs.push(`deserialize_with = "crate::json::present"`)
    }
    const w = numberWith(ty)
    if (w) attrs.push(`with = "${w}"`)
    // A required NullOr: the key must be there, as Effect has it (serde would read a missing Option as None).
    else if (!optional && nullable) attrs.push(`deserialize_with = "crate::json::required"`)
    // Schema.NonEmptyArray: an empty list doesn't read.
    else if (t._tag === "Arrays" && t.elements.length === 1 && t.rest.length === 1)
      attrs.push(`deserialize_with = "crate::json::${optional ? "non_empty_option" : "non_empty"}"`)
    const doc = fieldDoc(mod, owner, tsName)
    lines.push(`${doc ? rustDoc(doc, indent) : ""}${attrs.length ? `${indent}#[serde(${attrs.join(", ")})]\n` : ""}${indent}${pub}${ident}: ${ty},`)
  }
  for (const ix of ast.indexSignatures) {
    const ty = rty(ix.type, mod, owner + "Rest")
    let ident = used.has("rest") ? "extra" : "rest"
    lines.push(
      `${indent}/// The keys the schema doesn't name, kept in their order.\n${indent}#[serde(flatten)]\n${indent}${pub}${ident}: IndexMap<String, ${ty}>,`,
    )
  }
  return lines
}

// A field's doc: the `/** … */` right before `name:` in the source of its owner's export, when there is one.
function fieldDoc(mod, owner, name) {
  const start = mod.source.search(new RegExp(`export (?:const|class) ${owner}\\b`))
  if (start < 0) return null
  const end = mod.source.indexOf("\nexport ", start + 1)
  const text = mod.source.slice(start, end < 0 ? undefined : end)
  const re = new RegExp(`(\\/\\*\\*(?:(?!\\*\\/)[\\s\\S])*\\*\\/)\\s*${name}:`)
  const m = text.match(re)
  return m ? cleanDoc(m[1]) : null
}

function emitStruct(ast, mod, name, doc) {
  const slot = mod.items.length
  mod.items.push(null)
  const lines = fieldLines(ast, mod, name, "    ", "pub ")
  if (ast.indexSignatures.length && ast.propertySignatures.length) {
    // Named fields and rest keys: JavaScript writes an object's integer keys ("0", "1"…) before its others, whatever
    // order they were set in, so a rest key "0" comes before the named fields. Serde's derive (as `Self::serialize`)
    // writes the fields and the rest; the Serialize impl puts the keys in JavaScript's order.
    mod.items[slot] =
      `${rustDoc(doc)}#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]\n#[serde(remote = "Self")]\npub struct ${name} {\n${lines.join("\n")}\n}\n
impl Serialize for ${name} {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let value = ${name}::serialize(self, serde_json::value::Serializer).map_err(serde::ser::Error::custom)?;
        crate::json::js_key_order(value).serialize(s)
    }
}

impl<'de> Deserialize<'de> for ${name} {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        ${name}::deserialize(d)
    }
}
`
    return
  }
  const derive = "#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]"
  mod.items[slot] = `${rustDoc(doc)}${derive}\npub struct ${name} {\n${lines.join("\n")}\n}\n`
}

// ---- unions ----------------------------------------------------------------------------------------------------

// The members of a union, nested anonymous unions flattened.
function members(ast) {
  const out = []
  for (const t0 of ast.types) {
    const t = stripUndefined(t0)
    if (t._tag === "Union" && !named.has(identity(t)) && !isNullable(t)) out.push(...members(t))
    else out.push(t)
  }
  return out
}
const objectOf = (t) => (t._tag === "Declaration" ? SchemaAST.toEncoded(t) : t)
const literalOf = (t) => (t && t._tag === "Literal" && !t.context?.isOptional ? t.literal : undefined)

// The field that tells a union's members apart, and each member's values of it.
function discriminator(ms) {
  const objs = ms.map(objectOf)
  if (!objs.every((o) => o._tag === "Objects" || o._tag === "Union")) return null
  const tagsOf = (o, field) => {
    if (o._tag === "Union") {
      const all = members(o)
        .map(objectOf)
        .map((m) => tagsOf(m, field))
      return all.every(Boolean) ? all.flat() : null
    }
    if (o._tag !== "Objects") return null
    const p = o.propertySignatures.find((p) => String(p.name) === field)
    const v = literalOf(p?.type)
    if (typeof v === "string" || typeof v === "boolean") return [v]
    const lits = p && p.type._tag === "Union" && !p.type.context?.isOptional && p.type.types.every((t) => typeof literalOf(t) === "string")
    return lits ? p.type.types.map(literalOf) : null
  }
  const first = objs.find((o) => o._tag === "Objects")
  const candidates = ["_tag", "type", "kind", ...(first ? first.propertySignatures.map((p) => String(p.name)) : [])]
  for (const field of candidates) {
    const tags = objs.map((o) => tagsOf(o, field))
    if (!tags.every(Boolean)) continue
    const flat = tags.flat()
    if (new Set(flat).size !== flat.length) continue
    const bool = flat.every((t) => typeof t === "boolean")
    if (!bool && !flat.every((t) => typeof t === "string")) continue
    return { field, tags, bool }
  }
  return null
}

function defineUnion(ast, mod, name, doc) {
  const ms = members(ast)
  // Literals: an enum of unit variants.
  if (ms.every((m) => typeof literalOf(m) === "string")) return emitEnum(ms.map(literalOf), mod, name, doc)
  const slot = mod.items.length
  mod.items.push(null)
  const d = discriminator(ms)
  const inline = ms.every((m) => m._tag === "Objects" && !named.has(identity(m)))
  if (d && !d.bool && inline && ms.every((m) => String(m.propertySignatures[0]?.name) === d.field)) {
    // Internally tagged: the tag first, then the member's fields.
    const variants = ms.map((m, i) => {
      const tag = d.tags[i][0]
      const vname = pascal(tag)
      const rest = { ...m, propertySignatures: m.propertySignatures.slice(1), indexSignatures: m.indexSignatures }
      const lines = fieldLines(rest, mod, name + vname, "        ", "")
      const rename = vname !== tag ? `    #[serde(rename = "${tag}")]\n` : ""
      return lines.length ? `${rename}    ${vname} {\n${lines.join("\n")}\n    },` : `${rename}    ${vname},`
    })
    mod.items[slot] =
      `${rustDoc(doc)}#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]\n#[serde(tag = "${d.field}")]\npub enum ${name} {\n${variants.join("\n")}\n}\n`
    return
  }
  const variantNames = new Set()
  const vname = (want) => {
    let n = want
    let i = 2
    while (variantNames.has(n)) n = want + i++
    variantNames.add(n)
    return n
  }
  // Members told apart by no one field: each named by its last single literal, when those differ.
  const lastOf = (m) => {
    const o = objectOf(m)
    if (o._tag !== "Objects") return undefined
    const ls = o.propertySignatures.map((p) => literalOf(p.type)).filter((v) => typeof v === "string")
    return ls.at(-1)
  }
  let lastLiterals = ms.map(lastOf)
  if (lastLiterals.some((l) => l === undefined) || new Set(lastLiterals).size !== lastLiterals.length) lastLiterals = ms.map(() => undefined)
  const variants = ms.map((m, i) => {
    let want
    if (d && d.bool) want = d.tags[i][0] ? pascal(d.field) : "Not" + pascal(d.field)
    else if (d && d.tags[i].length === 1) want = pascal(d.tags[i][0])
    else if (named.has(identity(m))) want = named.get(identity(m)).name
    else if (lastLiterals[i] !== undefined) want = pascal(lastLiterals[i])
    else if (typeof literalOf(m) !== "undefined") want = pascal(String(literalOf(m)))
    else
      want =
        { String: "String", Number: isInt(m) ? "Int" : "Number", Boolean: "Bool", Arrays: "List", Objects: "Object", Unknown: "Unknown" }[m._tag] ?? "V" + i
    const v = vname(want)
    const ty = rty(m, mod, name + v)
    const w = numberWith(ty)
    return { v, ty, w, tags: d?.tags[i] }
  })
  const body = variants.map(({ v, ty, w }) => `    ${v}(${w ? `#[serde(with = "${w}")] ` : ""}${ty}),`).join("\n")
  if (d && d.bool) {
    // Told apart by a boolean literal (`ok: true` against `ok: false`).
    const arms = variants.map(({ v, tags }) => `            Some(${tags[0]}) => serde_json::from_value(value).map(${name}::${v}),`).join("\n")
    const both = new Set(variants.map((x) => x.tags[0])).size === 2
    const other = both
      ? ""
      : `            Some(other) => return Err(serde::de::Error::invalid_value(serde::de::Unexpected::Bool(other), &"${variants[0].tags[0]}")),\n`
    mod.items[slot] = `${rustDoc(doc)}#[derive(Debug, Clone, PartialEq, Serialize)]\n#[serde(untagged)]\npub enum ${name} {\n${body}\n}\n
impl<'de> Deserialize<'de> for ${name} {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(d)?;
        match value.get(${JSON.stringify(d.field)}).and_then(Value::as_bool) {
${arms}
${other}            None => return Err(serde::de::Error::missing_field(${JSON.stringify(d.field)})),
        }
        .map_err(serde::de::Error::custom)
    }
}
`
    return
  }
  if (d) {
    // Decoded by the value of its tag field, so a member's own errors are the ones reported.
    const arms = variants
      .map(({ v, tags }) => `            Some(${tags.map((t) => JSON.stringify(t)).join(" | ")}) => serde_json::from_value(value).map(${name}::${v}),`)
      .join("\n")
    mod.items[slot] = `${rustDoc(doc)}#[derive(Debug, Clone, PartialEq, Serialize)]\n#[serde(untagged)]\npub enum ${name} {\n${body}\n}\n
impl<'de> Deserialize<'de> for ${name} {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(d)?;
        let tag = value.get(${JSON.stringify(d.field)}).and_then(Value::as_str).map(str::to_owned);
        match tag.as_deref() {
${arms}
            Some(other) => return Err(serde::de::Error::unknown_variant(other, &[${variants
              .flatMap((x) => x.tags)
              .map((t) => JSON.stringify(t))
              .join(", ")}])),
            None => return Err(serde::de::Error::missing_field(${JSON.stringify(d.field)})),
        }
        .map_err(serde::de::Error::custom)
    }
}
`
    return
  }
  mod.items[slot] = `${rustDoc(doc)}#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]\n#[serde(untagged)]\npub enum ${name} {\n${body}\n}\n`
}

function emitEnum(values, mod, name, doc) {
  const used = new Set()
  const vs = values.map((v) => {
    let n = pascal(v)
    while (used.has(n)) n += "_"
    used.add(n)
    return [n, v]
  })
  const variants = vs.map(([n, v]) => `    #[serde(rename = ${JSON.stringify(v)})]\n    ${n},`).join("\n")
  const arms = vs.map(([n, v]) => `            ${name}::${n} => ${JSON.stringify(v)},`).join("\n")
  const parse = vs.map(([n, v]) => `            ${JSON.stringify(v)} => Some(${name}::${n}),`).join("\n")
  mod.items.push(`${rustDoc(doc)}#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ${name} {
${variants}
}

impl ${name} {
    /// Every value, in the contract's order.
    pub const ALL: [${name}; ${vs.length}] = [${vs.map(([n]) => `${name}::${n}`).join(", ")}];

    pub fn as_str(self) -> &'static str {
        match self {
${arms}
        }
    }

    pub fn parse(text: &str) -> Option<${name}> {
        match text {
${parse}
            _ => None,
        }
    }
}

impl std::fmt::Display for ${name} {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}
`)
}

// ---- constants -------------------------------------------------------------------------------------------------

function constant(mod, name, value) {
  const doc = mod.docs.get(name)
  const cname = name === name.toUpperCase() ? name : snake(name).toUpperCase()
  if (typeof value === "string") return `${rustDoc(doc)}pub const ${cname}: &str = ${JSON.stringify(value)};\n`
  if (typeof value === "number") {
    if (Number.isInteger(value)) return `${rustDoc(doc)}pub const ${cname}: i64 = ${value};\n`
    return `${rustDoc(doc)}pub const ${cname}: f64 = ${value};\n`
  }
  const list = value instanceof Set ? [...value] : Array.isArray(value) ? value : null
  if (list && list.every((v) => typeof v === "string"))
    return `${rustDoc(doc)}pub const ${cname}: &[&str] = &[${list.map((v) => JSON.stringify(v)).join(", ")}];\n`
  return null
}

// ---- the contracts' modules ------------------------------------------------------------------------------------

const registry = [] // [fixture name, rust path, ts module, ts export or rpc path]
for (const mod of modules) {
  for (const [name, value] of exportsOf.get(mod)) {
    if (Schema.isSchema(value)) {
      const ast = value.ast
      if (isError(ast)) continue
      const id = identity(ast)
      const n = id && named.get(id)
      if (n && n.mod === mod && n.ast === ast) {
        n.tsName = name
        if (n.pending) defineNamed(n)
        registry.push({ name: `${mod.rel}.${name}`, rust: `${mod.rustPath}::${n.name}`, module: mod.rel, export: name })
      } else if (n) {
        // Another name for a schema already named: an alias.
        const alias = claim(mod, name)
        mod.items.push(`${rustDoc(mod.docs.get(name))}pub type ${alias} = ${ref(n, mod)};\n`)
      } else {
        const alias = claim(mod, name)
        const ty = rty(ast, mod, alias)
        if (ty !== alias) mod.items.push(`${rustDoc(mod.docs.get(name))}pub type ${alias} = ${ty};\n`)
        registry.push({ name: `${mod.rel}.${name}`, rust: `${mod.rustPath}::${alias}`, module: mod.rel, export: name })
      }
    } else if (!(value && value.requests instanceof Map) && typeof value !== "function") {
      const c = constant(mod, name, value)
      if (c) mod.items.push(c)
    }
  }
}

// ---- the errors ------------------------------------------------------------------------------------------------

{
  const mod = modules.find((m) => m.rel === "errors")
  errorDefs.sort((a, b) => (a.mod === mod ? 0 : 1) - (b.mod === mod ? 0 : 1))
  const variants = errorDefs.map(({ mod: from, name, ast, tag }) => {
    const enc = SchemaAST.toEncoded(ast)
    const rest = { ...enc, propertySignatures: enc.propertySignatures.filter((p) => p.name !== "_tag") }
    const lines = fieldLines(rest, mod, tag, "        ", "")
    const doc = from.docs.get(name)
    return `${rustDoc(doc, "    ")}    ${tag} {${lines.length ? "\n" + lines.join("\n") + "\n    " : ""}},`
  })
  mod.items.push(
    `/// Every error that crosses the wire (packages/contracts/src/errors.ts and the TaggedErrors of plugin.ts and link.ts),\n/// as Effect's \`Schema.TaggedError\` encodes it: \`_tag\` first, then the fields in the schema's order.\n#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]\n#[serde(tag = "_tag")]\npub enum RpcError {\n${variants.join("\n")}\n}\n\nimpl RpcError {\n    /// Every tag, in the contract's order.\n    pub const TAGS: [&'static str; ${errorDefs.length}] = [${errorDefs.map((e) => JSON.stringify(e.tag)).join(", ")}];\n\n    /// Its \`_tag\`.\n    pub fn tag(&self) -> &'static str {\n        match self {\n${errorDefs.map((e) => `            RpcError::${e.tag} { .. } => ${JSON.stringify(e.tag)},`).join("\n")}\n        }\n    }\n}\n`,
  )
  for (const e of errorDefs) registry.push({ name: `${e.mod.rel}.${e.name}`, rust: "crate::errors::RpcError", module: e.mod.rel, export: e.name })
}

// ---- the RPC groups --------------------------------------------------------------------------------------------

function errorList(ast) {
  if (!ast || ast._tag === "Never") return []
  if (ast._tag === "Union") return ast.types.flatMap(errorList)
  if (isError(ast)) return [tagOfError(ast)]
  throw new Error(`an error that isn't a contract's: ${ast._tag} ${JSON.stringify(ast.annotations?.identifier)} ${tagOfError(ast)}`)
}
function rpcDocs(source) {
  const docs = new Map()
  const re = /(\/\*\*(?:(?!\*\/)[\s\S])*\*\/)\s*Rpc\.make\("([^"]+)"/g
  for (const m of source.matchAll(re)) docs.set(m[2], cleanDoc(m[1]))
  const re2 = /\/\/ ([^\n]+)\n\s*Rpc\.make\("([^"]+)"/g
  for (const m of source.matchAll(re2)) if (!docs.has(m[2])) docs.set(m[2], m[1])
  return docs
}
const { Context } = await import(pathToFileURL(E + "index.js").href)
const { RequiredScope } = await import(pathToFileURL(join(contracts, "session.ts")).href)
const scopeOf = (rpc) => Context.get(rpc.annotations, RequiredScope)

const methods = [] // the table, as TS has it
const seenTags = new Set()
const rpcMods = new Map()
// A tag belongs to the smallest group that has it: `HostRpcs` and `PeerRpcs` only merge the groups of the other files.
const byGroup = [...groups].sort((a, b) => a.group.requests.size - b.group.requests.size)
const groupOf = new Map()
for (const g of byGroup) for (const tag of g.group.requests.keys()) if (!groupOf.has(tag)) groupOf.set(tag, g)
for (const { mod, name: groupName, group } of groups) {
  const docs = rpcDocs(mod.source)
  const tags = [...group.requests.keys()]
  const prefixes = new Set([...groupOf].filter(([, g]) => g.mod === mod).map(([t]) => t.split(".")[0]))
  const strip = prefixes.size === 1
  const auth = [...group.requests.values()].some((r) => [...(r.middlewares ?? [])].some((m) => m.key === "@huntaway/contracts/session/Auth"))
  if (!tags.some((t) => groupOf.get(t).group === group)) continue
  if (!rpcMods.has(mod)) rpcMods.set(mod, [])
  for (const tag of tags) {
    if (groupOf.get(tag).group !== group || seenTags.has(tag)) continue
    seenTags.add(tag)
    const rpc = group.requests.get(tag)
    const short = pascal(strip ? tag.split(".").slice(1).join(".") : tag)
    const mname = claim(mod, short)
    const stream = RpcSchema.isStreamSchema(rpc.successSchema)
    const ss = stream ? RpcSchema.getStreamSchemas(rpc.successSchema).value : null
    const successAst = stream ? ss.success.ast : rpc.successSchema.ast
    const errors = [...errorList(rpc.errorSchema.ast), ...(stream ? errorList(ss.error.ast) : [])]
    const payloadTy = rty(rpc.payloadSchema.ast, mod, mname + "Payload")
    const successTy = rty(successAst, mod, mname + "Success")
    const scope = scopeOf(rpc)
    const hasAuth = [...(rpc.middlewares ?? [])].some((m) => m.key === "@huntaway/contracts/session/Auth")
    const doc = docs.get(tag)
    rpcMods.get(mod).push({ tag, mname, payloadTy, successTy, stream, errors, scope, auth: hasAuth, group: groupName, doc })
    methods.push({ tag, group: groupName, scope, stream, errors, auth: hasAuth })
    registry.push({ name: `${tag}#payload`, rust: payloadTy === "()" ? "()" : qualify(payloadTy, mod), module: mod.rel, rpc: tag, side: "payload" })
    registry.push({ name: `${tag}#success`, rust: successTy === "()" ? "()" : qualify(successTy, mod), module: mod.rel, rpc: tag, side: "success" })
  }
  void auth
}
function qualify(ty, mod) {
  // A type as the tests name it: the module's own names with its path, the rest as they are (contracts' are re-exported
  // at crate::contracts).
  return ty.replace(/(?<!::)\b([A-Z][A-Za-z0-9]*)\b/g, (m) => {
    if (["Vec", "Option", "IndexMap", "String", "Value", "Box"].includes(m)) return m
    if (mod.names.has(m)) return `${mod.rustPath}::${m}`
    if (globalNames.has(m)) return `crate::contracts::${m}`
    return m
  })
}

// ---- writing ---------------------------------------------------------------------------------------------------

const HEADER = "// @generated by rust/protocol/scripts/gen.mjs from packages/contracts: do not edit, run the script.\n"
const outputs = new Map()
const { spawnSync } = await import("node:child_process")
// Every Rust file as rust/'s toolchain's rustfmt writes it, so that `cargo fmt` there leaves them be.
const rustfmt = (text, path) => {
  const r = spawnSync("rustfmt", ["--edition", "2024", "--emit", "stdout", "--quiet"], {
    input: text,
    encoding: "utf8",
    cwd: join(root, "rust"),
    maxBuffer: 1 << 28,
  })
  if (r.status !== 0) throw new Error(`rustfmt failed on ${path}:\n${r.stderr}`)
  return r.stdout
}
const write = (path, text) => outputs.set(join(root, path), path.endsWith(".rs") ? rustfmt(text, path) : text)

function moduleText(mod, extra = "") {
  const uses = [
    "#![allow(clippy::all, unused_imports)]",
    "",
    `//! ${mod.isRpc ? "The RPC group" : "The contract types"} of packages/contracts/src/${mod.rel}.ts.`,
    "",
    "use indexmap::IndexMap;",
    "use serde::{Deserialize, Serialize};",
    "use serde_json::Value;",
    "",
  ]
  uses.push(mod.isRpc ? "use crate::contracts::lit;" : "use crate::contracts::*;")
  if (mod.isRpc) uses.push("use crate::rpc::{Method, MethodInfo};", "use crate::session::Scope;")
  return HEADER + uses.join("\n") + "\n\n" + mod.items.filter(Boolean).join("\n") + extra
}

// contracts/**: one file per TS module, a mod.rs per folder.
const tree = new Map() // folder parts joined → Set of child names
const add = (parts, child) => {
  const k = parts.join("/")
  if (!tree.has(k)) tree.set(k, new Set())
  tree.get(k).add(child)
}
for (const mod of modules.filter((m) => !m.isRpc && m.items.some(Boolean))) {
  const parts = mod.rustParts
  for (let i = 0; i < parts.length; i++) add(parts.slice(0, i), parts[i] + (i < parts.length - 1 ? "/" : ""))
  write(`rust/protocol/src/contracts/${parts.join("/")}.rs`, moduleText(mod))
}
for (const [folder, children] of tree) {
  const names = [...children].sort()
  const lines = names.map((c) => `pub mod ${c.replace("/", "")};`)
  const globs = names.map((c) => `pub use ${c.replace("/", "")}::*;`)
  let text = HEADER
  if (folder === "") {
    text += `//! The contract's types (packages/contracts/src), generated: one module per TypeScript file, every name also here.\n\n#![allow(clippy::all, ambiguous_glob_reexports)]\n\npub mod lit;\n`
  } else text += `#![allow(ambiguous_glob_reexports)]\n\n`
  text += lines.join("\n") + "\n\n" + globs.join("\n") + "\n"
  write(`rust/protocol/src/contracts/${folder ? folder + ".rs" : "mod.rs"}`, text)
}
// lit.rs
write(
  "rust/protocol/src/contracts/lit.rs",
  HEADER +
    `//! The single literals of the contract (\`Schema.Literal("task")\`): each a zero-sized type that writes its value and\n//! reads only it.\n\n` +
    [...lits.entries()]
      .map(([key, name]) => {
        const [kind, ...rest] = key.split(":")
        const v = rest.join(":")
        const lit = kind === "string" ? JSON.stringify(v) : v
        return `crate::literal!(${name}, ${kind === "string" ? "str" : kind === "number" ? (Number.isInteger(Number(v)) ? "i64" : "f64") : "bool"}, ${lit});`
      })
      .join("\n") +
    "\n",
)

// rpc/<file>.rs
const SCOPES = { read: "Read", operate: "Operate", git: "Git", terminal: "Terminal", settings: "Settings", admin: "Admin", link: "Link" }
for (const [mod, ms] of rpcMods) {
  let extra = "\n// ---- the methods ----\n\n"
  for (const m of ms) {
    extra += `${rustDoc(m.doc ?? `\`${m.tag}\`.`)}pub struct ${m.mname};

impl Method for ${m.mname} {
    const TAG: &'static str = ${JSON.stringify(m.tag)};
    const GROUP: &'static str = ${JSON.stringify(m.group)};
    const SCOPE: Option<Scope> = ${m.scope ? `Some(Scope::${SCOPES[m.scope]})` : "None"};
    const AUTH: bool = ${m.auth};
    const STREAM: bool = ${m.stream};
    const ERRORS: &'static [&'static str] = &[${m.errors.map((e) => JSON.stringify(e)).join(", ")}];
    type Payload = ${m.payloadTy};
    type Success = ${m.successTy};
}

`
  }
  extra += `/// Every method of this file, in the contract's order.\npub const METHODS: &[MethodInfo] = &[${ms.map((m) => `${m.mname}::INFO`).join(", ")}];\n\n`
  extra += `/// A request of this file's methods, its payload decoded.\n#[derive(Debug, Clone, PartialEq)]\npub enum Request {\n${ms.map((m) => `    ${m.mname}(${m.payloadTy}),`).join("\n")}\n}\n\n`
  extra += `impl Request {
    /// The request for \`tag\` with \`payload\`, if \`tag\` is one of this file's methods.
    pub fn decode(tag: &str, payload: Value) -> Option<Result<Request, serde_json::Error>> {
        Some(match tag {
${ms.map((m) => `            ${JSON.stringify(m.tag)} => serde_json::from_value(payload).map(Request::${m.mname}),`).join("\n")}
            _ => return None,
        })
    }

    pub fn tag(&self) -> &'static str {
        match self {
${ms.map((m) => `            Request::${m.mname}(_) => ${m.mname}::TAG,`).join("\n")}
        }
    }
}
`
  write(`rust/protocol/src/rpc/${mod.rustParts.join("/")}.rs`, moduleText(mod, extra))
}
// rpc/catalog.rs
const rpcFiles = [...rpcMods.keys()]
write(
  "rust/protocol/src/rpc/catalog.rs",
  HEADER +
    `//! Every method of the contract (packages/contracts/src/rpc), in the order of its files and groups.\n\nuse super::MethodInfo;\n\n/// The ${methods.length} methods.\npub const METHODS: &[&[MethodInfo]] = &[\n${rpcFiles.map((m) => `    super::${m.rustParts.join("::")}::METHODS,`).join("\n")}\n];\n\n/// The files of the groups, as Rust modules.\npub const MODULES: &[&str] = &[${rpcFiles.map((m) => JSON.stringify(m.rustParts.join("::"))).join(", ")}];\n`,
)
// The \`pub mod\` lines of rpc/mod.rs, between its markers.
{
  const path = join(root, "rust/protocol/src/rpc/mod.rs")
  const text = readFileSync(path, "utf8")
  const begin = "// @generated modules begin\n"
  const end = "// @generated modules end\n"
  const i = text.indexOf(begin)
  const j = text.indexOf(end)
  if (i < 0 || j < 0) throw new Error("rpc/mod.rs has no generated-modules markers")
  const lines = ["pub mod catalog;", ...rpcFiles.map((m) => `pub mod ${m.rustParts.join("::")};`)].sort().join("\n") + "\n"
  write("rust/protocol/src/rpc/mod.rs", text.slice(0, i + begin.length) + lines + text.slice(j))
}

// tests/registry.rs: a fixture's name to its round trip.
write(
  "rust/protocol/tests/registry/mod.rs",
  HEADER +
    `//! A fixture's type name (\`task.Task\`, \`tasks.get#success\`) to a decode and encode through its Rust type.\n\n#![allow(clippy::all, unused_imports)]\n\nuse indexmap::IndexMap;\nuse serde_json::Value;\n\n/// Decodes \`json\` as the type named \`name\` and encodes it again; None for a name it doesn't know.\npub fn round_trip(name: &str, json: &str) -> Option<Result<String, String>> {\n    Some(match name {\n` +
    registry.map((r) => `        ${JSON.stringify(r.name)} => rt::<${r.rust.replace(/crate::/g, "huntaway_protocol::")}>(json),`).join("\n") +
    `\n        _ => return None,\n    })\n}\n\nfn rt<T: serde::Serialize + serde::de::DeserializeOwned>(json: &str) -> Result<String, String> {\n    let value: T = serde_json::from_str(json).map_err(|e| format!("decode: {e}"))?;\n    serde_json::to_string(&value).map_err(|e| format!("encode: {e}"))\n}\n\n/// Every name the registry knows.\npub const NAMES: &[&str] = &[\n${registry.map((r) => `    ${JSON.stringify(r.name)},`).join("\n")}\n];\n`,
)
write(
  "rust/protocol/tests/fixtures/types.json",
  JSON.stringify(
    registry.map(({ name, rust, module, export: e, rpc, side }) => ({ name, module, export: e, rpc, side, void: rust === "()" || undefined })),
    null,
    1,
  ) + "\n",
)
write("rust/protocol/tests/fixtures/methods.json", JSON.stringify(methods, null, 1) + "\n")

// Write, or with --check say what differs; a generated file the contracts no longer make is removed.
let stale = []
const { unlinkSync } = await import("node:fs")
const generatedFiles = (dir) =>
  readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
    e.isDirectory() ? generatedFiles(join(dir, e.name)) : e.name.endsWith(".rs") ? [join(dir, e.name)] : [],
  )
for (const dir of ["rust/protocol/src/contracts", "rust/protocol/src/rpc", "rust/protocol/tests/registry"]) {
  let files = []
  try {
    files = generatedFiles(join(root, dir))
  } catch {}
  for (const f of files) {
    if (outputs.has(f) || !readFileSync(f, "utf8").startsWith(HEADER)) continue
    if (check) stale.push(relative(root, f) + " (no longer made)")
    else unlinkSync(f)
  }
}
for (const [path, text] of outputs) {
  let old = null
  try {
    old = readFileSync(path, "utf8")
  } catch {}
  if (old === text) continue
  if (check) stale.push(relative(root, path))
  else {
    mkdirSync(dirname(path), { recursive: true })
    writeFileSync(path, text)
  }
}
if (check && stale.length) {
  console.error(`stale (run node rust/protocol/scripts/gen.mjs):\n  ${stale.join("\n  ")}`)
  process.exit(1)
}
console.error(`${registry.length} types, ${methods.length} methods, ${lits.size} literals`)
