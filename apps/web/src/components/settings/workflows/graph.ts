import {
  isDataNode,
  workflowDataInputs,
  workflowDataOutputs,
  WorkflowNode,
  workflowPorts,
  type Status,
  type WorkflowEdge,
  type WorkflowGraph,
  type WorkflowNodeKindName,
} from "@huntaway/contracts"
import { Option, Schema } from "effect"
import { statusLabel } from "./text"

export const NODE_W = 180
const HEAD = 46
export const PORT_H = 18
export const IN_Y = 15
export const MIN_ZOOM = 0.25
export const MAX_ZOOM = 2

export type Pt = { x: number; y: number }
export type View = { x: number; y: number; k: number }
export type NodePatch = { readonly [key: string]: unknown }
export type NodeBody = WorkflowNode extends infer N ? (N extends WorkflowNode ? Omit<N, "id" | "x" | "y"> : never) : never
export type Selection = { node: string } | { edge: number } | null
export type Gesture =
  | { kind: "move"; id: string; dx: number; dy: number }
  | { kind: "link"; from: string; port: string; data: boolean; x: number; y: number }
  | { kind: "pan"; sx: number; sy: number; ox: number; oy: number }
  | { kind: "cut"; pts: Pt[] }
  | null

export const portsOf = (n: WorkflowNode): ReadonlyArray<string> => (n.kind === "send_to_task" ? ["exhausted"] : workflowPorts(n))
export const outsOf = (n: WorkflowNode): ReadonlyArray<string> => workflowDataOutputs(n)
export const insOf = (n: WorkflowNode): ReadonlyArray<string> => workflowDataInputs(n)
export const nodeH = (n: WorkflowNode): number => HEAD + (portsOf(n).length + outsOf(n).length + insOf(n).length) * PORT_H + 6
export const portY = (i: number): number => HEAD + i * PORT_H + PORT_H / 2
export const outY = (n: WorkflowNode, k: string): number => portY(portsOf(n).length + Math.max(0, outsOf(n).indexOf(k)))
export const inY = (n: WorkflowNode, k: string): number => portY(portsOf(n).length + outsOf(n).length + Math.max(0, insOf(n).indexOf(k)))

export function edgePath(x1: number, y1: number, x2: number, y2: number): string {
  const dx = Math.max(40, Math.abs(x2 - x1) / 2)
  return `M ${x1} ${y1} C ${x1 + dx} ${y1}, ${x2 - dx} ${y2}, ${x2} ${y2}`
}

export function edgePoints(x1: number, y1: number, x2: number, y2: number, n = 24): Pt[] {
  const dx = Math.max(40, Math.abs(x2 - x1) / 2)
  const [ax, bx, cx, ex] = [x1, x1 + dx, x2 - dx, x2]
  return Array.from({ length: n + 1 }, (_, i) => {
    const t = i / n
    const u = 1 - t
    const [w0, w1, w2, w3] = [u * u * u, 3 * u * u * t, 3 * u * t * t, t * t * t]
    return { x: w0 * ax + w1 * bx + w2 * cx + w3 * ex, y: (w0 + w1) * y1 + (w2 + w3) * y2 }
  })
}

const side = (p: Pt, q: Pt, r: Pt) => (q.x - p.x) * (r.y - p.y) - (q.y - p.y) * (r.x - p.x)
const crosses = (a: Pt, b: Pt, c: Pt, d: Pt): boolean => side(c, d, a) * side(c, d, b) < 0 && side(a, b, c) * side(a, b, d) < 0

export function cutCrosses(cut: ReadonlyArray<Pt>, curve: ReadonlyArray<Pt>): boolean {
  for (let i = 1; i < cut.length; i++)
    for (let j = 1; j < curve.length; j++) {
      const [a, b, c, d] = [cut[i - 1], cut[i], curve[j - 1], curve[j]]
      if (a && b && c && d && crosses(a, b, c, d)) return true
    }
  return false
}

export function freeSpot(g: WorkflowGraph, h: number, area: { left: number; top: number; width: number; height: number }): Pt {
  const right = area.left + area.width - NODE_W - 20
  const bottom = area.top + area.height - h - 20
  const clear = (x: number, y: number) =>
    g.nodes.every((n) => x + NODE_W + 20 <= n.x || n.x + NODE_W + 20 <= x || y + h + 20 <= n.y || n.y + nodeH(n) + 20 <= y)
  for (let y = Math.ceil((area.top + 20) / 10) * 10; y <= bottom; y += 30)
    for (let x = Math.ceil((area.left + 20) / 10) * 10; x <= right; x += 40) if (clear(x, y)) return { x, y }
  return { x: 20, y: Math.max(0, ...g.nodes.map((n) => n.y + nodeH(n))) + 30 }
}

