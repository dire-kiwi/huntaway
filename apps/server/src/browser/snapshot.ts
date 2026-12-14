import { isRecord, jsonText } from "./cdp.ts"

const GROUPING = new Set("generic none presentation InlineTextBox LineBreak Ignored IgnoredRole LayoutTable LayoutTableRow LayoutTableCell".split(" "))
const STATES = new Set("checked selected expanded pressed disabled focused required invalid readonly modal".split(" "))
const VALUED = new Set("level valuetext autocomplete haspopup".split(" "))

export const SNAPSHOT_MAX_LINES = 1500
const field = (v: unknown, key: string): unknown => (isRecord(v) ? v[key] : undefined)
const text = (v: unknown): string => {
  const inner = field(v, "value")
  return typeof inner === "string" ? inner : typeof inner === "number" || typeof inner === "boolean" ? String(inner) : ""
}
const clip = (s: string) => {
  const one = s.replace(/\s+/gu, " ").trim()
  return one.length > 200 ? `${one.slice(0, 200)}…` : one
}

const propsOf = (raw: unknown): ReadonlyArray<string> => {
  const list = field(raw, "properties")
  if (!Array.isArray(list)) return []
  const out: Array<string> = []
  for (const p of list) {
    const name = field(p, "name")
    const v = field(field(p, "value"), "value")
    if (typeof name !== "string") continue
    if (STATES.has(name)) {
      if (v === true || v === "true") out.push(name)
      else if (v === "mixed") out.push(`${name}=mixed`)
    } else if (VALUED.has(name) && v !== undefined && v !== false && v !== "" && v !== "false") {
      out.push(`${name}=${typeof v === "string" || typeof v === "number" ? v : jsonText(v)}`)
    }
  }
  return out
}

const nodeOf = (raw: unknown) => {
  const id = field(raw, "nodeId")
  if (typeof id !== "string") return null
  const children = field(raw, "childIds")
  const backend = field(raw, "backendDOMNodeId")
  return {
    id,
    role: text(field(raw, "role")),
    name: clip(text(field(raw, "name"))),
    value: clip(text(field(raw, "value"))),
    ignored: field(raw, "ignored") === true,
    children: Array.isArray(children) ? children.filter((c): c is string => typeof c === "string") : [],
    backend: typeof backend === "number" ? backend : null,
    props: propsOf(raw),
  }
}
type AxNode = NonNullable<ReturnType<typeof nodeOf>>

export const parseRef = (ref: string): number | null => {
  const m = /^e?(\d+)$/u.exec(ref.trim())
  return m?.[1] === undefined ? null : Number(m[1])
}

export const formatSnapshot = (nodes: ReadonlyArray<unknown>, maxLines = SNAPSHOT_MAX_LINES): string => {
  const all = nodes.map(nodeOf).filter((n): n is AxNode => n !== null)
  const byId = new Map(all.map((n) => [n.id, n]))
  const childIds = new Set(all.flatMap((n) => n.children))
  const lines: Array<string> = []
  let left = 0

  const childrenOf = (n: AxNode): ReadonlyArray<AxNode> =>
    n.children.flatMap((c) => {
      const ch = byId.get(c)
      return ch ? placed(ch) : []
    })
  const placed = (n: AxNode): ReadonlyArray<AxNode> => (!n.ignored && !GROUPING.has(n.role) && n.role !== "RootWebArea" ? [n] : childrenOf(n))

  const visit = (n: AxNode, depth: number, said: string) => {
    if (lines.length >= maxLines) {
      left += 1
      return
    }
    const indent = "  ".repeat(depth)
    if (n.role === "StaticText") {
      if (n.name !== "" && !said.includes(n.name)) lines.push(`${indent}- text: ${n.name}`)
      return
    }
    const kids = childrenOf(n)
    const onlyText = kids.length === 1 && kids[0]?.role === "StaticText" && n.name === "" ? kids[0].name : null
    const parts = [
      `${indent}- ${n.role}`,
      ...(n.name ? [jsonText(n.name)] : []),
      ...(n.value && n.value !== n.name ? [`value=${jsonText(n.value)}`] : []),
      ...(n.props.length > 0 ? [`[${n.props.join(", ")}]`] : []),
      ...(n.backend !== null ? [`[ref=e${n.backend}]`] : []),
    ]
    lines.push(`${parts.join(" ")}${onlyText ? `: ${onlyText}` : ""}`)
    if (onlyText === null) for (const k of kids) visit(k, depth + 1, `${n.name}\n${n.value}`)
  }

  for (const r of all) if (!childIds.has(r.id)) for (const k of placed(r)) visit(k, 0, "")
  if (left > 0) lines.push(`[… ${left} more not shown: scroll to the part you want, or read it with evaluate]`)
  return lines.join("\n")
}
