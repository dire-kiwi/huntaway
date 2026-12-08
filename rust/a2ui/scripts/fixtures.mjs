#!/usr/bin/env node
// Writes huntaway-a2ui's generated sources and golden fixtures from the TypeScript package (packages/a2ui), so the
// Rust is checked against what the TypeScript does with the same inputs:
//
//   src/fixtures/basic_catalog.json   the basic catalog's document (`basicCatalog().toJson()`)
//   src/fixtures/express_rules.md     the Express contract `rules(boardCatalogs())` gives after BOARD_RULES
//   tests/fixtures/*.json              inputs and the TypeScript's outputs (see each section below)
//
// Run from anywhere, after `pnpm install`: `node rust/a2ui/scripts/fixtures.mjs`. Offsets are written as UTF-8 byte
// offsets, as the Rust gives them (the TypeScript's are UTF-16 code units).
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs"
import { createRequire } from "node:module"
import { dirname, join } from "node:path"
import { fileURLToPath } from "node:url"

const here = dirname(fileURLToPath(import.meta.url))
const crate = join(here, "..")
const root = join(crate, "..", "..")
const pkg = join(root, "packages", "a2ui")
const require = createRequire(join(pkg, "package.json"))

const a2ui = await import(join(pkg, "src", "express.ts"))
const light = await import(join(pkg, "src", "index.ts"))
const { ExpressFormat, RendererState } = await import(require.resolve("@a2ui/agent"))
const { Catalog } = await import(require.resolve("@a2ui/web_core/catalog"))
const errors = await import(require.resolve("@a2ui/web_core/errors"))
const { MacroExpander } = await import(join(pkg, "src", "macros", "index.ts"))
const { MacroProtocolError } = await import(join(pkg, "src", "macros", "macro.ts"))
const { parse: parseYaml } = await import(require.resolve("yaml"))
const suiteMacros = await import(join(pkg, "test", "conformance", "suite-macros.ts"))

const write = (path, text) => {
  mkdirSync(dirname(path), { recursive: true })
  writeFileSync(path, text)
}
const writeJson = (name, value) => write(join(crate, "tests", "fixtures", name), `${JSON.stringify(value)}\n`)
const bytes = (text, offset) => Buffer.byteLength(text.slice(0, offset))
const plain = (v) => JSON.parse(JSON.stringify(v))

const errorOf = (e) => ({
  class:
    e instanceof MacroProtocolError
      ? "MacroProtocolError"
      : e instanceof errors.A2uiRecursionError
        ? "A2uiRecursionError"
        : e instanceof errors.A2uiCatalogError
          ? "A2uiCatalogError"
          : e instanceof errors.A2uiValidationError
            ? "A2uiValidationError"
            : e instanceof TypeError
              ? "TypeError"
              : "Error",
  message: e instanceof Error ? e.message : String(e),
})

// The generated sources.

const basicDoc = a2ui.basicCatalog().toJson()
write(join(crate, "src", "fixtures", "basic_catalog.json"), `${JSON.stringify(basicDoc, null, 1)}\n`)
const boardCatalogs = a2ui.boardCatalogs()
const rules = a2ui.rules(boardCatalogs)
const prefix = `${a2ui.BOARD_RULES}\n`
if (!rules.startsWith(prefix)) throw new Error("rules() no longer starts with BOARD_RULES")
write(join(crate, "src", "fixtures", "express_rules.md"), rules.slice(prefix.length))
writeJson("rules.json", { boardRules: a2ui.BOARD_RULES, rules, fallbackSurface: a2ui.FALLBACK_SURFACE })

// Splitting a reply, and the messages a click sends.