const portPos = (n: WorkflowNode, port: string): Pt => ({ x: n.x + NODE_W, y: n.y + portY(Math.max(0, portsOf(n).indexOf(port))) })
const outPos = (n: WorkflowNode, k: string): Pt => ({ x: n.x + NODE_W, y: n.y + outY(n, k) })

export function placement(graph: WorkflowGraph) {
  const byId = new Map(graph.nodes.map((n) => [n.id, n]))
  const width = Math.max(1000, ...graph.nodes.map((n) => n.x + NODE_W + 80))
  const height = Math.max(420, ...graph.nodes.map((n) => n.y + nodeH(n) + 60))
  const edgeEnds = (e: WorkflowEdge): { x1: number; y1: number; x2: number; y2: number } | null => {
    const a = byId.get(e.from)
    const b = byId.get(e.to)
    if (!a || !b) return null
    const p = e.input !== undefined ? outPos(a, e.port) : portPos(a, e.port)
    return { x1: p.x, y1: p.y, x2: b.x, y2: b.y + (e.input !== undefined ? inY(b, e.input) : IN_Y) }
  }
  return { byId, width, height, portPos, outPos, edgeEnds }
}
export type Places = ReturnType<typeof placement>

const joined = (l: ReadonlyArray<string>) => (l.length === 1 ? (l[0] ?? "") : `${l.slice(0, -1).join(", ")} and ${l[l.length - 1] ?? ""}`)

function afterDone(g: WorkflowGraph, id: string): string[] {
  const then: string[] = []
  const seen = new Set([id])
  const flow = g.edges.filter((e) => e.input === undefined)
  let next = flow.filter((e) => e.from === id && e.port === "done").map((e) => e.to)
  while (next.length) {
    const later: string[] = []
    for (const to of next) {
      if (seen.has(to)) continue
      seen.add(to)
      const n = g.nodes.find((x) => x.id === to)
      if (!n) continue
      if (n.kind === "column") {
        then.push(`moves the task to ${statusLabel(n.status)}`)
        continue
      }
      if (n.kind === "open_pr") then.push("pushes your branch and opens its pull request (so don't open one yourself)")
      else if (n.kind === "agent") then.push(n.output === "verdict" ? `has "${n.name}" review your work` : `has "${n.name}" read your work`)
      else if (n.kind === "send_to_task") then.push("sends you what it found to fix")
      later.push(...flow.filter((e) => e.from === to && e.port !== "failed" && e.port !== "exhausted").map((e) => e.to))
    }
    next = later
  }
  return [...new Set(then)]
}

export function doneNote(g: WorkflowGraph, id: string): string {
  const node = g.nodes.find((n) => n.id === id)
  if (!node || node.kind !== "column") return ""
  const list = afterDone(g, id)
  const finish = node.done_when === "finish"
  if (!list.length && !finish) return ""
  const p = finish
    ? "When the work you were asked for here is complete, call `finish_work`, then end your turn with a summary of what you did. A turn that ends without it leaves the task in Needs attention."
    : "When you're done, end your turn with a summary of what you did."
  return list.length ? `${p} The board then ${joined(list)}.` : p
}

export function mergeNote(g: WorkflowGraph, id: string): string {
  const list = afterDone(g, id)
  if (!list.includes("moves the task to Done")) return ""
  return `Once it is merged, call \`finish_work\`, then end your turn with a summary of what you did: the board then ${joined(list)}. Don't set the task's status yourself. A turn that ends without \`finish_work\` leaves the task in Needs attention.`
}

export function afterMerge(g: WorkflowGraph): Set<string> {
  const merge = g.nodes.find((n) => n.kind === "column" && n.status === "ready_for_merge")
  if (!merge) return new Set()
  const flow = g.edges.filter((e) => e.input === undefined)
  const reach = (from: string, first: (e: WorkflowEdge) => boolean) => {
    const out = new Set<string>()
    for (let next = [from]; next.length;) {
      const later: string[] = []
      for (const id of next) {
        if (out.has(id)) continue
        out.add(id)
        for (const e of flow) if (e.from === id && (id !== from || first(e)) && g.nodes.find((n) => n.id === e.to)?.kind !== "column") later.push(e.to)
      }
      next = later
    }
    return out
  }
  const merged = reach(merge.id, (e) => e.port === "done")
  for (const n of g.nodes) {
    if (n.id === merge.id || (n.kind !== "column" && n.kind !== "trigger")) continue
    for (const id of reach(n.id, () => true)) if (id !== merge.id) merged.delete(id)
  }
  return merged
}

function canReach(start: string, target: string, nextOf: (id: string) => ReadonlyArray<string>): boolean {
  const seen = new Set<string>()
  const stack = [start]
  for (let id = stack.pop(); id !== undefined; id = stack.pop()) {
    if (id === target) return true
    if (seen.has(id)) continue
    seen.add(id)
    stack.push(...nextOf(id))
  }
  return false
}

