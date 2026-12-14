import { isDataNode, workflowWire, type WorkflowGraph, type WorkflowNode } from "@huntaway/contracts"
import { clsx } from "clsx"
import type { Dispatch, RefObject, SetStateAction } from "react"
import { Button } from "../../ui"
import {
  arrange,
  edgePath,
  IN_Y,
  insOf,
  inY,
  NODE_W,
  nodeH,
  outsOf,
  outY,
  PORT_H,
  portsOf,
  portY,
  type Gesture,
  type Places,
  type Pt,
  type Selection,
  type View,
} from "./graph"
import { dataLabel, KIND_STYLE, nodeText, nodeTitle, ownText, PORT_LABELS, portLabel } from "./text"

export interface CanvasView {
  inner: RefObject<HTMLDivElement | null>
  scroller: RefObject<HTMLDivElement | null>
  view: View
  at: (e: { clientX: number; clientY: number }) => Pt
  zoomTo: (k: number, cx?: number, cy?: number) => void
  fit: (g: WorkflowGraph) => void
}

export function Canvas(p: {
  graph: WorkflowGraph
  setGraph: Dispatch<SetStateAction<WorkflowGraph>>
  places: Places
  canvas: CanvasView
  sel: Selection
  setSel: (sel: Selection) => void
  selected: WorkflowNode | undefined
  gesture: Gesture
  setGesture: (g: Gesture) => void
}) {
  const {
    graph,
    setGraph,
    places: { byId, width, height, portPos, outPos },
    canvas: { inner, scroller, view, at, zoomTo, fit },
    sel,
    setSel,
    selected,
    gesture,
    setGesture,
  } = p
  const linking = gesture?.kind === "link" ? gesture : null
  const linkFrom = linking ? byId.get(linking.from) : undefined
  const linkAt = linking && linkFrom ? (linking.data ? outPos(linkFrom, linking.port) : portPos(linkFrom, linking.port)) : null
  return (
    <div
      ref={scroller}
      data-testid="workflow-viewport"
      className={clsx(
        "relative h-[460px] min-w-0 flex-1 touch-none overflow-hidden rounded-md border border-line bg-[radial-gradient(circle,rgba(255,255,255,0.06)_1px,transparent_1px)]",
        gesture?.kind === "pan" ? "cursor-grabbing" : gesture?.kind === "cut" ? "cursor-crosshair" : "cursor-default",
      )}
      style={{ backgroundSize: `${20 * view.k}px ${20 * view.k}px`, backgroundPosition: `${view.x}px ${view.y}px` }}
      onContextMenu={(e) => e.preventDefault()}
      onPointerDown={(e) => {
        const background = e.target === e.currentTarget || e.target === inner.current || (e.target instanceof Element && e.target.tagName === "svg")
        if (e.button === 2) {
          e.preventDefault()
          setGesture({ kind: "cut", pts: [at(e)] })
        } else if (e.button === 1 || (e.button === 0 && background)) {
          e.preventDefault()
          if (e.button === 0) setSel(null)
          setGesture({ kind: "pan", sx: e.clientX, sy: e.clientY, ox: view.x, oy: view.y })
        }
      }}
    >
      <div
        ref={inner}
        className="absolute top-0 left-0 select-none"
        style={{ width, height, transform: `translate(${view.x}px, ${view.y}px) scale(${view.k})`, transformOrigin: "0 0" }}
        data-testid="workflow-canvas"
      >
        <svg className="pointer-events-none absolute inset-0 overflow-visible" width={width} height={height}>
          {graph.edges.map((e, i) => {
            const a = byId.get(e.from)
            const b = byId.get(e.to)
            if (!a || !b) return null
            const data = e.input !== undefined
            const pt = data ? outPos(a, e.port) : portPos(a, e.port)
            const d = edgePath(pt.x, pt.y, b.x, b.y + (data ? inY(b, e.input) : IN_Y))
            const on = sel && "edge" in sel && sel.edge === i
            return (
              <g
                key={`${e.from}-${e.port}-${e.to}-${e.input ?? ""}`}
                className="pointer-events-auto cursor-pointer"
                onPointerDown={(ev) => {
                  if (ev.button !== 0) return
                  ev.stopPropagation()
                  setSel({ edge: i })
                }}
              >
                <path
                  d={d}
                  fill="none"
                  stroke="transparent"
                  strokeWidth={12}
                  data-edge={data ? `${e.from}.${e.port}->${e.to}.${e.input}` : `${e.from}.${e.port}->${e.to}`}
                />
                <path
                  d={d}
                  fill="none"
                  className={on ? "stroke-accent" : data ? "stroke-amber-400/70" : "stroke-line-strong"}
                  strokeWidth={on ? 2.5 : data ? 1.5 : 1.75}
                />
              </g>
            )
          })}
          {linking && linkAt && (
            <path
              d={edgePath(linkAt.x, linkAt.y, linking.x, linking.y)}
              fill="none"
              className={linking.data ? "stroke-amber-400" : "stroke-accent"}
              strokeWidth={1.75}
              strokeDasharray="4 3"
            />
          )}
          {gesture?.kind === "cut" && (
            <polyline
              points={gesture.pts.map((pt) => `${pt.x},${pt.y}`).join(" ")}
              fill="none"
              className="stroke-red-400"
              strokeWidth={1.5 / view.k}
              strokeDasharray={`${5 / view.k} ${4 / view.k}`}
              data-testid="workflow-cut"
            />
          )}
        </svg>
        {graph.nodes.map((n) => (
          <CanvasNode key={n.id} node={n} graph={graph} byId={byId} selected={selected?.id === n.id} at={at} setSel={setSel} setGesture={setGesture} />
        ))}
      </div>
      <div
        className="absolute right-2 bottom-2 flex items-center gap-0.5 rounded-md border border-line bg-panel/90 p-0.5 text-[11.5px] shadow-sm"
        onPointerDown={(e) => e.stopPropagation()}
      >
        <Button size="sm" variant="ghost" title="Zoom out" onClick={() => zoomTo(view.k / 1.25)}>
          −
        </Button>
        <button
          type="button"
          className="w-11 text-center text-muted tabular-nums hover:text-fg"
          title="Back to 100%"
          data-testid="workflow-zoom"
          onClick={() => zoomTo(1)}
        >
          {Math.round(view.k * 100)}%
        </button>
        <Button size="sm" variant="ghost" title="Zoom in" onClick={() => zoomTo(view.k * 1.25)}>
          +
        </Button>
        <Button size="sm" variant="ghost" title="Fit the whole workflow in view" onClick={() => fit(graph)}>
          Fit
        </Button>
        <Button
          size="sm"
          variant="ghost"
          title="Lay the nodes out in columns along the way a run goes, so few wires cross"
          onClick={() => {
            const g = arrange(graph)
            setGraph(g)
            fit(g)
          }}
        >
          Arrange
        </Button>
      </div>
    </div>
  )
}