const texts = [
  "Just **text**.",
  "",
  "<a2ui>",
  'Pick one:\n<a2ui>\nsurface("pick")\nroot = Text("Hi")\n</a2ui>\nThanks.',
  '<a2ui>\nroot = Text("a")\n</a2ui>\nand\n<a2ui>\nroot = Text("b")\n</a2ui>',
  'Here:\n<a2ui>\nroot = Card(Text("half',
  '<a2ui>\nroot = Text("</a2ui> is the tag") # not </a2ui> here\nx = Text("""\n</a2ui>\n""")\n</a2ui>\nafter',
  'Write it like this:\n```\n<a2ui>\nroot = Text("x")\n</a2ui>\n```\n~~~md\n<a2ui>\n~~~',
  "The tag is `<a2ui>`, then the Express.",
  '```js\nconst a = "<a2ui>"\n```\n<a2ui>\nroot = Text("x")\n</a2ui>',
  '<a2ui>\nsurface("c")\nroot = Text("5" tall")\n</a2ui>\nAfter text',
  '<a2ui>\nsurface("c")\n-- say "hi\nroot = Text("x")\n</a2ui>\nAfter',
  '<a2ui>\n// a comment </a2ui>\nroot = Text("x")\n</a2ui>',
  '<a2ui>\n/* </a2ui> */ root = Text("x")\n</a2ui>\ntail',
  "<a2ui>\n/* never closed </a2ui>\n",
  "<a2ui>\n# open comment",
  '<a2ui>\nroot = Text(r"raw \\" </a2ui>")\n</a2ui>',
  '<a2ui>\nroot = Text(R"""raw\n</a2ui>\n""")\n</a2ui>\nend',
  '<a2ui>\nroot = Text(br"x") </a2ui>',
  '  <a2ui>\nroot = Text("indented")\n  </a2ui>  \nafter',
  'Before\n\n<a2ui>\n\n\nroot = Text("x")\n\n\n</a2ui>\n\nAfter\n',
  '<a2ui>root = Text("same line")</a2ui> rest\nnext',
  '<a2ui>\nroot = Text("x")\n</a2ui>',
  '<a2ui>\nroot = Text("unclosed string\n</a2ui>\r\nafter',
  '<a2ui>\nroot = Text("é ünïcödé ✓ 🎉")\n</a2ui>\nnach — 🎉',
  'Intro 🎉 ünï\n<a2ui>\nsurface("u")\nroot = Text("🎉")\n</a2ui>\nafter 🎉',
  '````\n```\n<a2ui>\n```\n````\n<a2ui>\nroot = Text("after a long fence")\n</a2ui>',
  '    ```\n<a2ui>\nroot = Text("four spaces is not a fence")\n</a2ui>',
  '~~~\n<a2ui>\n```\nstill fenced\n~~~\n<a2ui>\nroot = Text("x")\n</a2ui>',
  '```\nunclosed fence\n<a2ui>\nroot = Text("x")\n</a2ui>',
  'Text with <a2ui> mid-line\n<a2ui>\nroot = Text("x")\n</a2ui>',
  '<a2ui>\nroot = Text("x")\n</a2ui>\n\n   \n',
]
const segmentCases = texts.map((text) => ({
  text,
  segments: light.segments(text).map((s) => ({ ...s, offset: bytes(text, s.offset) })),
  hasBlock: light.hasBlock(text),
}))
const closeCases = [
  ['root = Text(r"a\\") </a2ui>', 0],
  ['x = "</a2ui>" </a2ui>', 0],
  ['a\\"b" </a2ui>', 0],
  ["x # </a2ui>\n</a2ui>", 0],
  ["abc</a2ui>", 1],
  ['"open', 0],
  ['r"raw\n" </a2ui>', 0],
  ['xr"a" </a2ui>', 0],
  ['ü r"a" </a2ui>', 0],
  ["-- comment\n-x </a2ui>", 0],
  ["/* a */ </a2ui>", 0],
  ['"""a"b""" </a2ui>', 0],
].map(([text, from]) => {
  const at = light.closeOf(text, from)
  return { text, from: bytes(text, from), close: at === -1 ? null : bytes(text, at) }
})
const action = { surfaceId: "pick", name: "choose", sourceComponentId: "b1", context: { option: "b", n: 2 } }
const a = { surfaceId: "s", name: "save", sourceComponentId: "b", context: { x: 1 } }
const b = { surfaceId: "t", name: "skip", sourceComponentId: "c", context: {} }
const unicode = {
  surfaceId: "ü",
  name: "wähle “x”",
  sourceComponentId: "",
  context: { s: 'a"b\\c\n\t\u0001é🎉', list: [1, 2.5, -3, true, null], nested: { k: "v" } },
}
const messageCases = [
  [action, "Chose B"],
  [action, undefined],
  [action, "  "],
  [a, "Two\nlines"],
  [a, "Clicked “Save”"],
  [b, undefined],
  [unicode, "\t label  with   spaces \n"],
].map(([act, label]) => ({ action: act, label: label ?? null, message: light.actionMessage(act, label) }))
const clickTexts = [
  "hello",
  "x\n\n```a2ui-action\nnot json\n```",
  'x\n\n```a2ui-action\n{"name":"a"}\n```',
  `${light.actionMessage(a, "Clicked “Save”")}\n\nalso rename it`,
  `${light.actionMessage(a)}\n\n${light.actionMessage(b)}`,
  `${light.actionMessage(a)}\n\nalso`,
  "no clicks here",
  light.actionMessage(a, "Two\nlines"),
  light.actionMessage(action, "Chose B"),
  light.actionMessage(unicode),
  '```a2ui-action\n{"surfaceId":"s","name":"n"}\n```',
  '\n```a2ui-action\n{"surfaceId":"s","name":"n","sourceComponentId":3,"context":[1]}\n```\n',
  'label\n\n```a2ui-action\n{"surfaceId":"s","name":"n"}\n```trailing',
  'one\n\n```a2ui-action\n{"surfaceId":"s","name":"n"}\n```\ntwo\n\n```a2ui-action\nbad\n```\nthree\n\n```a2ui-action\n{"surfaceId":"t","name":"m"}\n```',
  "a2ui-action mentioned only",
]
const clickCases = clickTexts.map((text) => ({ text, clicks: light.clicksOf(text), action: light.actionOf(text) }))
writeJson("message.json", { segments: segmentCases, closeOf: closeCases, actionMessage: messageCases, clicks: clickCases })

