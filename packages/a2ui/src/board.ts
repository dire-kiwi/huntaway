// The board's A2UI catalogs and macro lowering: Choice and Confirm are declared in a sidecar catalog for agents,
// then expanded directly to v1.0 basic components before rendering.
import { Catalog } from "@a2ui/web_core"
import type { CatalogApi } from "@a2ui/web_core"
import { A2uiValidationError } from "@a2ui/web_core/errors"
import { BASIC_CATALOG_ID, basicCatalog, PROTOCOL_VERSION } from "./catalog.ts"

const MACRO_CATALOG_ID = "https://a2ui.org/catalogs/macros"
const CHOICE_PATH = "/choice"
const DYNAMIC_STRING = { $ref: "common_types.json#/$defs/DynamicString" }

const MACRO_CATALOG_DOC = {
  $schema: "https://json-schema.org/draft/2020-12/schema",
  protocolVersion: PROTOCOL_VERSION,
  catalogId: MACRO_CATALOG_ID,
  title: "A2UI Macros Catalog",
  description: "Standalone catalog of high-level A2UI macro components.",
  components: {
    Choice: {
      type: "object",
      properties: {
        component: { const: "Choice" },
        question: { ...DYNAMIC_STRING, description: "The question, as a line of text (simple Markdown)." },
        options: {
          type: "array",
          items: {
            type: "object",
            properties: { label: DYNAMIC_STRING, value: { type: "string" } },
            required: ["label", "value"],
            additionalProperties: false,
          },
          description: "The options, each {label, value}.",
        },
        event: { type: "string", description: "The event the button sends." },
        button: { type: "string", description: "The button's label." },
        multiple: { type: "boolean", description: "Whether the user may pick more than one." },
      },
      required: ["component", "question", "options"],
      description:
        "A question with options to pick from and a button that sends the pick: you get the event `event` with context {choice: [the values picked]}. " +
        "The button stays disabled until something is picked. Four or fewer short options show as chips, more as a list. " +
        "A click locks its whole surface, so put one Choice on a surface: for several questions, give each a surface of its own.",
    },
    Confirm: {
      type: "object",
      properties: {
        component: { const: "Confirm" },
        title: { ...DYNAMIC_STRING, description: "What to confirm, in a line (simple Markdown)." },
        detail: { ...DYNAMIC_STRING, description: "More about it, under the title." },
        confirm: { type: "string", description: "The confirming button's label." },
        cancel: { type: "string", description: "The other button's label." },
        event: { type: "string", description: "The event either button sends." },
      },
      required: ["component", "title"],
      description:
        "Asks the user to confirm something: a title, an optional detail, and two buttons. Either sends the event `event`, " +
        "with context {confirmed: true} for the first and {confirmed: false} for the second.",
    },
  },
  $defs: {
    anyComponent: {
      oneOf: [{ $ref: "#/components/Choice" }, { $ref: "#/components/Confirm" }],
      discriminator: { propertyName: "component" },
    },
    anyFunction: { not: {} },
  },
}

/** The catalogs an agent writes against (the inference catalogs): the basic one and the board's macros. */
export const boardCatalogs = (): ReadonlyArray<CatalogApi> => [basicCatalog(), Catalog.fromJson(MACRO_CATALOG_DOC, PROTOCOL_VERSION, MACRO_CATALOG_ID)]

/**
 * Lowers a block's messages for the renderer: expands `Choice` and `Confirm` to basic components.
 *
 * A block that redraws a `Choice` on an existing surface (`update=true`) first clears `/choice` so picks from an
 * earlier `Choice` don't carry over onto the replacement; any value the block sets itself still holds.
 */
export const boardTransform = (): ((messages: ReadonlyArray<unknown>) => ReadonlyArray<unknown>) => (messages) => {
  const fresh = choicesRedrawn(messages).map((surfaceId) => ({ version: PROTOCOL_VERSION, updateDataModel: { surfaceId, path: CHOICE_PATH } }))
  return [...fresh, ...messages.filter(isRecord).map(lowerMessage)]
}

