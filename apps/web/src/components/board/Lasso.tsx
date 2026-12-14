import { Fence, X } from "lucide-react"
import { useEffect, useState, type MouseEvent as ReactMouseEvent } from "react"
import { clipped, polygonHitsRect, reach, type Point, type Rect } from "../../lasso"
import { useSelection } from "../../selection"
import { Button, IconButton } from "../ui"

function visibleRect(el: HTMLElement, root: HTMLElement): Rect | null {
  let rect: Rect | null = el.getBoundingClientRect()
  for (let p = el.parentElement; p && rect; p = p.parentElement) {
    const style = getComputedStyle(p)
    if (style.overflowX !== "visible" || style.overflowY !== "visible") rect = clipped(rect, p.getBoundingClientRect())
    if (p === root) break
  }
  return rect
}

export function useLasso(root: HTMLElement | null): Point[] | null {
  const [path, setPath] = useState<Point[] | null>(null)
  useEffect(() => {
    if (!root) return undefined
    let drawing: { points: Point[]; base: ReadonlySet<string>; add: boolean; target: Element | null } | null = null
    let frame = 0
    const pick = () => {
      frame = 0
      if (!drawing) return
      const ids: string[] = []
      for (const el of root.querySelectorAll<HTMLElement>("[data-task]")) {
        const rect = visibleRect(el, root)
        if (rect && polygonHitsRect(drawing.points, rect) && el.dataset.task) ids.push(el.dataset.task)
      }
      useSelection.getState().set(drawing.add ? [...drawing.base, ...ids] : ids)
    }
    const stop = () => {
      cancelAnimationFrame(frame)
      frame = 0
      drawing = null
      document.body.classList.remove("select-none")
      setPath(null)
    }
    const down = (e: PointerEvent) => {
      if (
        e.button !== 2 ||
        !e.ctrlKey ||
        e.pointerType === "touch" ||
        (e.target instanceof Element && e.target.closest("input, textarea, [role=combobox], [contenteditable], [data-modal], [data-task-modal]"))
      )
        return
      e.preventDefault()
      drawing = {
        points: [{ x: e.clientX, y: e.clientY }],
        base: useSelection.getState().ids,
        add: e.shiftKey,
        target: e.target instanceof Element ? e.target : null,
      }
      document.body.classList.add("select-none")
      setPath(drawing.points)
    }
    const move = (e: PointerEvent) => {
      if (!drawing) return
      if (!(e.buttons & 2)) return stop()
      const last = drawing.points.at(-1)
      if (last && Math.hypot(e.clientX - last.x, e.clientY - last.y) < 3) return
      drawing.points = [...drawing.points, { x: e.clientX, y: e.clientY }]
      setPath(drawing.points)
      frame ||= requestAnimationFrame(pick)
    }
    const up = (e: PointerEvent) => {
      if (!drawing || e.button !== 2) return
      const { points, base, target } = drawing
      if (reach(points) < 6) {
        const id = target?.closest<HTMLElement>("[data-task]")?.dataset.task
        const next = new Set(base)
        if (id && !next.delete(id)) next.add(id)
        useSelection.getState().set(next)
      } else {
        pick()
      }
      stop()
    }
    const menu = (e: MouseEvent) => {
      if (!e.ctrlKey) return
      e.preventDefault()
      e.stopPropagation()
    }
    root.addEventListener("pointerdown", down, true)
    root.addEventListener("contextmenu", menu, true)
    window.addEventListener("pointermove", move)
    window.addEventListener("pointerup", up)
    window.addEventListener("pointercancel", stop)
    return () => {
      root.removeEventListener("pointerdown", down, true)
      root.removeEventListener("contextmenu", menu, true)
      window.removeEventListener("pointermove", move)
      window.removeEventListener("pointerup", up)
      window.removeEventListener("pointercancel", stop)
      stop()
    }
  }, [root])
  return path
}

export function LassoPath({ path }: { path: Point[] | null }) {
  if (!path || path.length < 2) return null
  return (
    <svg data-lasso className="pointer-events-none fixed inset-0 z-[60] h-full w-full text-accent" aria-hidden>
      <polygon
        points={path.map((p) => `${p.x},${p.y}`).join(" ")}
        fill="currentColor"
        fillOpacity={0.08}
        stroke="currentColor"
        strokeWidth={1.5}
        strokeDasharray="5 4"
        strokeLinejoin="round"
      />
    </svg>
  )
}

export function useClearSelection(active: boolean) {
  useEffect(() => {
    if (!active) return undefined
    const onKey = (e: KeyboardEvent) => {
      if (
        e.key === "Escape" &&
        !document.querySelector("[data-modal], [data-task-modal]") &&
        !(e.target instanceof Element && e.target.closest("input, textarea, [role=combobox], [contenteditable]"))
      )
        useSelection.getState().clear()
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [active])
  useEffect(() => () => useSelection.getState().clear(), [])
}

export function SelectionBar({
  count,
  onClear,
  onPen,
}: {
  count: number
  onClear: () => void
  onPen?: ((e: ReactMouseEvent<HTMLButtonElement>) => void) | undefined
}) {
  if (!count) return null
  return (
    <div
      data-selection-bar
      role="toolbar"
      aria-label="Picked tasks"
      className="fixed bottom-6 left-1/2 z-50 flex -translate-x-1/2 items-center gap-2 rounded-xl border border-line-strong bg-panel px-3 py-2 text-[12.5px] shadow-2xl shadow-black/50 narrow:bottom-4"
    >
      <span className="text-fg">
        {count} task{count === 1 ? "" : "s"} picked
      </span>
      {onPen && (
        <Button size="sm" variant="primary" onClick={onPen} title="Put the picked tasks in a pen, or take them out">
          <Fence size={13} /> Pen
        </Button>
      )}
      <IconButton className="h-7 w-7" title="Let go of the picked tasks (Esc)" onClick={onClear}>
        <X size={14} />
      </IconButton>
    </div>
  )
}