// The catalogs: the board's, and the basic one cut to some components.

const cut = (keep) => new MacroExpander(a2ui.BOARD_MACROS, { passthroughComponents: keep }).transformCatalogs([a2ui.basicCatalog()])
const augment = (keep) => new MacroExpander(a2ui.BOARD_MACROS, { passthroughComponents: keep }).transformToInferenceCatalog(a2ui.basicCatalog())
const docOf = (c) => ({ id: c.id, protocolVersion: String(c.protocolVersion), doc: c.toJson() })
writeJson("catalogs.json", {
  board: boardCatalogs.map(docOf),
  transformCatalogs: [["Text"], ["Text", "Row", "Button"], []].map((keep) => ({ keep, catalogs: cut(keep).map(docOf) })),
  transformToInferenceCatalog: [undefined, ["Text"], ["Card", "Text", "Column"], []].map((keep) => ({ keep: keep ?? null, catalog: docOf(augment(keep)) })),
})

// The board's transform over threads of blocks: each block's Express parsed as `ThreadSurfaces` parses it (one
// renderer state per thread, a surface of its own for a block that names none), then lowered by one transform.

const threads = [
  ['surface("approach")\nroot = Choice("Which approach?", [{label: "Small", value: "small"}, {label: "Big", value: "big"}], event="pick")'],
  ['surface("go")\nroot = Confirm("Merge it?", detail="Its checks passed.")'],
  ['surface("go")\nroot = Confirm("Merge it?")'],
  ['surface("go")\nroot = Confirm($/title, confirm="Yes", cancel="No", event="decide")'],
  ['surface("s")\nroot = Choice("Q?", [{label: "A", value: "a"}])'],
  ['surface("s")\nroot = Column([Choice("Q1?", [{label: "A", value: "a"}]), Choice("Q2?", [{label: "B", value: "b"}])])'],
  [
    'surface("m")\nroot = Choice("Many?", [{label: "One", value: "1"}, {label: "Two", value: "2"}, {label: "Three", value: "3"}, {label: "Four", value: "4"}, {label: "Five", value: "5"}], multiple=true, button="Send")',
  ],
  ['surface("l")\nroot = Choice("Long?", [{label: "An option with a label that is long", value: "long"}])'],
  [
    'surface("c")\nroot = Choice("First?", [{label: "Small", value: "small"}], event="approach")',
    'surface("c", update=true)\nroot = Choice("Second?", [{label: "Yes", value: "yes"}, {label: "No", value: "no"}], event="second")',
  ],
  ['root = Choice("No options")'],
  ['root = Choice("Q?", [{label: "A"}])'],
  ["root = Confirm()"],
  [
    'surface("p")\n$/form/title = "A"\nroot = Card(Column([TextField("Title", $/form/title), Button(Text("Save"), action=Event("save", {title: $/form/title}))]))',
  ],
  ['root = Text("plain")', 'root = Choice("Q?", [{label: "A", value: "a"}])'],
  ['surface("d")\nroot = Text("x")', 'deleteSurface("d")'],
]
const boardCases = threads.map((blocks) => {
  const state = new RendererState([...boardCatalogs])
  const transform = a2ui.boardTransform()
  return blocks.map((source, i) => {
    const parser = new ExpressFormat([...boardCatalogs], { surfaceId: `reply-block-${i}` }).createParser()
    let messages
    try {
      messages = parser.parseResponse(source, { state, wrapped: false }).flatMap((p) => (p.type === "a2ui" ? [plain(p.a2ui)] : []))
    } catch (e) {
      return { source, parseError: errorOf(e).message }
    }
    return messages.map((m) => {
      try {
        return { source, messages: m, out: plain(transform(m)) }
      } catch (e) {
        return { source, messages: m, error: errorOf(e) }
      }
    })
  })
})
writeJson("board.json", boardCases)