type Wire = Record<string, unknown>

const isRecord = (v: unknown): v is Readonly<Record<string, unknown>> => typeof v === "object" && v !== null && !Array.isArray(v)
const isDynamicString = (v: unknown): boolean => typeof v === "string" || (isRecord(v) && (typeof v["@path"] === "string" || typeof v["@call"] === "string"))

const basic = (component: string, id: string, props: Wire): Wire => ({ component, id, ...props, catalogId: BASIC_CATALOG_ID })

function envelopeOf(comp: Readonly<Record<string, unknown>>): Wire {
  const out: Wire = {}
  for (const name of ["accessibility", "checks", "metadata"] as const) {
    const value = `@${name}` in comp ? comp[`@${name}`] : comp[name]
    if (value !== undefined && value !== null) out[name] = value
  }
  return out
}

function lowerMessage(msg: Readonly<Record<string, unknown>>): Readonly<Record<string, unknown>> {
  let out: Wire | null = null
  for (const key of ["createSurface", "updateComponents"] as const) {
    const body = msg[key]
    if (!isRecord(body)) continue
    let nextBody: Wire | null = null
    if (key === "createSurface" && body["catalogId"] === MACRO_CATALOG_ID) {
      nextBody = { ...body, catalogId: BASIC_CATALOG_ID }
    }
    const comps = body["components"]
    if (Array.isArray(comps) && comps.some(isBoardMacro)) {
      nextBody = { ...(nextBody ?? body), components: comps.flatMap((c) => (isBoardMacro(c) ? expandMacro(c) : [c])) }
    }
    if (nextBody !== null) {
      out ??= { ...msg }
      out[key] = nextBody
    }
  }
  return out ?? msg
}

function isBoardMacro(v: unknown): v is Readonly<Record<string, unknown>> {
  if (!isRecord(v)) return false
  if (v["component"] !== "Choice" && v["component"] !== "Confirm") return false
  const cid = "@catalogId" in v ? v["@catalogId"] : v["catalogId"]
  return cid === undefined || cid === MACRO_CATALOG_ID
}

function expandMacro(comp: Readonly<Record<string, unknown>>): Array<Wire> {
  return comp["component"] === "Choice" ? expandChoice(comp) : expandConfirm(comp)
}

function expandChoice(comp: Readonly<Record<string, unknown>>): Array<Wire> {
  const question = comp["question"]
  if (!isDynamicString(question)) throw new A2uiValidationError("Choice requires a string or dynamic 'question'.")
  const rawOptions = comp["options"]
  if (!Array.isArray(rawOptions)) throw new A2uiValidationError("Choice requires an 'options' array.")
  const options = rawOptions.map((o) => {
    if (!isRecord(o) || !isDynamicString(o["label"]) || typeof o["value"] !== "string") {
      throw new A2uiValidationError("Choice options must be {label, value} objects.")
    }
    return { label: o["label"], value: o["value"] }
  })
  const event = comp["event"] ?? "choose"
  if (typeof event !== "string") throw new A2uiValidationError("Choice 'event' must be a string.")
  const button = comp["button"] ?? "Choose"
  if (typeof button !== "string") throw new A2uiValidationError("Choice 'button' must be a string.")
  const multiple = comp["multiple"] ?? false
  if (typeof multiple !== "boolean") throw new A2uiValidationError("Choice 'multiple' must be a boolean.")

  const rawId = typeof comp["id"] === "string" && comp["id"] !== "" ? comp["id"] : undefined
  const id = rawId ?? "root"
  const picked = { "@path": `${CHOICE_PATH}/${(rawId ?? event).replace(/[^A-Za-z0-9_]/g, "_")}` }
  const short = options.length <= 4 && options.every((o) => typeof o.label !== "string" || o.label.length <= 24)
  const text1 = `${id}__text_1`
  const picker1 = `${id}__choicepicker_1`
  const text2 = `${id}__text_2`
  const button1 = `${id}__button_1`
  const row1 = `${id}__row_1`
  const col1 = `${id}__column_1`

  return [
    basic("Text", text1, { text: question, variant: "body" }),
    basic("ChoicePicker", picker1, {
      variant: multiple ? "multipleSelection" : "mutuallyExclusive",
      options,
      value: picked,
      displayStyle: short ? "chips" : "checkbox",
      filterable: false,
    }),
    basic("Text", text2, { text: button, variant: "body" }),
    basic("Button", button1, {
      child: text2,
      variant: "primary",
      action: { event: { name: event, context: { choice: picked } } },
      checks: [{ condition: { "@call": "required", args: { value: picked }, catalogId: BASIC_CATALOG_ID }, message: "Pick an option first." }],
    }),
    basic("Row", row1, { children: [button1], justify: "end", align: "stretch" }),
    basic("Column", col1, { children: [text1, picker1, row1], justify: "start", align: "stretch" }),
    basic("Card", id, { child: col1, ...envelopeOf(comp) }),
  ]
}

