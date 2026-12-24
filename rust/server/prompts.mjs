// Writes the prompts (apps/server/src/prompts) for the Rust server: each file's texts and functions as a module of
// src/prompts/texts.rs, and calls to try them with, with what the TypeScript answers, as src/prompts/cases.json.
//
//   node rust/server/prompts.mjs            writes them
//   node rust/server/prompts.mjs --check    exits 1 when they are out of date
//
// It knows the TypeScript that prompts are written in and no more: it says which line it can't write. A file that needs
// more is written by hand (BY_HAND, in src/prompts), and changes to it are made in both.
import { spawnSync } from "node:child_process"
import { createHash } from "node:crypto"
import { readdirSync, readFileSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import { fileURLToPath } from "node:url"

const here = (path) => fileURLToPath(new URL(path, import.meta.url))
const { parse } = createRequire(here("../../node_modules/.pnpm/node_modules/x.js"))("@babel/parser")
const DIR = here("../../apps/server/src/prompts/")
const BY_HAND = new Set(["memory", "pullRequests"])

const snake = (s) => s.replace(/([a-z0-9])([A-Z])/g, "$1_$2").toLowerCase()
const camel = (s) => s[0].toUpperCase() + s.slice(1)
const KEYWORDS = new Set(["as", "type", "match", "ref", "move", "use", "where", "in"])
// `self` can't be a name in Rust at all.
const ident = (s) => (s === "self" ? "own" : KEYWORDS.has(snake(s)) ? `r#${snake(s)}` : snake(s))
const rustText = (s) =>
  JSON.stringify(s)
    .replace(/\\u([0-9a-f]{4})/g, "\\u{$1}")
    .replaceAll("\\b", "\\u{8}")
    .replaceAll("\\f", "\\u{c}")

// --- Types

const STR = { k: "str" }
const NUM = { k: "num" }
const BOOL = { k: "bool" }
const NULL = { k: "null" }
const opt = (of) => (of.k === "opt" || of.k === "null" ? of : { k: "opt", of })
const vec = (of) => ({ k: "vec", of })
const rust = (t) => {
  if (t.k === "str") return "String"
  if (t.k === "num") return "i64"
  if (t.k === "bool") return "bool"
  if (t.k === "opt") return `Option<${rust(t.of)}>`
  if (t.k === "vec") return `Vec<${rust(t.of)}>`
  if (t.k === "tuple") return `(${t.of.map(rust).join(", ")})`
  if (t.k === "struct") return t.path
  throw new Error(`no type for ${JSON.stringify(t)}`)
}
/** A type's name wherever it is used from. */
const id = (t) => (t.k === "struct" ? `${t.home}::${t.path.split("::").at(-1)}` : t.k === "tuple" ? t.of.map(id).join() : t.of ? `${t.k} ${id(t.of)}` : t.k)
const same = (a, b) => id(a) === id(b)

// --- Files

const files = new Map()
class Unknown extends Error {}

const load = (name) => {
  if (files.has(name)) return files.get(name)
  const source = readFileSync(`${DIR}${name}.ts`, "utf8")
  const file = { name, module: snake(name), source, types: new Map(), values: new Map(), structs: [], out: [], calls: [], uses: [] }
  files.set(name, file)
  const { program } = parse(source, { sourceType: "module", plugins: ["typescript"] })
  const fail = (node, what) => {
    throw new Unknown(`${name}.ts:${node.loc.start.line}: ${what}`)
  }
  const T = {
    /** `at` names the struct that an unnamed object's type gets. */
    of(node, at) {
      if (node.type === "TSTypeAnnotation") return T.of(node.typeAnnotation, at)
      if (node.type === "TSParenthesizedType") return T.of(node.typeAnnotation, at)
      if (node.type === "TSStringKeyword") return STR
      if (node.type === "TSNumberKeyword") return NUM
      if (node.type === "TSBooleanKeyword") return BOOL
      if (node.type === "TSNullKeyword" || node.type === "TSUndefinedKeyword") return NULL
      if (node.type === "TSLiteralType") return typeof node.literal.value === "string" ? STR : fail(node, "a literal's type")
      if (node.type === "TSUnionType") {
        const several = node.types.filter((x) => x.type === "TSTypeLiteral").length > 1
        const all = node.types.map((x, i) => T.of(x, several ? `${at}${i}` : at))
        const rest = [...new Map(all.filter((x) => x.k !== "null").map((x) => [rust(x), x])).values()]
        if (rest.length !== 1) return T.kinds(node, rest, at)
        return all.some((x) => x.k === "null") ? opt(rest[0]) : rest[0]
      }
      if (node.type === "TSArrayType") return vec(T.of(node.elementType, `${at}One`))
      if (node.type === "TSTypeOperator") return T.of(node.typeAnnotation, at)
      if (node.type === "TSTupleType")
        return { k: "tuple", of: node.elementTypes.map((x, i) => T.of(x.type === "TSNamedTupleMember" ? x.elementType : x, `${at}${i}`)) }
      if (node.type === "TSTypeLiteral") return T.struct(at, node.members)
      if (node.type === "TSIndexedAccessType") {
        const from = T.of(node.objectType, at)
        return from.fields?.get(node.indexType.literal.value) ?? fail(node, "a field's type")
      }
      if (node.type === "TSTypeReference") {
        const n = node.typeName.name
        const args = (node.typeParameters ?? node.typeArguments)?.params ?? []
        if (n === "ReadonlyArray" || n === "Array") return vec(T.of(args[0], `${at}One`))
        if (!file.types.has(n) && declared.has(n)) define(declared.get(n))
        if (file.types.has(n)) return file.types.get(n)
        if (["DocumentLabel", "Status"].includes(n)) return STR
        // Of the contract: only what the prompts read of it.
        if (n === "StartFrom") return T.struct("StartFrom", null, new Map([["type", STR]]))
      }
      return fail(node, `the type ${source.slice(node.start, node.end)}`)
    },
    /** A union of objects told apart by a word is one struct with all their fields. */
    kinds(node, all, at) {
      if (!all.every((x) => x.k === "struct")) fail(node, "a union of these")
      const fields = new Map()
      for (const x of all) {
        file.structs.splice(file.structs.indexOf(x), 1)
        for (const [name, type] of x.fields) fields.set(name, all.every((y) => y.fields.has(name)) ? type : opt(type))
      }
      return T.struct(at, null, fields)
    },
    struct(name, members, fields = new Map()) {
      if (file.structs.some((s) => s.path === name)) return file.structs.find((s) => s.path === name)
      const type = { k: "struct", path: name, home: file.module, fields }
      for (const m of members ?? []) {
        const inner = T.of(m.typeAnnotation, `${name}${camel(m.key.name)}`)
        fields.set(m.key.name, m.optional ? opt(inner) : inner)
      }
      // Two unnamed objects of the same fields are one type.
      const shape = (x) => [...x.fields].map(([n, t]) => `${n} ${id(t)}`).join()
      const twin = declared.has(name) ? undefined : file.structs.find((s) => shape(s) === shape(type))
      if (twin === undefined) file.structs.push(type)
      return twin ?? type
    },
  }

  // --- Expressions: each answers its code and its type. Values are owned, and cloned where they are used.

  const scopes = [new Map()]
  const lookup = (n) => {
    for (let i = scopes.length - 1; i >= 0; i--) if (scopes[i].has(n)) return scopes[i].get(n)
    return file.values.get(n)
  }
  const bind = (n, type, code = ident(n)) => scopes.at(-1).set(n, { code, type })
  const inside = (f) => {
    scopes.push(new Map())
    try {
      return f()
    } finally {
      scopes.pop()
    }
  }

  const as = (e, type, node) => {
    const from = e.type
    if (type === null || type === undefined || same2(from, type)) return e.code
    if (type.k === "opt") return from.k === "null" ? "None" : `Some(${as(e, type.of, node)})`
    if (from.k === "opt" && same2(from.of, type)) return from.of.k === "struct" ? `${e.code}.expect("it is there")` : `${e.code}.unwrap_or_default()`
    return fail(node, `a ${JSON.stringify(from.k)} where a ${JSON.stringify(type.k)} is wanted`)
  }
  const same2 = (a, b) =>
    a.k === "null" || b.k === "null" ? a.k === b.k : a.k === "vec" && b.k === "vec" && (a.of === null || b.of === null) ? true : same(a, b)
  const bare = (t) => (t.k === "opt" ? t.of : t)

  /** What a chain of `+` or a template is made of: texts, and expressions between them. */
  const parts = (node) => {
    if (node.type === "StringLiteral") return [node.value]
    if (node.type === "ParenthesizedExpression") return parts(node.expression)
    if (node.type === "TemplateLiteral") return node.quasis.flatMap((q, i) => [q.value.cooked, ...(node.expressions[i] ? parts(node.expressions[i]) : [])])
    if (node.type === "BinaryExpression" && node.operator === "+") {
      const [a, b] = [parts(node.left), parts(node.right)]
      if (typeof a[0] === "string" || typeof b[0] === "string" || a.length > 1 || b.length > 1) return [...a, ...b]
      const e = [E.of(node.left), E.of(node.right)]
      if (e.every((x) => bare(x.type).k === "str")) return [...a, ...b]
    }
    return [node]
  }
  const text = (node) => {
    let format = ""
    const args = []
    for (const p of parts(node)) {
      if (typeof p === "string") format += p.replaceAll("{", "{{").replaceAll("}", "}}")
      else {
        const e = E.of(p)
        if (e.fixed !== undefined) format += e.fixed.replaceAll("{", "{{").replaceAll("}", "}}")
        else {
          format += "{}"
          args.push(as(e, bare(e.type), p))
        }
      }
    }
    if (args.length === 0) {
      const fixed = format.replaceAll("{{", "{").replaceAll("}}", "}")
      return { code: `${rustText(fixed)}.to_owned()`, type: STR, fixed }
    }
    return { code: `format!(${rustText(format)}, ${args.join(", ")})`, type: STR }
  }

  const E = {
    of(node, want) {
      const f = E[node.type]
      if (f === undefined) return fail(node, `a ${node.type}`)
      return f(node, want)
    },
    to: (node, type) => as(E.of(node, type), type, node),
    ParenthesizedExpression: (n, want) => E.of(n.expression, want),
    TSAsExpression: (n, want) => E.of(n.expression, want),
    StringLiteral: (n) => ({ ...text(n), fixed: n.value }),
    TemplateLiteral: (n) => text(n),
    NumericLiteral: (n) => ({ code: String(n.value), type: NUM }),
    BooleanLiteral: (n) => ({ code: String(n.value), type: BOOL }),
    NullLiteral: () => ({ code: "None", type: NULL }),
    Identifier(n) {
      if (n.name === "undefined") return { code: "None", type: NULL }
      const v = lookup(n.name) ?? fail(n, `the name ${n.name}`)
      if (v.type.k === "fn") return { code: v.code, type: v.type }
      if (v.fixed !== undefined) return { ...v, code: `${rustText(v.fixed)}.to_owned()` }
      return v.call ? v : { code: `${v.code}.clone()`, type: v.type, place: v.code }
    },
    /** Where a value is, for reading without making a copy of the whole. */
    place(node) {
      const e = E.of(node)
      return { ...e, code: e.place ?? e.code }
    },
    MemberExpression(n) {
      if (n.computed) {
        const [list, at] = [E.place(n.object), n.property]
        if (list.type.k === "map") return { code: `${list.code}(&${E.to(at, STR)})`, type: STR }
        const last = at.type === "BinaryExpression" && at.operator === "-" && at.right.value === 1 ? "last()" : null
        const which = last ?? `get(usize::try_from(${E.to(at, NUM)}).unwrap_or(usize::MAX))`
        return { code: `${list.code}.${which}.cloned()`, type: opt(list.type.of) }
      }
      const name = n.property.name
      const bytes = source.slice(n.object.start, n.object.end).match(/^new TextEncoder\(\)\.encode\((\w+)\)$/)
      if (name === "length" && bytes) return { code: `(${lookup(bytes[1]).code}.len() as i64)`, type: NUM }
      const from = E.place(n.object)
      const type = bare(from.type)
      if (name === "length") {
        if (type.k === "str") return { code: `utf16(&${from.code})`, type: NUM }
        const list = from.type.k === "opt" ? `${from.code}.iter().flatten().count()` : `${from.code}.len()`
        return { code: `(${list} as i64)`, type: NUM }
      }
      const field = type.fields?.get(name) ?? fail(n, `the field ${name}`)
      const chain = n.optional === true || from.type.k === "opt"
      if (chain && n.optional)
        return {
          code: `${from.code}.as_ref().and_then(|x| ${field.k === "opt" ? "" : "Some("}x.${ident(name)}.clone()${field.k === "opt" ? "" : ")"})`,
          type: opt(field),
        }
      const place = `${from.code}${from.type.k === "opt" ? '.as_ref().expect("it is there")' : ""}.${ident(name)}`
      return { code: `${place}.clone()`, type: field, place }
    },
    OptionalMemberExpression: (n) => E.MemberExpression(n),
    ObjectExpression(n, want) {
      const type = want === undefined || want === null ? undefined : bare(want)
      if (type?.k !== "struct") return fail(n, "an object whose type isn't said")
      const given = new Map(n.properties.map((p) => [p.key.name, p.value]))
      const fields = [...type.fields].map(([name, t]) => `${ident(name)}: ${given.has(name) ? E.to(given.get(name), t) : "None"}`)
      return { code: `${rust(type)} { ${fields.join(", ")} }`, type }
    },
    ArrayExpression(n, want) {
      if (n.elements.some((x) => x.type === "SpreadElement")) return fail(n, "a list with others in it")
      const one = want?.k === "vec" ? want.of : undefined
      if (n.elements.length === 0) return { code: "vec![]", type: want?.k === "vec" ? want : vec(null) }
      if (want?.k === "tuple") return { code: `(${n.elements.map((x, i) => E.to(x, want.of[i])).join(", ")})`, type: want }
      const all = n.elements.map((x) => E.of(x, one))
      const type = one ?? (all.some((x) => x.type.k === "null" || x.type.k === "opt") ? opt(all.map((x) => x.type).find((t) => t.k !== "null")) : all[0].type)
      return { code: `vec![${all.map((x, i) => as(x, type, n.elements[i])).join(", ")}]`, type: vec(type) }
    },
    UnaryExpression: (n) => (n.operator === "!" ? { code: `!(${truth(n.argument)})`, type: BOOL } : fail(n, `a ${n.operator}`)),
    ConditionalExpression(n, want) {
      const [a, b] = [E.of(n.consequent, want), E.of(n.alternate, want)]
      const nullable = [a, b].some((x) => x.type.k === "null" || (x.type.k === "opt" && want?.k === "opt"))
      const one = want ?? (nullable ? opt([a, b].map((x) => x.type).find((t) => t.k !== "null")) : bare(a.type))
      return { code: `(if ${truth(n.test)} { ${as(a, one, n.consequent)} } else { ${as(b, one, n.alternate)} })`, type: one }
    },
    LogicalExpression(n, want) {
      if (n.operator === "??") {
        const a = E.of(n.left)
        const b = E.of(n.right, bare(a.type))
        if (a.type.k !== "opt") return a
        return b.type.k === "opt" || b.type.k === "null"
          ? { code: `${a.code}.or_else(|| ${as(b, a.type, n.right)})`, type: a.type }
          : { code: `${a.code}.unwrap_or_else(|| ${as(b, a.type.of, n.right)})`, type: a.type.of }
      }
      return { code: `(${truth(n.left)} ${n.operator} ${truth(n.right)})`, type: BOOL }
    },
    BinaryExpression(n) {
      const op = { "===": "==", "!==": "!=", "==": "==", "!=": "!=" }[n.operator] ?? n.operator
      if (op === "+") {
        const [a, b] = [E.of(n.left), E.of(n.right)]
        if (bare(a.type).k === "num" && bare(b.type).k === "num") return { code: `(${as(a, NUM, n.left)} + ${as(b, NUM, n.right)})`, type: NUM }
        return text(n)
      }
      if (op === "-") return { code: `(${E.to(n.left, NUM)} - ${E.to(n.right, NUM)})`, type: NUM }
      // `typeof x === "string"`: that it is there.
      if (n.left.type === "UnaryExpression" && n.left.operator === "typeof") return { code: `${E.place(n.left.argument).code}.is_some()`, type: BOOL }
      const [a, b] = [E.place(n.left), E.place(n.right)]
      if (b.type.k === "null") {
        // What is never null, checked for it.
        if (a.type.k !== "opt") return { code: op === "==" ? "false" : "true", type: BOOL }
        return { code: `${a.code}.${op === "==" ? "is_none" : "is_some"}()`, type: BOOL }
      }
      if (a.type.k === "opt" || b.type.k === "opt") {
        const [x, y] = a.type.k === "opt" ? [a, b] : [b, a]
        if (["==", "!="].includes(op)) return { code: `(${x.code} ${op} ${y.type.k === "opt" ? y.code : `Some(${y.code})`})`, type: BOOL }
      }
      return { code: `(${as(a, bare(a.type), n.left)} ${op} ${as(b, bare(b.type), n.right)})`, type: BOOL }
    },
    ArrowFunctionExpression: (n) => fail(n, "a function here"),
    OptionalCallExpression: (n) => E.CallExpression(n),
    CallExpression(n, want) {
      const [f, args] = [n.callee, n.arguments]
      if (f.type === "Identifier") {
        const v = lookup(f.name)
        if (f.name === "String") return { code: `${E.to(args[0], NUM)}.to_string()`, type: STR }
        if (v?.type.k !== "fn") return fail(n, `a call of ${f.name}`)
        const given = v.type.params.map((p, i) => (args[i] === undefined ? (p.fallback ?? "None") : E.to(args[i], p.type)))
        return { code: `${v.code}(${v.type.params.map((p, i) => (p.owned ? given[i] : `&${given[i]}`)).join(", ")})`, type: v.type.result }
      }
      const name = f.property.name
      if (f.object.type === "Identifier" && f.object.name === "Array" && name === "from") {
        return { code: `${E.to(args[0], STR)}.chars().map(String::from).collect::<Vec<String>>()`, type: vec(STR) }
      }
      const on = E.place(f.object)
      const maybe = f.optional === true || (on.type.k === "opt" && f.type === "OptionalMemberExpression")
      const type = bare(on.type)
      const self = on.type.k === "opt" ? (maybe ? on.code : as({ code: on.place ? `${on.place}.clone()` : on.code, type: on.type }, type, n)) : on.code
      const own = (code) => (maybe ? { code: `${self}.clone().map(|x| ${code("x")})`, type: opt(STR) } : { code: code(self), type: STR })
      if (type.k === "str") {
        if (name === "trim") return own((x) => `${x}.trim().to_owned()`)
        if (name === "trimStart") return own((x) => `${x}.trim_start().to_owned()`)
        if (name === "trimEnd") return own((x) => `${x}.trim_end().to_owned()`)
        if (name === "replaceAll") return own((x) => `${x}.replace(&*${E.to(args[0], STR)}, &${E.to(args[1], STR)})`)
        if (name === "endsWith") return { code: `${self}.ends_with(&*${E.to(args[0], STR)})`, type: BOOL }
        if (name === "startsWith") return { code: `${self}.starts_with(&*${E.to(args[0], STR)})`, type: BOOL }
        if (name === "split" && args[0].type === "RegExpLiteral" && args[0].pattern === "\\r?\\n")
          return { code: `${self}.split('\\n').map(|l| l.strip_suffix('\\r').unwrap_or(l).to_owned()).collect::<Vec<String>>()`, type: vec(STR) }
        if (name === "split") return { code: `${self}.split(&*${E.to(args[0], STR)}).map(str::to_owned).collect::<Vec<String>>()`, type: vec(STR) }
        if (name === "slice" && args.length === 2 && args[0].value === 0 && args[1].type === "UnaryExpression")
          return { code: `drop_last(&${self}, ${args[1].argument.value})`, type: STR }
      }
      if (type.k === "vec") {
        const one = type.of
        const each = (make) =>
          inside(() => {
            const fn = args[0]
            if (fn.type === "Identifier") {
              const v = lookup(fn.name) ?? fail(n, `the name ${fn.name}`)
              return make("", "x", { code: `${v.code}(&x)`, type: v.type.result })
            }
            const [x, i] = fn.params
            const head = x === undefined ? "_" : pattern(x, one)
            if (i !== undefined) bind(i.name, NUM, `(${ident(i.name)} as i64)`)
            const body = fn.body.type === "BlockStatement" ? { block: block(fn.body) } : E.of(fn.body)
            return make(i === undefined ? "" : ".enumerate()", i === undefined ? head : `(${ident(i.name)}, ${head})`, body)
          })
        if (name === "map")
          return each((idx, head, b) => ({ code: `${self}.iter().cloned()${idx}.map(|${head}| ${as(b, b.type, n)}).collect::<Vec<_>>()`, type: vec(b.type) }))
        if (name === "filter")
          return each((_, head, b) => ({
            code: `${self}.iter().filter(|x| { let ${head} = (*x).clone(); ${b.code} }).cloned().collect::<Vec<_>>()`,
            type: b.keeps ? vec(bare(one)) : type,
          }))
        if (name === "find")
          return each((_, head, b) => ({ code: `${self}.iter().find(|x| { let ${head} = (*x).clone(); ${b.code} }).cloned()`, type: opt(one) }))
        if (name === "some" || name === "every") {
          return each((_, head, b) => ({ code: `${self}.iter().cloned().${name === "some" ? "any" : "all"}(|${head}| ${b.code})`, type: BOOL }))
        }
        if (name === "forEach")
          return each((idx, head, b) => ({ code: `for ${idx === "" ? head : head} in ${self}.iter().cloned()${idx} ${b.block}`, type: NULL, statement: true }))
        if (name === "join" && one.k === "opt")
          return { code: `${self}.iter().flatten().cloned().collect::<Vec<_>>().join(&*${E.to(args[0], STR)})`, type: STR }
        if (name === "join") return { code: `${self}.join(&*${E.to(args[0], STR)})`, type: STR }
        if (name === "includes") return { code: `${self}.contains(&${E.to(args[0], one)})`, type: BOOL }
        if (name === "push") return { code: `${self}.push(${E.to(args[0], one)})`, type: NULL }
        if (name === "pop") return { code: `${self}.pop()`, type: opt(one) }
        if (name === "reverse") return { code: `${self}.reverse()`, type: NULL }
        if (name === "slice") {
          const [a, b] = args
          if (b === undefined) return { code: `from_at(&${self}, ${E.to(a, NUM)})`, type }
          return { code: `up_to(&${self}, ${b.type === "UnaryExpression" ? `${self}.len() as i64 - ${b.argument.value}` : E.to(b, NUM)})`, type }
        }
      }
      return fail(n, `.${name} of a ${type.k}`)
    },
  }
  /** A condition: what is there for a value that may not be, and a text that isn't empty. */
  const truth = (node) => {
    if (node.type === "ParenthesizedExpression") return truth(node.expression)
    const e = E.of(node)
    if (e.type.k === "bool") return e.code
    if (e.type.k === "opt" && e.type.of.k === "bool") return `${e.code}.unwrap_or(false)`
    return fail(node, "a condition that isn't a boolean")
  }

  // --- Statements

  const pattern = (p, type) => {
    if (p.type === "Identifier") {
      bind(p.name, type)
      return ident(p.name)
    }
    if (p.type === "ArrayPattern") {
      const of = type.k === "tuple" ? type.of : fail(p, "a list taken apart")
      return `(${of.map((t, i) => (p.elements[i] ? pattern(p.elements[i], t) : "_")).join(", ")})`
    }
    if (p.type === "ObjectPattern" && type.k === "struct") {
      return `${rust(type)} { ${p.properties
        .map((x) => [ident(x.key.name), pattern(x.value, type.fields.get(x.key.name))])
        .map(([a, b]) => (a === b ? a : `${a}: ${b}`))
        .join(", ")}, .. }`
    }
    return fail(p, "a value taken apart like this")
  }
  const block = (node) => inside(() => `{ ${(node.type === "BlockStatement" ? node.body : [node]).map(statement).join("\n")} }`)
  let result = STR
  const statement = (s) => {
    switch (s.type) {
      case "ReturnStatement":
        return `return ${E.to(s.argument, result)};`
      case "ExpressionStatement": {
        const e = s.expression
        if (e.type === "AssignmentExpression") {
          const to = lookup(e.left.name)
          if (e.operator === "=") return `${to.code} = ${E.to(e.right, to.type)};`
          if (to.type.k === "num") return `${to.code} += ${E.to(e.right, NUM)};`
          return `${to.code}.push_str(&${E.to(e.right, STR)});`
        }
        const code = E.of(e)
        return code.statement ? code.code : `${code.code};`
      }
      case "BlockStatement":
        return block(s)
      case "IfStatement": {
        const test = truth(s.test)
        return `if ${test} ${block(s.consequent)}${s.alternate ? ` else ${s.alternate.type === "IfStatement" ? statement(s.alternate) : block(s.alternate)}` : ""}`
      }
      case "ForOfStatement": {
        const list = E.of(s.right)
        return inside(() => `for ${pattern(s.left.declarations[0].id, list.type.of)} in ${list.code} ${block(s.body)}`)
      }
      case "BreakStatement":
        return "break;"
      case "ContinueStatement":
        return "continue;"
      case "ForStatement": {
        // Only `for (let i = list.length - 1; i >= 0; i--)`.
        if (s.update.operator !== "--") return fail(s, "a loop like this")
        const { id, init } = s.init.declarations[0]
        const from = E.to(init, NUM)
        return inside(() => {
          bind(id.name, NUM)
          return `for ${ident(id.name)} in (0..=${from}).rev() ${block(s.body)}`
        })
      }
      case "VariableDeclaration":
        return s.declarations.map((d) => declare(d, s.kind)).join("\n")
      default:
        return fail(s, `a ${s.type}`)
    }
  }
  const declare = (d, kind) => {
    if (d.init === null) {
      const type = T.of(d.id.typeAnnotation, camel(d.id.name))
      bind(d.id.name, type)
      return `let mut ${ident(d.id.name)}: ${rust(type)};`
    }
    if (d.init.type === "ArrowFunctionExpression") {
      const { params, result: gives, body } = inside(() => lambda(d.init, d.id.name))
      const code = ident(d.id.name)
      bind(d.id.name, { k: "fn", params, result: gives })
      return `let ${code} = |${params.map(taken).join(", ")}| ${body};`
    }
    if (d.id.type === "ObjectPattern") {
      const from = E.place(d.init)
      return d.id.properties
        .map((p) => {
          const type = from.type.fields.get(p.key.name)
          bind(p.value.name, type)
          return `let ${ident(p.value.name)} = ${from.code}.${ident(p.key.name)}.clone();`
        })
        .join("\n")
    }
    if (d.id.type === "ArrayPattern") {
      const e = E.of(d.init)
      return `let ${pattern(d.id, bare(e.type))} = ${as(e, bare(e.type), d.init)};`
    }
    const said = d.id.typeAnnotation ? T.of(d.id.typeAnnotation, camel(d.id.name)) : undefined
    const e = E.of(d.init, said)
    const type = said ?? e.type
    const code = as(e, type, d.init)
    bind(d.id.name, type)
    return `let ${kind === "let" || type.k === "vec" ? "mut " : ""}${ident(d.id.name)}: ${rust(type)} = ${code};`
  }
  const taken = (p) => `${p.code}: ${p.owned ? "" : "&"}${rust(p.type)}`
  const lambda = (fn, name) => {
    const params = fn.params.map((p) => {
      const id = p.type === "AssignmentPattern" ? p.left : p
      const type = id.typeAnnotation
        ? T.of(id.typeAnnotation, fn.params.length === 1 ? camel(name) + "Facts" : `${camel(name)}${camel(id.name)}`)
        : E.of(p.right).type
      const whole = id.optional ? opt(type) : type
      const owned = whole.k === "bool" || whole.k === "num"
      bind(id.name, whole, owned ? ident(id.name) : `(*${ident(id.name)})`)
      return { code: ident(id.name), type: whole, owned, fallback: p.type === "AssignmentPattern" ? E.of(p.right).code : undefined, name: id.name }
    })
    const before = result
    const said = fn.returnType
    if (said?.typeAnnotation.type === "TSTypePredicate") result = BOOL
    else result = said ? T.of(said, camel(name) + "Told") : undefined
    let body
    if (fn.body.type === "BlockStatement") body = block(fn.body)
    else {
      const e = E.of(fn.body, result)
      result ??= bare(e.type).k === "str" ? STR : e.type
      body = `{ ${as(e, result, fn.body)} }`
    }
    const gives = result
    result = before
    return { params, result: gives, body }
  }

  /** Types may be used before they are written down. */
  const declared = new Map()
  const define = (node) => {
    const name = node.id.name
    if (!file.types.has(name)) file.types.set(name, node.type === "TSInterfaceDeclaration" ? T.struct(name, node.body.body) : T.of(node.typeAnnotation, name))
  }
  const isType = (node) => node?.type === "TSInterfaceDeclaration" || node?.type === "TSTypeAliasDeclaration"
  for (const node of program.body) {
    const d = node.declaration ?? node
    if (isType(d)) declared.set(d.id.name, d)
  }

  const top = (node, shown) => {
    if (isType(node)) define(node)
    else if (node.type === "VariableDeclaration") {
      for (const d of node.declarations) {
        const name = d.id.name
        const pub = shown ? "pub " : ""
        if (d.init.type === "ArrowFunctionExpression") {
          const { params, result: gives, body } = inside(() => lambda(d.init, name))
          const type = { k: "fn", params, result: gives }
          file.values.set(name, { code: ident(name), type, path: `super::${file.module}::${ident(name)}` })
          file.out.push(`${pub}fn ${ident(name)}(${params.map(taken).join(", ")}) -> ${rust(gives)} ${body}`)
          if (shown) file.calls.push({ name, type })
          continue
        }
        // A list or a record of texts: a function of its key.
        const init = d.init.type === "TSAsExpression" ? d.init.expression : d.init
        if (init.type === "ObjectExpression") {
          const arms = init.properties.map((p) => `${rustText(p.key.name)} => ${E.to(p.value, STR)}`)
          file.values.set(name, { code: ident(name), type: { k: "map" } })
          file.out.push(`${pub}fn ${ident(name)}(key: &str) -> String { match key { ${arms.join(", ")}, _ => String::new() } }`)
          continue
        }
        const upper = name === name.toUpperCase() ? name : snake(name).toUpperCase()
        const e = E.of(init, d.id.typeAnnotation ? T.of(d.id.typeAnnotation, name) : undefined)
        if (e.type.k === "vec") {
          const all = init.elements.map((x) => rustText(x.value))
          file.values.set(name, { code: `${upper}.map(str::to_owned).to_vec()`, type: e.type, call: true })
          file.out.push(`${pub}const ${upper}: [&str; ${all.length}] = [${all.join(", ")}];`)
        } else if (e.type.k === "num") {
          file.values.set(name, { code: upper, type: NUM, call: true })
          file.out.push(`${pub}const ${upper}: i64 = ${e.code};`)
        } else {
          if (e.fixed === undefined) return fail(d, "a text that isn't fixed")
          file.values.set(name, { code: `${upper}.to_owned()`, type: STR, call: true, fixed: e.fixed })
          file.out.push(`${pub}const ${upper}: &str = ${rustText(e.fixed)};`)
        }
      }
    } else fail(node, `a ${node.type}`)
  }
  for (const node of program.body) {
    if (node.type === "ImportDeclaration") {
      if (!node.source.value.startsWith("./")) continue
      const from = load(node.source.value.slice(2, -3))
      for (const s of node.specifiers) {
        const n = s.imported.name
        const [v, t] = [from.values.get(n), from.types.get(n)]
        if (v !== undefined) file.values.set(n, { ...v, code: v.fixed === undefined ? `super::${from.module}::${v.code}` : v.code, path: v.path })
        if (t !== undefined)
          file.types.set(n, t.k === "struct" ? { ...t, path: t.path.startsWith("super::") ? t.path : `super::${from.module}::${t.path}` } : outside(t, from))
      }
    } else if (node.type === "ExportNamedDeclaration") {
      if (node.declaration) top(node.declaration, true)
      else
        for (const s of node.specifiers) {
          const v = file.values.get(s.local.name)
          if (v) file.out.push(`pub use ${v.path ?? v.code} as ${ident(s.exported.name)};`)
        }
    } else top(node, false)
  }
  return file
}
const outside = (t, from) => {
  if (t.k === "vec" || t.k === "opt") return { ...t, of: outside(t.of, from) }
  if (t.k === "tuple") return { ...t, of: t.of.map((x) => outside(x, from)) }
  return t.k === "struct" && !t.path.startsWith("super::") ? { ...t, path: `super::${from.module}::${t.path}` } : t
}

const names = readdirSync(DIR)
  .filter((f) => f.endsWith(".ts") && !BY_HAND.has(f.slice(0, -3)))
  .map((f) => f.slice(0, -3))
for (const name of names) load(name)

// --- Calls to try them with: everything there, nothing there, and half of it

const HARD = 'a "b"…\n{c}'
const sample = (t, way, name = "") => {
  if (t.k === "str") return way === "none" ? "" : way === "half" ? name || "word" : /plan|label/i.test(name) ? "plan" : `${name} ${HARD}`
  if (t.k === "num") return way === "none" ? 0 : way === "half" ? 1 : 3
  if (t.k === "bool") return way === "all"
  if (t.k === "opt") return way === "none" ? null : sample(t.of, way, name)
  if (t.k === "vec") return way === "none" ? [] : Array.from({ length: way === "half" ? 1 : 3 }, () => sample(t.of, way, name))
  if (t.k === "tuple") return t.of.map((x, i) => sample(x, way, i === 0 ? name : "text"))
  return Object.fromEntries([...t.fields].map(([n, x]) => [n, sample(x, way, n)]))
}
/** All of it with one field turned round, for each. */
const samples = (params) => {
  const whole = ["all", "half", "none"].map((way) => params.map((p) => sample(p.type, way, p.name)))
  const turned = params.flatMap((p, i) =>
    p.type.k === "bool"
      ? whole.map((args) => args.with(i, !args[i]))
      : p.type.k === "struct"
        ? [...p.type.fields].flatMap(([n, x]) =>
            whole.slice(0, 2).map((args, w) =>
              args.with(i, {
                ...args[i],
                [n]: x.k === "bool" ? !args[i][n] : x.k === "str" ? (KINDS[n]?.[w] ?? "") : sample(x, w === 0 ? "none" : "all", n),
              }),
            ),
          )
        : [],
  )
  return [...whole, ...turned]
}
/** Words a field takes that a function asks about. */
const KINDS = { status: ["in_progress", "done"], type: ["task", "pull_request"], kind: ["branch", "elsewhere"], output: ["verdict", "text"] }

const cases = []
const tried = []
for (const name of names) {
  const file = files.get(name)
  const module = await import(`${DIR}${name}.ts`)
  for (const { name: fn, type } of file.calls) {
    const told = type.result.k === "str" ? "x" : "serde_json::to_string(&x).unwrap()"
    const args = type.params.map(
      (p, i) =>
        `${p.owned ? "" : "&"}arg::<${p.type.k === "struct" ? `texts::${file.module}::${p.type.path.replace(/^super::/, "../")}` : rustOutside(p.type, file)}>(args, ${i})`,
    )
    const to = `${file.module}::${ident(fn)}`
    tried.push(`${rustText(to)} => { let x = texts::${to}(${args.join(", ")}); ${told} }`)
    for (const args of samples(type.params)) {
      const said = module[fn](...args)
      cases.push([to, args, hash(typeof said === "string" ? said : JSON.stringify(said))])
    }
  }
}
function hash(text) {
  return createHash("sha256").update(text).digest("hex").slice(0, 16)
}
function rustOutside(t, file) {
  const full = (x) =>
    x.k === "struct"
      ? { ...x, path: x.path.startsWith("super::") ? x.path.replace("super::", "texts::") : `texts::${file.module}::${x.path}` }
      : x.k === "vec" || x.k === "opt"
        ? { ...x, of: full(x.of) }
        : x.k === "tuple"
          ? { ...x, of: x.of.map(full) }
          : x
  return rust(full(t))
}

const struct = (s) =>
  `#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]\npub struct ${s.path} { ${[...s.fields]
    .map(([n, t]) => `${ident(n).replace("r#", "") === n ? "" : `#[serde(rename = "${n}")] `}pub ${ident(n)}: ${rust(t)}`)
    .join(", ")} }`
const modules = names.map((name) => {
  const file = files.get(name)
  const body = [...file.structs.map(struct), ...file.out].join("\n\n")
  const helpers = ["utf16", "drop_last", "up_to", "from_at"].filter((h) => new RegExp(`\\b${h}\\(`).test(body))
  return `pub mod ${file.module} {\n${helpers.length > 0 ? `use super::super::{${helpers.join(", ")}};\n` : ""}${body}\n}`
})
const texts = `//! The prompts, as \`prompts.mjs\` writes them from apps/server/src/prompts: change those, not this.
// Written by a program: it copies and brackets more than a person would.
#![allow(clippy::all, unused)]

${modules.join("\n\n")}

/// Calls one by its name, for the tests.
#[cfg(test)]
pub fn call(name: &str, args: &[serde_json::Value]) -> String {
    use super::{arg, texts};
    match name { ${tried.map((t) => t.replace(/texts::(\w+)::\.\.\//g, "texts::")).join("\n")} _ => panic!("{name}") }
}
`
const formatted = spawnSync("rustfmt", ["--edition", "2024", "--config-path", here("."), "--emit", "stdout"], {
  input: texts,
  encoding: "utf8",
  maxBuffer: 1 << 28,
})
if (formatted.status !== 0) {
  writeFileSync(`${process.env.TMPDIR ?? "/tmp"}/texts.rs`, texts)
  throw new Error(formatted.stderr.slice(0, 4000))
}
const outputs = [
  [here("src/prompts/texts.rs"), formatted.stdout],
  [here("src/prompts/cases.json"), `[\n${cases.map((c) => JSON.stringify(c)).join(",\n")}\n]\n`],
]
const read = (path) => {
  try {
    return readFileSync(path, "utf8")
  } catch {
    return ""
  }
}
const stale = outputs.filter(([path, text]) => read(path) !== text)
if (process.argv.includes("--check")) {
  if (stale.length > 0) {
    console.error(`${stale.map(([path]) => path).join(" and ")} out of date: run node rust/server/prompts.mjs`)
    process.exit(1)
  }
} else for (const [path, text] of stale) writeFileSync(path, text)