// A2UI's macros conformance suite, run as packages/a2ui/test/conformance/macros.test.ts runs it: each case and what
// the TypeScript made of it (messages, a catalog's document, nothing, or an error).

const suite = parseYaml(readFileSync(join(pkg, "test", "conformance", "fixtures", "macros.yaml"), "utf8"))
const V10_BASIC_CID = "https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json"
const V09_BASIC_CID = "https://a2ui.org/specification/v0_9/standard_catalog.json"
const strOf = (v) => (typeof v === "string" ? v : undefined)
const strings = (v) => (Array.isArray(v) ? v.filter((x) => typeof x === "string") : undefined)
const envelopeVersion = (c) => strOf(c.envelope_version) ?? (strOf(c.version) === "v1.0" ? "1.0" : undefined)
const catalogVersion = (c) => {
  const v = envelopeVersion(c)
  return v !== undefined && (v.startsWith("v") ? v.slice(1) : v) === "1.0" ? "1.0" : "0.9.1"
}
const customCatalogs = suite.custom_catalogs ?? {}
const conformance = suite.tests.map((c) => {
  const catalogs = new Map()
  const resolveCatalog = (cid, version) => {
    if (catalogs.has(cid)) return catalogs.get(cid)
    let catalog
    const custom = customCatalogs[cid]
    if (custom !== undefined) catalog = Catalog.fromJson({ ...custom }, strOf(custom.protocolVersion) ?? version, cid)
    else if (cid === V10_BASIC_CID) catalog = a2ui.basicCatalog()
    else if (cid === V09_BASIC_CID || version !== "1.0") catalog = Catalog.fromJson({ catalogId: cid, components: {} }, "0.9.1", cid)
    else catalog = a2ui.basicCatalog().derive({ catalogId: cid })
    catalogs.set(cid, catalog)
    return catalog
  }
  const baseCatalogFor = () => resolveCatalog(catalogVersion(c) === "1.0" ? V10_BASIC_CID : V09_BASIC_CID, catalogVersion(c))
  const selectMacros = () => {
    if (c.empty_macros === true) return []
    if (strOf(c.colliding_macro) !== undefined) return [suiteMacros.collidingMacro(c.colliding_macro)]
    const scope = strOf(c.macro_catalog_id)
    if (scope !== undefined) return suiteMacros.scopedSuiteMacros().get(scope)
    return suiteMacros.v10SuiteMacros()
  }
  const buildExpander = () => {
    const scoped = c.expander_scoped !== false
    return new MacroExpander(selectMacros(), {
      passthroughComponents: strings(c.passthrough_components),
      catalogId: strOf(c.expander_catalog_id) ?? (scoped ? strOf(c.macro_catalog_id) : undefined),
      baseCatalogs: strings(c.base_catalogs)?.map((cid) => resolveCatalog(cid, catalogVersion(c))),
      protocolVersion: strOf(c.expander_protocol_version),
      onError: strOf(c.on_error) === "raise" ? "raise" : "passthrough",
    })
  }
  const messagesOf = () => {
    if (Array.isArray(c.messages)) return c.messages.filter((m) => typeof m === "object" && m !== null && typeof m.version === "string")
    const version = envelopeVersion(c) ?? "v0.9"
    const surfaceId = strOf(c.surface_id) ?? "conformance"
    const components = Array.isArray(c.input) ? c.input : [c.input]
    const update = { version, updateComponents: { surfaceId, components } }
    const catalogId = strOf(c.catalog_id)
    return catalogId === undefined ? [update] : [{ version, createSurface: { surfaceId, catalogId } }, update]
  }
  const surfaceCatalogs = () =>
    typeof c.surface_catalogs === "object" && c.surface_catalogs !== null
      ? Object.fromEntries(Object.entries(c.surface_catalogs).map(([k, v]) => [k, typeof v === "string" ? v : null]))
      : undefined
  let outcome
  try {
    const act = strOf(c.action)
    if (act === "to_catalog") outcome = { kind: "catalog", catalog: docOf(buildExpander().toCatalog()) }
    else if (act === "transform_catalog") {
      buildExpander().transformToInferenceCatalog(baseCatalogFor())
      outcome = { kind: "none" }
    } else if (act === "transform_to_inference_catalog")
      outcome = { kind: "catalog", catalog: docOf(buildExpander().transformToInferenceCatalog(baseCatalogFor())) }
    else {
      const messages = messagesOf()
      outcome = {
        kind: "messages",
        input: plain(messages),
        surfaceCatalogs: surfaceCatalogs() ?? null,
        messages: plain(buildExpander().transformToTransport(messages, { surfaceCatalogs: surfaceCatalogs() })),
      }
    }
  } catch (e) {
    outcome = { kind: "error", ...errorOf(e) }
  }
  return { id: c.id, case: plain(c), outcome }
})
writeJson("conformance.json", conformance)
writeJson("custom_catalogs.json", customCatalogs)