function CanvasNode(p: {
  node: WorkflowNode
  graph: WorkflowGraph
  byId: ReadonlyMap<string, WorkflowNode>
  selected: boolean
  at: (e: { clientX: number; clientY: number }) => Pt
  setSel: (sel: Selection) => void
  setGesture: (g: Gesture) => void
}) {
  const { node: n, graph, byId, at, setSel, setGesture } = p
  const style = KIND_STYLE[n.kind]
  const text = nodeText(n, graph)
  const startLink = (port: string, data: boolean) => (e: React.PointerEvent) => {
    if (e.button !== 0) return
    e.stopPropagation()
    const pt = at(e)
    setGesture({ kind: "link", from: n.id, port, data, x: pt.x, y: pt.y })
  }
  return (
    <div
      data-node={n.id}
      className={clsx(
        "absolute cursor-grab rounded-md border bg-panel shadow-sm active:cursor-grabbing",
        p.selected ? "border-accent ring-2 ring-accent/20" : "border-line-strong",
      )}
      style={{ left: n.x, top: n.y, width: NODE_W, height: nodeH(n) }}
      onPointerDown={(e) => {
        if (e.button !== 0) return
        e.stopPropagation()
        setSel({ node: n.id })
        const pt = at(e)
        setGesture({ kind: "move", id: n.id, dx: pt.x - n.x, dy: pt.y - n.y })
      }}
    >
      {n.kind !== "trigger" && !isDataNode(n) && (
        <span className="absolute -left-1.5 h-3 w-3 rounded-full border border-line-strong bg-raised" style={{ top: IN_Y - 6 }} />
      )}
      <div className="space-y-0.5 px-2.5 pt-1.5">
        <div className={clsx("flex items-center gap-1.5 text-[12.5px] font-medium", style.tone)}>
          {style.icon}
          <span className="truncate text-fg">{nodeTitle(n)}</span>
          {n.join === "all" && <span className="ml-auto text-[10.5px] text-faint">all inputs</span>}
        </div>
        <div className="truncate text-[11px] text-faint" title={text}>
          {text}
        </div>
      </div>
      {portsOf(n).map((port, i) => (
        <div key={port} className="absolute right-0 flex items-center gap-1.5 text-[11px] text-muted" style={{ top: portY(i) - PORT_H / 2, height: PORT_H }}>
          <span>{portLabel(n, port)}</span>
          <span
            role="button"
            aria-label={`Connect ${nodeTitle(n)}: ${PORT_LABELS[port] ?? port}`}
            data-port={`${n.id}.${port}`}
            className={clsx(
              "-mr-1.5 h-3 w-3 cursor-crosshair rounded-full border",
              graph.edges.some((e) => e.from === n.id && e.port === port) ? "border-accent bg-accent" : "border-line-strong bg-raised hover:border-accent",
            )}
            onPointerDown={startLink(port, false)}
          />
        </div>
      ))}
      {outsOf(n).map((k) => (
        <div
          key={`out-${k}`}
          className="absolute right-0 flex items-center gap-1.5 text-[11px] text-amber-200/80"
          style={{ top: outY(n, k) - PORT_H / 2, height: PORT_H }}
        >
          <span>{dataLabel(k)}</span>
          <span
            role="button"
            aria-label={`Wire ${nodeTitle(n)}: ${dataLabel(k)}`}
            data-output={`${n.id}.${k}`}
            className={clsx(
              "-mr-1.5 h-2.5 w-2.5 rotate-45 cursor-crosshair border",
              graph.edges.some((e) => e.input !== undefined && e.from === n.id && e.port === k)
                ? "border-amber-400 bg-amber-400"
                : "border-amber-400/70 bg-raised hover:bg-amber-400/60",
            )}
            onPointerDown={startLink(k, true)}
          />
        </div>
      ))}
      {insOf(n).map((k) => {
        const w = workflowWire(graph, n.id, k)
        return (
          <div
            key={`in-${k}`}
            data-input={`${n.id}.${k}`}
            className="absolute left-0 flex w-full items-center gap-1.5 pr-2 text-[11px] text-amber-200/80"
            style={{ top: inY(n, k) - PORT_H / 2, height: PORT_H }}
          >
            <span className={clsx("-ml-1.5 h-2.5 w-2.5 shrink-0 rotate-45 border", w ? "border-amber-400 bg-amber-400" : "border-amber-400/70 bg-raised")} />
            <span className="shrink-0">{dataLabel(k)}</span>
            <span className="truncate text-faint">{w ? `← ${nodeTitle(byId.get(w.from) ?? n)} · ${dataLabel(w.port)}` : ownText(n, k)}</span>
          </div>
        )
      })}
    </div>
  )
}
