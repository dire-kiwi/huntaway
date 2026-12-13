import { mutate, type HostProject as Project } from "@huntaway/client"
import {
  isDataNode,
  ProjectId,
  WORKFLOW_PATHS,
  workflowDataInputs,
  type Workflow,
  type WorkflowEdge,
  type WorkflowGraph,
  type WorkflowNode,
} from "@huntaway/contracts"
import { Exit } from "effect"
import { Trash2 } from "lucide-react"
import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState } from "react"
import { exitError, useAction } from "../../../state/mutation"
import { Button, Field, Input, Modal, Toggle, toJson, useConfirm } from "../../ui"
import { Canvas } from "./Canvas"
import {
  afterMerge,
  cutCrosses,
  dataLoop,
  edgePoints,
  freeSpot,
  freshId,
  insOf,
  MAX_ZOOM,
  MIN_ZOOM,
  NEW_NODES,
  NEW_VALUES,
  NODE_W,
  nodeH,
  patchNode,
  placement,
  reaches,
  type Gesture,
  type NewNode,
  type NodePatch,
  type Pt,
  type Selection,
  type View,
} from "./graph"
import { NodeInspector } from "./NodeInspector"
import { dataLabel, KIND_STYLE, nodeTitle, portLabel } from "./text"

const MAX_NODES = 80
const titleOf = (n: WorkflowNode | undefined, id: string) => (n ? nodeTitle(n) : id)