// The goldens the suite's cases name, as they are.
const goldens = {}
const goldenDir = join(pkg, "test", "conformance", "fixtures", "golden")
const walk = (dir, prefix) => {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    if (entry.isDirectory()) walk(join(dir, entry.name), `${prefix}${entry.name}/`)
    else goldens[`${prefix}${entry.name}`] = JSON.parse(readFileSync(join(dir, entry.name), "utf8"))
  }
}
walk(goldenDir, "")
writeJson("goldens.json", goldens)

// Express: the syntax (the first error, else the statements), each block compiled alone (the messages, or the error
// as check() words it), and check() over replies and threads.

const corpus = await import(join(here, "corpus.mjs"))
const agentDir = require.resolve("@a2ui/agent").replace(/src\/index\.js$/, "")
const webCoreDir = require.resolve("@a2ui/web_core").replace(/src\/index\.js$/, "")
const { catalogFacts } = await import(join(here, "catalog-facts.mjs"))
write(join(crate, "src", "fixtures", "express_catalogs.json"), `${JSON.stringify(await catalogFacts(boardCatalogs, { agentDir, webCoreDir }))}\n`)
const visitor = await import(join(agentDir, "src", "inference-formats", "express", "visitor.js"))
writeJson(
  "express_syntax.json",
  corpus.SYNTAX.map((source) => {
    const parsed = visitor.parseExpress(source)
    const first = parsed.errors[0]
    return {
      source,
      normalized: visitor.normalizeExpressSource(source),
      error: first === undefined ? null : { line: first[0], column: first[1], message: first[2], lexer: first[3] },
      statements: first === undefined ? plain(parsed.statements) : null,
    }
  }),
)
const compileWith = (catalogs, source) => {
  const parser = new ExpressFormat([...catalogs], { surfaceId: "reply-block-0" }).createParser()
  try {
    return { messages: plain(parser.compile(source)) }
  } catch (e) {
    return { error: a2ui.errorText(e) }
  }
}
writeJson(
  "express_blocks.json",
  corpus.BLOCKS.map((source) => ({
    source,
    compiled: compileWith(boardCatalogs, source),
    check: a2ui.check(source, boardCatalogs, [], a2ui.boardTransform()),
    checkBasic: a2ui.check(source, [a2ui.basicCatalog()]),
  })),
)
const mutated = corpus.mutations(corpus.BLOCKS)
writeJson(
  "express_mutations.json",
  mutated.map((source) => {
    const parsed = visitor.parseExpress(source)
    const first = parsed.errors[0]
    return {
      source,
      error: first === undefined ? null : { line: first[0], column: first[1], message: first[2], lexer: first[3] },
      statements: first === undefined ? plain(parsed.statements) : null,
      check: a2ui.check(source, boardCatalogs, [], a2ui.boardTransform()),
    }
  }),
)
writeJson(
  "express_threads.json",
  corpus.THREADS.map(([text, before]) => ({ text, before, check: a2ui.check(text, boardCatalogs, before, a2ui.boardTransform()) })),
)

