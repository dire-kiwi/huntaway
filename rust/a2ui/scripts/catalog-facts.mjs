// What huntaway-a2ui's Express compiler and renderer need to know of the board's catalogs, recorded from the
// TypeScript (`@a2ui/agent`'s CatalogSchemaHelper, `@a2ui/web_core`'s Zod schemas and child reference maps) rather than
// derived again in Rust: the board's catalogs are fixed, and this keeps the Rust's answers the TypeScript's.
//
//   helper   each component's properties (in order), required ones, its check-rule property, each property's enum and
//            its "slot": whether it takes a $path, a number, an action, option objects, a child or children, and the
//            slots of its items and its properties (as deep as values nest)
//   zod      each component's and function's Zod schema as a graph of nodes, and the keys each component's schema knows
//   refs     each component's child reference fields (web_core's componentRefMap)

const SLOT_DEPTH = 6

function classifySchemaRef(ref) {
  if (typeof ref !== "string") return undefined
  if (ref.includes("ChildList")) return "ChildList"
  if (ref.includes("Child") || ref.includes("ComponentId")) return "Child"
  if (ref.includes("Action")) return "Action"
  return undefined
}

function crawlPropertyType(schema) {
  if (!schema || typeof schema !== "object") return undefined
  const direct = classifySchemaRef(schema.$ref)
  if (direct) return direct
  for (const k of ["oneOf", "anyOf", "allOf"]) {
    if (!Array.isArray(schema[k])) continue
    for (const sub of schema[k]) {
      const res = crawlPropertyType(sub)
      if (res) return res
    }
  }
  return undefined
}

function propertyType(helper, propName, schema) {
  const fromSchema = crawlPropertyType(schema)
  if (fromSchema) return fromSchema
  if (!helper.commonTypesLoaded) {
    if (propName === "child") return "Child"
    if (propName === "children") return "ChildList"
  }
  return undefined
}

/** The property names a schema declares, through references and combinators (not through items). */
function declaredNames(helper, schema, out = new Set(), seen = new Set(), depth = 0) {
  if (!schema || typeof schema !== "object" || seen.has(schema) || depth > 8) return out
  seen.add(schema)
  if (schema.properties && typeof schema.properties === "object") for (const k of Object.keys(schema.properties)) out.add(k)
  if (typeof schema.$ref === "string") {
    const ref = schema.$ref
    const m = /#\/(?:\$defs|definitions)\/([^/]+)$/.exec(ref)
    const target = ref.startsWith("#/") ? helper.resolveJsonPointer(helper.catalog, ref) : m ? helper.lookupCommonDef(m[1]) : undefined
    declaredNames(helper, target, out, seen, depth + 1)
    if (m) declaredNames(helper, helper.lookupCommonDef(m[1]), out, seen, depth + 1)
  }
  for (const k of ["allOf", "oneOf", "anyOf"]) if (Array.isArray(schema[k])) for (const sub of schema[k]) declaredNames(helper, sub, out, seen, depth + 1)
  return out
}

const ANY_KEY = "\u0000"

function slotOf(helper, mod, schema, name, depth) {
  if (!schema || depth > SLOT_DEPTH) return null
  const slot = {
    admitsPath: helper.admitsPath(schema),
    acceptsNumber: helper.acceptsNumber(schema),
    action: mod.isActionSlot(schema),
    options: mod.expectsOptionObjects(schema),
    type: propertyType(helper, name, schema) ?? null,
    items: slotOf(helper, mod, helper.resolveItemSchema(schema), "", depth + 1),
    props: {},
    any: slotOf(helper, mod, helper.resolvePropertySchema(schema, ANY_KEY), ANY_KEY, depth + 1),
  }
  for (const k of declaredNames(helper, schema)) {
    const sub = helper.resolvePropertySchema(schema, k)
    if (sub) slot.props[k] = slotOf(helper, mod, sub, k, depth + 1)
  }
  return slot
}

function helperFacts(helper, mod) {
  const components = {}
  for (const name of helper.components.keys()) {
    const properties = helper.getComponentProperties(name)
    const enums = {}
    const slots = {}
    for (const p of properties) {
      const e = helper.getPropertyEnum(name, p)
      if (e) enums[p] = e
      slots[p] = slotOf(helper, mod, helper.getPropertySchema(name, p), p, 0)
    }
    components[name] = { properties, required: helper.getComponentRequired(name), checkRule: helper.getCheckRuleProperty(name) ?? null, enums, slots }
  }
  const functions = {}
  for (const name of helper.functions.keys()) {
    const properties = helper.getFunctionProperties(name)
    const types = {}
    for (const p of properties) {
      const t = helper.getFunctionPropertySchema(name, p)?.type
      if (typeof t === "string") types[p] = t
    }
    functions[name] = { properties, types }
  }
  return { commonTypesLoaded: helper.commonTypesLoaded, call: helper.keys.call, path: helper.keys.path, components, functions }
}