function expandConfirm(comp: Readonly<Record<string, unknown>>): Array<Wire> {
  const title = comp["title"]
  if (!isDynamicString(title)) throw new A2uiValidationError("Confirm requires a string or dynamic 'title'.")
  const detail = comp["detail"]
  if (detail !== undefined && !isDynamicString(detail)) throw new A2uiValidationError("Confirm 'detail' must be a string or dynamic string.")
  const confirm = comp["confirm"] ?? "Go ahead"
  if (typeof confirm !== "string") throw new A2uiValidationError("Confirm 'confirm' must be a string.")
  const cancel = comp["cancel"] ?? "Cancel"
  if (typeof cancel !== "string") throw new A2uiValidationError("Confirm 'cancel' must be a string.")
  const event = comp["event"] ?? "confirm"
  if (typeof event !== "string") throw new A2uiValidationError("Confirm 'event' must be a string.")

  const id = typeof comp["id"] === "string" && comp["id"] !== "" ? comp["id"] : "root"
  let textN = 0
  const nextText = () => `${id}__text_${++textN}`
  const titleId = nextText()
  const detailId = detail === undefined ? undefined : nextText()
  const cancelTextId = nextText()
  const confirmTextId = nextText()
  const button1 = `${id}__button_1`
  const button2 = `${id}__button_2`
  const row1 = `${id}__row_1`
  const col1 = `${id}__column_1`

  return [
    basic("Text", titleId, { text: title, variant: "body" }),
    ...(detailId === undefined ? [] : [basic("Text", detailId, { text: detail, variant: "caption" })]),
    basic("Text", cancelTextId, { text: cancel, variant: "body" }),
    basic("Button", button1, { child: cancelTextId, variant: "default", action: { event: { name: event, context: { confirmed: false } } } }),
    basic("Text", confirmTextId, { text: confirm, variant: "body" }),
    basic("Button", button2, { child: confirmTextId, variant: "primary", action: { event: { name: event, context: { confirmed: true } } } }),
    basic("Row", row1, { children: [button1, button2], justify: "end", align: "stretch" }),
    basic("Column", col1, { children: detailId === undefined ? [titleId, row1] : [titleId, detailId, row1], justify: "start", align: "stretch" }),
    basic("Card", id, { child: col1, ...envelopeOf(comp) }),
  ]
}

/** The surfaces a block's `updateComponents` draws a `Choice` on (an update: a new surface has no picks yet). */
function choicesRedrawn(messages: ReadonlyArray<unknown>): ReadonlyArray<string> {
  const ids: Array<string> = []
  for (const m of messages) {
    const body = isRecord(m) ? m["updateComponents"] : undefined
    if (!isRecord(body) || typeof body["surfaceId"] !== "string" || !Array.isArray(body["components"])) continue
    if (body["components"].some((c) => isRecord(c) && c["component"] === "Choice") && !ids.includes(body["surfaceId"])) ids.push(body["surfaceId"])
  }
  return ids
}