// The basic catalog's formatting functions and `formatString`'s expressions (src/functions.rs), as a surface of the
// board's works them out: null for one that fails (or gives nothing). A call inside a template names no catalog, and the
// board's surfaces have no default one, so it gives nothing.
const { DataContext } = await import(require.resolve("@a2ui/web_core/resolution"))
const data = { n: 1234.5, text: "42", words: "a b", when: "2026-01-06T14:05:09Z", none: null, on: true, list: [1, 2], o: { a: 1 }, item: { name: "Tea" } }
const drawn = new a2ui.ThreadSurfaces({ render: [a2ui.basicCatalog()], inference: boardCatalogs, transform: a2ui.boardTransform() })
drawn.sync([{ kind: "block", key: "f@0", source: 'surface("f")\nroot = Text("x")' }])
const surface = drawn.processor.model.getSurface("f")
for (const [k, v] of Object.entries(plain(data))) surface.dataModel.set(`/${k}`, v)
const context = new DataContext(surface, "/")
const numbers = [0, 1, -1, 2.5, 0.5, 1.005, -0.4, 999.9996, 1234.5, 1234567.891, -1234567.891, 1e21, 1e-7, 123456789012345680000]
const calls = []
const call = (name, args) => calls.push({ name, args })
for (const value of numbers) {
  for (const more of [{}, { decimals: 0 }, { decimals: 2 }, { grouping: false }, { decimals: 4, grouping: true }]) call("formatNumber", { value, ...more })
  for (const more of [{ currency: "USD" }, { currency: "eur", decimals: 0 }, { currency: "JPY", grouping: false }]) call("formatCurrency", { value, ...more })
  call("pluralize", { value, one: "item", other: "items" })
  call("pluralize", { value, zero: "none", two: "a pair", other: "many" })
}
for (const value of ["12", "x", "", null, true, [], {}]) {
  call("formatNumber", { value })
  call("formatCurrency", { value, currency: "USD" })
  call("pluralize", { value, one: "item", other: "items" })
}
call("formatNumber", { value: 1.5, decimals: -1 })
call("formatNumber", { value: 1.256, decimals: 1.9 })
call("formatNumber", {})
call("formatNumber", { value: 1.5, decimals: null })
call("formatNumber", { value: 1.5, decimals: "1" })
call("formatCurrency", { value: 1.5, currency: null })
call("formatCurrency", { value: 1.5 })
call("formatNumber", { value: { "@path": "/n" }, decimals: { "@path": "/missing" } })
call("formatNumber", { value: { "@path": "/missing" } })
call("formatCurrency", { value: { "@path": "/n" }, currency: { "@path": "/missing" } })
call("formatDate", { value: { "@path": "/missing" }, format: "yyyy" })
for (const currency of [...Intl.supportedValuesOf("currency"), "XYZ", "dollars", "", "U$"]) call("formatCurrency", { value: -5.5, currency })
const times = ["2026-01-06T14:05:09Z", "2026-01-06T14:05:09.250+13:00", "2026-12-31T00:30:00-0800", "2026-07-04", "2026-07-04T09:30", "2026-07-04 09:30:15"]
for (const value of times)
  for (const format of ["yyyy-MM-dd", "MMM dd, yyyy", "EEEE, d MMMM yy", "h:mm a", "hh:mm:ss a", "HH:mm", "H M E", "ISO", "", "'at' QQQ"])
    call("formatDate", { value, format })
for (const value of ["", null, "soon", "2026-02-30", "2026-13-01", "2026-01-06T24:00:00Z", "2026-01-06T14Z", 1767225600000, "Jan 6, 2026", true])
  call("formatDate", { value, format: "yyyy-MM-dd HH:mm" })