export function WorkflowEditor(p: {
  project: Project
  workflow: Workflow | null
  initialName: string
  initialGraph: WorkflowGraph
  onSaved: (enabled: boolean) => void
  onClose: () => void
}) {
  const { project, workflow, initialName, initialGraph, onSaved, onClose } = p
  const [err, setErr] = useState<string | null>(null)
  const [name, setName] = useState(initialName)
  const [enabled, setEnabled] = useState(workflow?.enabled ?? true)
  const [{ busy }, run] = useAction()
  const confirm = useConfirm()

  const inner = useRef<HTMLDivElement>(null)
  const scroller = useRef<HTMLDivElement>(null)
  const [view, setView] = useState<View>(() => {
    const ns = initialGraph.nodes
    const out = (c: number[]) => (ns.length && Math.min(...c) < 0 ? 20 - Math.min(...c) : 0)
    return { x: out(ns.map((n) => n.x)), y: out(ns.map((n) => n.y)), k: 1 }
  })
  const viewRef = useRef(view)
  useLayoutEffect(() => {
    viewRef.current = view
  }, [view])
  const at = (e: { clientX: number; clientY: number }): Pt => {
    const r = inner.current?.getBoundingClientRect() ?? { left: 0, top: 0 }
    return { x: (e.clientX - r.left) / viewRef.current.k, y: (e.clientY - r.top) / viewRef.current.k }
  }
  const zoomTo = (k: number, cx?: number, cy?: number) =>
    setView((v) => {
      const el = scroller.current
      const nk = Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, k))
      const [px, py] = [cx ?? (el?.clientWidth ?? 800) / 2, cy ?? (el?.clientHeight ?? 460) / 2]
      return { k: nk, x: px - ((px - v.x) * nk) / v.k, y: py - ((py - v.y) * nk) / v.k }
    })
  const fit = (g: WorkflowGraph) => {
    const el = scroller.current
    if (!el || !g.nodes.length) return setView({ x: 0, y: 0, k: 1 })
    const [minX, minY] = [Math.min(...g.nodes.map((n) => n.x)), Math.min(...g.nodes.map((n) => n.y))]
    const [maxX, maxY] = [Math.max(...g.nodes.map((n) => n.x + NODE_W)), Math.max(...g.nodes.map((n) => n.y + nodeH(n)))]
    const k = Math.min(1, Math.max(MIN_ZOOM, Math.min((el.clientWidth - 60) / (maxX - minX), (el.clientHeight - 60) / (maxY - minY))))
    return setView({ k, x: (el.clientWidth - (maxX - minX) * k) / 2 - minX * k, y: (el.clientHeight - (maxY - minY) * k) / 2 - minY * k })
  }
  const onWheel = useEffectEvent((e: WheelEvent) => {
    const el = scroller.current
    if (!el) return
    e.preventDefault()
    const r = el.getBoundingClientRect()
    zoomTo(viewRef.current.k * Math.exp(-(e.deltaMode === 1 ? e.deltaY * 16 : e.deltaY) * 0.0015), e.clientX - r.left, e.clientY - r.top)
  })
  useEffect(() => {
    const el = scroller.current
    if (!el) return undefined
    const wheel = (e: WheelEvent) => onWheel(e)
    el.addEventListener("wheel", wheel, { passive: false })
    return () => el.removeEventListener("wheel", wheel)
  }, [])

  const [graph, setGraph] = useState<WorkflowGraph>(() => structuredClone(initialGraph))
  const [sel, setSel] = useState<Selection>(() => ({ node: initialGraph.nodes.find((n) => n.kind === "trigger" || n.kind === "column")?.id ?? "" }))
  const places = placement(graph)
  const { byId } = places

  const connect = (from: string, port: string, to: string) => {
    setErr(null)
    const target = byId.get(to)
    if (!target || to === from) return
    if (target.kind === "trigger") return setErr("Nothing goes into the start: it's where a run begins.")
    if (isDataNode(target)) return setErr(`${nodeTitle(target)} gives values: wire a value into one of its inputs instead.`)
    if (target.kind === "column" && target.status === "done" && !afterMerge(graph).has(from))
      return setErr("Only Ready for merge's done, and the steps after it, go into Done: a task is done once it's merged.")
    if (graph.edges.some((e) => e.from === from && e.port === port && e.to === to)) return
    if (reaches(graph, to, from))
      return setErr("That would make a loop. To go round again, go through a column, or send to the task's agent: its next turn starts the workflow again.")
    setGraph((g) => ({ nodes: g.nodes, edges: [...g.edges, { from, port, to }] }))
  }
  const connectData = (from: string, port: string, to: string, input: string) => {
    setErr(null)
    const source = byId.get(from)
    if (from === to && source && isDataNode(source)) return
    if (dataLoop(graph, from, to)) return setErr("That would make the value depend on itself.")
    setGraph((g) => ({ nodes: g.nodes, edges: [...g.edges.filter((e) => !(e.to === to && e.input === input)), { from, port, to, input }] }))
  }
  const unwire = (to: string, input: string) => setGraph((g) => ({ nodes: g.nodes, edges: g.edges.filter((e) => !(e.to === to && e.input === input)) }))
  const addNode = (spec: Pick<NewNode, "base" | "make">) => {
    const id = freshId(graph, spec.base)
    const made: WorkflowNode = { ...spec.make(graph), id, x: 0, y: 0 }
    const el = scroller.current
    const v = viewRef.current
    const spot = freeSpot(graph, nodeH(made), {
      left: -v.x / v.k,
      top: -v.y / v.k,
      width: (el?.clientWidth ?? 800) / v.k,
      height: (el?.clientHeight ?? 460) / v.k,
    })
    setGraph((g) => ({ nodes: [...g.nodes, { ...made, ...spot }], edges: g.edges }))
    setSel({ node: id })
  }
  const removeNode = (id: string) => {
    setGraph((g) => ({ nodes: g.nodes.filter((n) => n.id !== id), edges: g.edges.filter((e) => e.from !== id && e.to !== id) }))
    setSel(null)
  }
  const removeEdge = (i: number) => {
    setGraph((g) => ({ nodes: g.nodes, edges: g.edges.filter((_, k) => k !== i) }))
    setSel(null)
  }
  const removable = (n: WorkflowNode, g = graph) => n.kind !== "trigger" || g.nodes.some((x) => x.kind === "column")
  const updateNode = (id: string, patch: NodePatch) =>
    setGraph((g) => {
      const nodes = g.nodes.map((n) => (n.id === id ? patchNode(n, patch) : n))
      const changed = nodes.find((n) => n.id === id)
      const inputs = changed ? workflowDataInputs(changed) : []
      return { nodes, edges: g.edges.filter((e) => e.to !== id || e.input === undefined || inputs.includes(e.input)) }
    })
  const removePath = (id: string, i: number) => {
    setGraph((g) => ({
      nodes: g.nodes.map((n) => (n.id === id && n.kind === "split" ? { ...n, weights: n.weights.filter((_, k) => k !== i) } : n)),
      edges: g.edges.flatMap((e) => {
        const k = e.from === id && e.input === undefined ? WORKFLOW_PATHS.indexOf(e.port) : -1
        if (k < 0 || k < i) return [e]
        const port = WORKFLOW_PATHS[k - 1]
        return k === i || port === undefined ? [] : [{ ...e, port }]
      }),
    }))
    setSel({ node: id })
  }
  const renameNode = (id: string, raw: string) => {
    const next = raw.replace(/[^A-Za-z0-9_-]/g, "").slice(0, 40)
    if (!next || next === id || byId.has(next)) return
    setGraph((g) => ({
      nodes: g.nodes.map((n) => (n.id === id ? { ...n, id: next } : n)),
      edges: g.edges.map((e) => ({ ...e, from: e.from === id ? next : e.from, to: e.to === id ? next : e.to })),
    }))
    setSel({ node: next })
  }

  const [gesture, setGesture] = useState<Gesture>(null)
  const onMove = useEffectEvent((e: PointerEvent) => {
    if (!gesture) return
    const pt = at(e)
    if (gesture.kind === "move") {
      const [x, y] = [Math.round((pt.x - gesture.dx) / 10) * 10, Math.round((pt.y - gesture.dy) / 10) * 10]
      setGraph((g) => ({ nodes: g.nodes.map((n) => (n.id === gesture.id ? { ...n, x, y } : n)), edges: g.edges }))
    } else if (gesture.kind === "pan") setView((v) => ({ ...v, x: gesture.ox + e.clientX - gesture.sx, y: gesture.oy + e.clientY - gesture.sy }))
    else if (gesture.kind === "cut") setGesture({ ...gesture, pts: [...gesture.pts, pt] })
    else setGesture({ ...gesture, x: pt.x, y: pt.y })
  })
  const onUp = useEffectEvent((e: PointerEvent) => {
    if (gesture?.kind === "cut" && gesture.pts.length > 1) {
      const cut = gesture.pts
      const kept = graph.edges.filter((ed) => {
        const ends = places.edgeEnds(ed)
        return !ends || !cutCrosses(cut, edgePoints(ends.x1, ends.y1, ends.x2, ends.y2))
      })
      if (kept.length !== graph.edges.length) {
        setGraph((g) => ({ nodes: g.nodes, edges: kept }))
        setSel(null)
      }
    }
    if (gesture?.kind === "link") {
      const hit = document.elementFromPoint(e.clientX, e.clientY)
      if (gesture.data) {
        const socket = hit?.closest<HTMLElement>("[data-input]")?.dataset["input"]
        const nodeId = socket ? socket.slice(0, socket.lastIndexOf(".")) : hit?.closest<HTMLElement>("[data-node]")?.dataset["node"]
        const target = nodeId ? byId.get(nodeId) : undefined
        const input = socket ? socket.slice(socket.lastIndexOf(".") + 1) : target && insOf(target).length === 1 ? insOf(target)[0] : undefined
        if (nodeId && input) connectData(gesture.from, gesture.port, nodeId, input)
        else if (nodeId) setErr("Drop the value on one of the step's inputs (the diamonds on its left).")
      } else {
        const to = hit?.closest<HTMLElement>("[data-node]")?.dataset["node"]
        if (to) connect(gesture.from, gesture.port, to)
      }
    }
    setGesture(null)
  })
  const active = gesture !== null
  useEffect(() => {
    if (!active) return undefined
    const move = (e: PointerEvent) => onMove(e)
    const up = (e: PointerEvent) => onUp(e)
    window.addEventListener("pointermove", move)
    window.addEventListener("pointerup", up)
    return () => {
      window.removeEventListener("pointermove", move)
      window.removeEventListener("pointerup", up)
    }
  }, [active])

  const onKey = useEffectEvent((e: KeyboardEvent) => {
    if (!["Delete", "Backspace", "x", "X"].includes(e.key) || e.ctrlKey || e.metaKey || e.altKey) return
    const t = e.target instanceof HTMLElement ? e.target : null
    if (t && (t.isContentEditable || ["INPUT", "TEXTAREA"].includes(t.tagName) || t.role === "combobox")) return
    if (!sel) return
    if ("edge" in sel) {
      e.preventDefault()
      removeEdge(sel.edge)
      return
    }
    const n = byId.get(sel.node)
    if (n && removable(n, graph)) {
      e.preventDefault()
      removeNode(n.id)
    }
  })
  useEffect(() => {
    const key = (e: KeyboardEvent) => onKey(e)
    window.addEventListener("keydown", key)
    return () => window.removeEventListener("keydown", key)
  }, [])

  const dirty = name !== initialName || toJson(graph) !== toJson(initialGraph) || enabled !== (workflow?.enabled ?? true)
  const save = () => {
    setErr(null)
    if (!name.trim()) return setErr("Give it a name.")
    const change = workflow
      ? mutate("workflows.update", project.host_id, { id: workflow.id, patch: { name: name.trim(), graph, enabled } })
      : mutate("workflows.create", project.host_id, { workflow: { project_id: ProjectId.make(project.id), name: name.trim(), graph, enabled } })
    void run(change).then((exit) => {
      if (!Exit.isSuccess(exit)) return setErr(exitError(exit))
      onSaved(enabled)
      onClose()
    })
    return undefined
  }
  const close = () =>
    dirty
      ? confirm.ask({ title: "Discard changes", body: "Close the workflow without saving your changes?", action: "Discard", danger: true, onConfirm: onClose })
      : onClose()

  const selected = sel && "node" in sel ? byId.get(sel.node) : undefined
  const selectedEdge = sel && "edge" in sel ? graph.edges[sel.edge] : undefined
  const toolbar = (label: string, items: ReadonlyArray<NewNode>, hint: string) => (
    <div className="flex flex-wrap items-center gap-1.5">
      <span className="text-[12px] text-faint">{label}</span>
      {items.map((s) => (
        <Button key={s.label} size="sm" variant="ghost" disabled={graph.nodes.length >= MAX_NODES} onClick={() => addNode(s)}>
          <span className={KIND_STYLE[s.kind].tone}>{KIND_STYLE[s.kind].icon}</span> {s.label}
        </Button>
      ))}
      <span className="ml-auto text-[11.5px] text-faint">{hint}</span>
    </div>
  )

  return (
    <Modal title={workflow ? `Edit ${workflow.name}` : "New workflow"} onClose={close} onSubmit={save} width="max-w-[1400px]">
      <div className="space-y-3">
        <div className="flex flex-wrap items-end gap-4">
          <div className="min-w-60 flex-1">
            <Field label="Name">
              <Input value={name} onChange={(e) => setName(e.target.value)} placeholder="Review and summarise" autoFocus={!workflow} />
            </Field>
          </div>
          <div className="pb-1.5">
            <Toggle checked={enabled} onChange={setEnabled} label="On" />
          </div>
        </div>
        {toolbar(
          "Add a step:",
          NEW_NODES,
          "Drag from a step's outcome to another step to connect them. Right-drag across lines to cut them; Delete or X removes what's selected. Drag the background to pan, scroll to zoom.",
        )}
        {toolbar("Add a value:", NEW_VALUES, "Drag from a value (◆ on the right) to an input (◆ on the left) to build a prompt.")}
        <div className="flex min-h-0 gap-3 narrow:flex-col">
          <Canvas
            graph={graph}
            setGraph={setGraph}
            places={places}
            canvas={{ inner, scroller, view, at, zoomTo, fit }}
            sel={sel}
            setSel={setSel}
            selected={selected}
            gesture={gesture}
            setGesture={setGesture}
          />
          <div className="w-80 shrink-0 space-y-3 overflow-y-auto narrow:w-full md:max-h-[460px]" data-testid="workflow-inspector">
            {selected ? (
              <NodeInspector
                key={selected.id}
                project={project}
                node={selected}
                inputs={graph.edges.filter((e) => e.to === selected.id).length}
                graph={graph}
                onUnwire={(input) => unwire(selected.id, input)}
                onChange={(patch) => updateNode(selected.id, patch)}
                onRemovePath={(i) => removePath(selected.id, i)}
                onRename={(id) => renameNode(selected.id, id)}
                onRemove={removable(selected) ? () => removeNode(selected.id) : undefined}
              />
            ) : selectedEdge && sel && "edge" in sel ? (
              <EdgeInspector edge={selectedEdge} byId={byId} onRemove={() => removeEdge(sel.edge)} />
            ) : (
              <div className="space-y-2 text-[12px] text-faint">
                <p>Click a step to change it.</p>
                <p>
                  A step runs once a step before it ends on an outcome connected to it, or once all of them have (<i>all inputs</i>). One whose inputs can't
                  come is skipped.
                </p>
                <p>
                  A line into a <b>column</b> moves the task there, and the run goes on from that column once its work is done: what comes after a column is the
                  next run's. <b>Send to the task's agent</b> ends the run too: the agent's work then goes on from In progress. After its rounds, its{" "}
                  <i>out of rounds</i> outcome runs instead, or the task moves to Needs attention.
                </p>
              </div>
            )}
          </div>
        </div>
        {err && <div className="rounded bg-red-500/10 p-2 text-[12px] whitespace-pre-wrap text-red-300">{err}</div>}
        <div className="flex items-center justify-end gap-2">
          <Button variant="ghost" onClick={close}>
            Cancel
          </Button>
          <Button variant="primary" disabled={busy} onClick={save}>
            {workflow ? "Save" : "Create workflow"}
          </Button>
        </div>
      </div>
      {confirm.dialog}
    </Modal>
  )
}

function EdgeInspector({ edge, byId, onRemove }: { edge: WorkflowEdge; byId: ReadonlyMap<string, WorkflowNode>; onRemove: () => void }) {
  const [from, to] = [byId.get(edge.from), byId.get(edge.to)]
  return (
    <div className="space-y-2 text-[12.5px]">
      <div className="font-medium">{edge.input !== undefined ? "Wire" : "Connection"}</div>
      <div className="text-muted">
        {edge.input !== undefined ? (
          <>
            <b>{titleOf(from, edge.from)}</b>'s <i>{dataLabel(edge.port)}</i> goes into <b>{titleOf(to, edge.to)}</b>'s <i>{dataLabel(edge.input)}</i>.
          </>
        ) : (
          <>
            When <b>{titleOf(from, edge.from)}</b> ends with <i>{portLabel(from, edge.port)}</i>, <b>{titleOf(to, edge.to)}</b> runs.
          </>
        )}
      </div>
      <Button size="sm" variant="ghost" onClick={onRemove}>
        <Trash2 size={12} /> Remove
      </Button>
    </div>
  )
}