export function reaches(g: WorkflowGraph, to: string, from: string): boolean {
  const isCol = (id: string) => g.nodes.find((n) => n.id === id)?.kind === "column"
  return !isCol(to) && canReach(to, from, (id) => g.edges.filter((e) => e.input === undefined && e.from === id && !isCol(e.to)).map((e) => e.to))
}

export function dataLoop(g: WorkflowGraph, from: string, to: string): boolean {
  const isData = (id: string) => {
    const n = g.nodes.find((x) => x.id === id)
    return !!n && isDataNode(n)
  }
  return (
    isData(from) && isData(to) && canReach(to, from, (id) => g.edges.filter((e) => e.input !== undefined && e.from === id && isData(e.to)).map((e) => e.to))
  )
}

export function freshId(g: WorkflowGraph, base: string): string {
  for (let i = 1; ; i++) if (!g.nodes.some((n) => n.id === `${base}${i}`)) return `${base}${i}`
}

const asNode = Schema.decodeUnknownOption(WorkflowNode)

export function patchNode(n: WorkflowNode, patch: NodePatch): WorkflowNode {
  const out: Record<string, unknown> = { ...n }
  for (const [k, v] of Object.entries(patch)) {
    if (v === undefined) delete out[k]
    else out[k] = v
  }
  return Option.getOrElse(asNode(out), () => n)
}

export interface NewNode {
  readonly kind: WorkflowNodeKindName
  readonly label: string
  readonly base: string
  readonly make: (g: WorkflowGraph) => NodeBody
}

const COL_ORDER: ReadonlyArray<Status> = ["in_progress", "in_review", "ready_for_merge", "needs_attention", "todo", "backlog", "done"]

export const NEW_NODES: ReadonlyArray<NewNode> = [
  {
    kind: "column",
    label: "Column",
    base: "column",
    make: (g) => ({
      kind: "column",
      status: COL_ORDER.find((st) => !g.nodes.some((n) => n.kind === "column" && n.status === st)) ?? "in_progress",
      prompt: "",
    }),
  },
  { kind: "condition", label: "Check", base: "check", make: () => ({ kind: "condition", check: "changed" }) },
  { kind: "agent", label: "Agent", base: "agent", make: () => ({ kind: "agent", name: "Agent", prompt: "", output: "text", skills: [] }) },
  {
    kind: "agent",
    label: "Review",
    base: "review",
    make: () => ({ kind: "agent", name: "Reviewer", prompt: "", output: "verdict", tab: "Review", skills: [] }),
  },
  { kind: "open_pr", label: "Open a PR", base: "pr", make: () => ({ kind: "open_pr", title: "", body: "" }) },
  { kind: "split", label: "A/B test", base: "ab", make: () => ({ kind: "split", weights: [50, 50] }) },
  { kind: "send_to_task", label: "Send to task", base: "send", make: () => ({ kind: "send_to_task", message: "", max_rounds: 2 }) },
]

export const NEW_VALUES: ReadonlyArray<NewNode> = [
  { kind: "text", label: "Text", base: "text", make: () => ({ kind: "text", text: "" }) },
  { kind: "task", label: "Task", base: "task", make: () => ({ kind: "task" }) },
  { kind: "project_prompt", label: "Project prompt", base: "prompt", make: () => ({ kind: "project_prompt", which: "start" }) },
  { kind: "compose", label: "Compose", base: "compose", make: () => ({ kind: "compose", template: "{{a}}\n\n{{b}}" }) },
  { kind: "join", label: "Join", base: "join", make: () => ({ kind: "join", separator: "\n\n", count: 2 }) },
  { kind: "switch", label: "Switch", base: "switch", make: () => ({ kind: "switch", check: "has_pr" }) },
]

const COLUMNS = ["backlog", "todo", "in_progress", "in_review", "ready_for_merge", "needs_attention", "done"]
const listOf = <K, V>(m: Map<K, V[]>, key: K): V[] => {
  let l = m.get(key)
  if (!l) m.set(key, (l = []))
  return l
}
const rank = (n: WorkflowNode) => (n.kind === "trigger" ? -1 : n.kind === "column" ? COLUMNS.indexOf(n.status) + 1 || COLUMNS.length + 1 : COLUMNS.length + 2)
const byStart = (a: WorkflowNode, b: WorkflowNode) => rank(a) - rank(b) || a.x - b.x || a.y - b.y
const fromY = (n: WorkflowNode, e: WorkflowEdge) => (e.input !== undefined ? outY(n, e.port) : portY(Math.max(0, portsOf(n).indexOf(e.port))))
const toY = (n: WorkflowNode, e: WorkflowEdge) => (e.input !== undefined ? inY(n, e.input) : IN_Y)