call("formatDate", { value: times[0] })
const templates = [
  "",
  "plain",
  "Hi ${/item/name}!",
  "${n} and ${ /n }",
  "\\${n} is ${n}",
  "${none}|${missing}|${on}|${list}|${o}",
  "Due ${formatDate(value: ${/when}, format: 'MMM d, yyyy')}",
  "${formatCurrency(value: /n, currency: 'USD')} for ${pluralize(value: 1, one: \"one\", other: 'many')}",
  "${formatNumber(value: n, decimals: 1, grouping: false)}",
  "${formatString(value: 'a ${n} b')}",
  "${'it\\'s } here'}${\"\\n\"}${12}${-1.50}${.5}${1e3}${true}${null}",
  "${}${ }",
  "${n",
  "${formatNumber(n)}",
  "${formatNumber(value: n}",
  "${unknown(value: n)}",
  "${n n}",
  "${1.2.3}",
  "${'open}",
  "${@nope}",
  "${words} ${text}",
  "${truely}${item.name}",
]
for (const value of templates) call("formatString", { value })
// Patterns are JavaScript's.
const patterns = [
  ["^(?=.*\\d).{8,}$", "password1", "password", "pass1"],
  ["^(?!admin)\\w+$", "ivan", "administrator"],
  ["(?<=\\$)\\d+", "$42", "42"],
  ["^(\\w)\\1$", "aa", "ab"],
  ["^https?:\\/\\/[^\\s/]+$", "https://example.com", "example.com"],
  ["^\\d+$", "12", "1٢", "12\n"],
  ["^\\w+$", "cafe", "café"],
  ["\\bé", "é", "aé"],
  ["^[\\w.-]+$", "a.b-c", "é"],
  ["^\\D\\W$", "a-", "٢é"],
  ["^.$", "é", "ab", "\r", "\u2028"],
  ["a\\Bb", "ab", "a b"],
  ["^[\\d\\W]+$", "1-é", "1a"],
  ["^[[&&~~]+$", "[&~", "a"],
  ["^[^\\w\\]]$", "é", "]"],
  ["^\\u00e9\\x41\\.$", "éA.", "éAb"],
  // A "-" beside a set, or first or last, is itself.
  ["^[\\w-\\.]+@([\\w-]+\\.)+[\\w-]{2,4}$", "a.b@ex.com", "a-b@my-site.co.nz", "a b@ex.com", "a.b@ex"],
  ["^[\\w-.]+$", "a-b.c", "a/b"],
  ["^[\\w-@.]+$", "a-b@c.d", "a+b"],
  ["^[\\w-_]+$", "a-b", "a.b"],
  ["^[\\s-.]+$", " -.", "\u00a0\ufeff", "\u0085", "a"],
  ["^[+-\\d]+$", "+-1", ",", "a"],
  ["^[a\\-z]+$", "a-z", "b"],
  ["^[--/]+$", "-./", ",", "0"],
  ["^[a--]$", "a"],
  ["^[!--]+$", "!+-", "."],
  ["^[-a-c-e]+$", "-abce", "d"],
  ["^[\\x41-\\u0043\\n]+$", "ABC\n", "D"],
  ["^[^\\S ]$", "\t", " ", "a"],
  ["^[]$", "a", ""],
  ["^[^]$", "\n", ""],
  ["^[\\b]$", "\b", "b"],
  ["^[$^*+?.(){}|/]+$", "$^*+?.(){}|/", "a"],
  ["^\\s$", "\ufeff", "\u0085", "\u3000"],
  ["^\\_\\@\\-\\a$", "_@-a", "_@-b"],
  ["^a{,2}$", "a{,2}", "aa"],
  ["^{a}]$", "{a}]", "a"],
  ["^\\d{3}-\\d{4,5}$", "021-12345", "021-123"],
  ["^\\p{L}$", "p{L}", "a"],
  ["^[a", "a"],
  ["", "anything"],
  ["(", "("],
]
for (const [pattern, ...values] of patterns) for (const value of values) call("regex", { value, pattern })
writeJson("functions.json", {
  data,
  calls: calls.map(({ name, args }) => ({ name, args, gives: context.resolveDynamicValue({ "@call": name, catalogId: basicDoc.catalogId, args }) ?? null })),
})

console.log("wrote huntaway-a2ui's generated sources and fixtures")