/** A Zod schema as a graph: each node an object with its kind and its parts' indexes. */
function zodGraph(z) {
  const nodes = []
  const ids = new Map()
  const refinementKind = (s) => {
    const probe = (v) => {
      const r = s.safeParse(v)
      return r.success ? "ok" : r.error.issues.map((i) => i.code).join("|")
    }
    const sig = [undefined, {}, { "@path": "/a" }, { path: "/a" }, { "@call": "f" }, { call: "f" }].map(probe).join(",")
    if (s._def.schema._def.typeName === "ZodAny" && probe(undefined) === "custom" && probe(1) === "ok")
      return { kind: "defined", message: s.safeParse(undefined).error.issues[0].message }
    if (sig.startsWith("invalid_type,custom,ok,ok")) return { kind: "path", message: s.safeParse({}).error.issues.at(-1).message }
    if (sig.startsWith("invalid_type,custom") && probe({ "@call": "f" }) === "ok") return { kind: "call", message: s.safeParse({}).error.issues.at(-1).message }
    if (probe({}) === "ok" && probe({ "@path": "/a" }) === "custom")
      return { kind: "noDirective", message: s.safeParse({ "@path": "/a" }).error.issues[0].message }
    throw new Error(`An unknown Zod refinement: ${sig}`)
  }
  const add = (s) => {
    if (ids.has(s)) return ids.get(s)
    const id = nodes.length
    ids.set(s, id)
    nodes.push(null)
    const d = s._def
    const t = d.typeName
    let node
    switch (t) {
      case "ZodObject": {
        const shape = Object.entries(d.shape()).map(([k, v]) => [k, add(v)])
        const catchall = d.catchall && d.catchall._def.typeName !== "ZodNever" ? add(d.catchall) : null
        node = { t: "object", shape, unknownKeys: d.unknownKeys, catchall }
        break
      }
      case "ZodUnion":
        node = { t: "union", options: d.options.map(add) }
        break
      case "ZodDiscriminatedUnion":
        throw new Error("discriminated unions are not recorded")
      case "ZodString":
        if (d.checks.length) throw new Error("string checks are not recorded")
        node = { t: "string" }
        break
      case "ZodNumber":
        node = { t: "number", int: d.checks.some((c) => c.kind === "int") }
        if (d.checks.some((c) => c.kind !== "int")) throw new Error("number checks other than int are not recorded")
        break
      case "ZodBoolean":
        node = { t: "boolean" }
        break
      case "ZodAny":
        node = { t: "any" }
        break
      case "ZodUnknown":
        node = { t: "unknown" }
        break
      case "ZodNever":
        node = { t: "never" }
        break
      case "ZodNull":
        node = { t: "null" }
        break
      case "ZodEnum":
        node = { t: "enum", values: d.values }
        break
      case "ZodLiteral":
        node = { t: "literal", value: d.value }
        break
      case "ZodOptional":
        node = { t: "optional", inner: add(d.innerType) }
        break
      case "ZodNullable":
        node = { t: "nullable", inner: add(d.innerType) }
        break
      case "ZodDefault":
        node = { t: "default", inner: add(d.innerType), value: d.defaultValue() }
        break
      case "ZodArray":
        if (d.exactLength || d.minLength?.message || d.maxLength?.message) throw new Error("exact or messaged array lengths are not recorded")
        node = { t: "array", item: add(d.type), min: d.minLength?.value ?? null, max: d.maxLength?.value ?? null }
        break
      case "ZodRecord":
        node = { t: "record", value: add(d.valueType) }
        break
      case "ZodIntersection":
        node = { t: "intersection", left: add(d.left), right: add(d.right) }
        break
      case "ZodEffects":
        if (d.effect.type !== "refinement") throw new Error(`Zod effect ${d.effect.type} is not recorded`)
        node = { t: "refine", inner: add(d.schema), ...refinementKind(s) }
        break
      case "ZodLazy":
        node = { t: "lazy", inner: add(d.getter()) }
        break
      default:
        throw new Error(`Zod type ${t} is not recorded`)
    }
    nodes[id] = node
    return id
  }
  return { nodes, add }
}

const setsToArrays = (refs) => ({
  single: [...refs.singleRefs],
  list: [...refs.listRefs],
  nested: Object.fromEntries(Object.entries(refs.nestedRefs ?? {}).map(([k, v]) => [k, [...v]])),
})

/** The facts of `catalogs` (by id), with the shared Zod graph. */
export async function catalogFacts(catalogs, { agentDir, webCoreDir }) {
  const mod = await import(`${agentDir}src/inference-formats/express/schema-helper.js`)
  const { AccessibilityAttributesSchema, ComponentCommonSchema } = await import(`${webCoreDir}src/types/common-types.js`)
  const { getKnownSchemaKeys } = await import(`${webCoreDir}src/resolution/data-context.js`)
  const graph = zodGraph()
  const out = { catalogs: {}, accessibility: graph.add(AccessibilityAttributesSchema), metadata: graph.add(ComponentCommonSchema.shape.metadata) }
  for (const catalog of catalogs) {
    const helper = new mod.CatalogSchemaHelper(catalog, String(catalog.protocolVersion))
    const components = {}
    const knownKeys = {}
    for (const c of catalog.components.values()) {
      components[c.name] = graph.add(c.schema)
      const keys = getKnownSchemaKeys(c.schema)
      knownKeys[c.name] = keys === null || keys === undefined ? null : [...keys]
    }
    const functions = {}
    for (const f of catalog.functions.values()) if (f.schema) functions[f.name] = graph.add(f.schema)
    const refs = {}
    for (const [name, r] of Object.entries(catalog.componentRefMap)) refs[name] = setsToArrays(r)
    out.catalogs[catalog.id] = {
      protocolVersion: String(catalog.protocolVersion),
      helper: helperFacts(helper, mod),
      zod: { components, functions, knownKeys },
      refs,
    }
  }
  out.nodes = graph.nodes
  return out
}