export function arrange(graph: WorkflowGraph): WorkflowGraph {
  const { nodes } = graph
  if (!nodes.length) return graph
  const byId = new Map(nodes.map((n) => [n.id, n]))
  const data = (id: string) => {
    const n = byId.get(id)
    return !!n && isDataNode(n)
  }
  const edges = graph.edges.filter((e) => byId.has(e.from) && byId.has(e.to) && e.from !== e.to)
  const flow = edges.filter((e) => e.input === undefined && !data(e.from) && !data(e.to))
  const wires = edges.filter((e) => e.input !== undefined)
  const steps = nodes.filter((n) => !isDataNode(n))

  const out = new Map<string, WorkflowEdge[]>()
  for (const e of flow) listOf(out, e.from).push(e)
  const into = new Set(flow.map((e) => e.to))
  const back = new Set<WorkflowEdge>()
  const state = new Map<string, "open" | "done">()
  const walk = (id: string) => {
    state.set(id, "open")
    for (const e of out.get(id) ?? []) {
      const s = state.get(e.to)
      if (s === "open") back.add(e)
      else if (!s) walk(e.to)
    }
    state.set(id, "done")
  }
  for (const r of [...steps.filter((n) => !into.has(n.id)).toSorted(byStart), ...steps.toSorted(byStart)]) if (!state.has(r.id)) walk(r.id)

  const col = new Map<string, number>()
  const ins = new Map<string, WorkflowEdge[]>()
  for (const e of flow) if (!back.has(e)) listOf(ins, e.to).push(e)
  const stepCol = (id: string): number => {
    const known = col.get(id)
    if (known !== undefined) return known
    col.set(id, 0)
    const c = Math.max(0, ...(ins.get(id) ?? []).map((e) => stepCol(e.from) + 1))
    col.set(id, c)
    return c
  }
  for (const n of steps) stepCol(n.id)
  const uses = new Map<string, string[]>()
  for (const e of wires) listOf(uses, e.from).push(e.to)
  const seen = new Set<string>()
  const valueCol = (id: string): number => {
    const known = col.get(id)
    if (known !== undefined) return known
    if (seen.has(id)) return 0
    seen.add(id)
    const to = uses.get(id) ?? []
    const c = to.length ? Math.min(...to.map((t) => (data(t) ? valueCol(t) : stepCol(t)) - 1)) : 0
    col.set(id, c)
    return c
  }
  for (const n of nodes) if (isDataNode(n)) valueCol(n.id)
  const least = Math.min(...col.values())
  const columns: Array<WorkflowNode[] | undefined> = []
  for (const n of nodes) (columns[(col.get(n.id) ?? 0) - least] ??= []).push(n)
  for (const c of columns) c?.sort((a, b) => a.y - b.y || a.x - b.x)

  const place = new Map<string, Pt>()
  const at = (id: string) => {
    let p = place.get(id)
    if (!p) place.set(id, (p = { x: 20, y: 20 }))
    return p
  }
  columns.forEach((c, i) => {
    let y = 20
    for (const n of c ?? []) {
      place.set(n.id, { x: 20 + i * (NODE_W + 90), y })
      y += nodeH(n) + 30
    }
  })
  const ends = edges.filter((e) => !back.has(e))
  const level = (n: WorkflowNode, fromLeft: boolean): number | null => {
    const ys: number[] = []
    for (const e of ends) {
      const from = byId.get(e.from)
      const to = byId.get(e.to)
      if (!from || !to) continue
      if (fromLeft && e.to === n.id) ys.push(at(e.from).y + fromY(from, e) - toY(n, e))
      if (!fromLeft && e.from === n.id) ys.push(at(e.to).y + toY(to, e) - fromY(n, e))
    }
    return ys.length ? ys.reduce((a, b) => a + b, 0) / ys.length : null
  }
  const sweep = (c: WorkflowNode[], fromLeft: boolean) => {
    const wanted = new Map(c.map((n) => [n.id, level(n, fromLeft) ?? at(n.id).y]))
    c.sort((a, b) => (wanted.get(a.id) ?? 0) - (wanted.get(b.id) ?? 0))
    let next = 20
    for (const n of c) {
      const y = Math.max(next, Math.round((wanted.get(n.id) ?? 0) / 10) * 10)
      at(n.id).y = y
      next = y + nodeH(n) + 30
    }
  }
  const filled = columns.filter((c): c is WorkflowNode[] => !!c)
  for (let i = 0; i < 8; i++) {
    for (const c of filled.slice(1)) sweep(c, true)
    for (const c of filled.slice(0, -1).toReversed()) sweep(c, false)
  }
  for (const c of filled.slice(1)) sweep(c, true)
  const top = Math.min(...[...place.values()].map((p) => p.y))
  return { nodes: nodes.map((n) => Object.assign({}, n, { x: at(n.id).x, y: at(n.id).y - top + 20 })), edges: graph.edges }
}
