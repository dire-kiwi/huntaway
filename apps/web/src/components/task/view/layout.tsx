import { Maximize2, Minimize2, X } from "lucide-react"
import { useLayoutEffect, useState } from "react"
import { useNarrow } from "../../../narrow"
import { closeTask, closeTaskModal, setPanelExpanded } from "../../../state/route"
import { IconButton } from "../../ui"

export type Tab = string
export type Mode = "page" | "panel" | "expanded" | "modal"

const WIDE = 880
const TITLE_MIN = 120

export function useWide() {
  const [el, setEl] = useState<HTMLElement | null>(null)
  const [width, setWidth] = useState<number | null>(null)
  const narrow = useNarrow()
  useLayoutEffect(() => {
    if (!el) return undefined
    const ro = new ResizeObserver(([e]) => {
      if (e) setWidth(e.contentRect.width)
    })
    ro.observe(el)
    return () => ro.disconnect()
  }, [el])
  return [setEl, width === null ? !narrow : width >= WIDE, width] as const
}

export function useControlsFit(wide: boolean, width: number | null, reset: string) {
  const [row, setRow] = useState<HTMLElement | null>(null)
  const [need, setNeed] = useState({ reset, px: 0 })
  const inRow = wide && (width === null || need.reset !== reset || width >= need.px)
  useLayoutEffect(() => {
    if (!row || !inRow) return undefined
    const check = () => {
      const title = row.querySelector("h1")
      if (!title) return
      const short = Math.min(TITLE_MIN, title.scrollWidth) - title.clientWidth + Math.max(0, row.scrollWidth - row.clientWidth)
      if (short > 0) setNeed({ reset, px: row.getBoundingClientRect().width + short })
    }
    const ro = new ResizeObserver(check)
    const watch = () => {
      ro.observe(row)
      for (const el of row.children) ro.observe(el)
    }
    watch()
    const mo = new MutationObserver(() => {
      watch()
      check()
    })
    mo.observe(row, { childList: true, subtree: true, characterData: true })
    return () => {
      ro.disconnect()
      mo.disconnect()
    }
  }, [row, inRow, reset])
  return [setRow, inRow] as const
}

export function PanelButtons({ mode }: { mode: Exclude<Mode, "page"> }) {
  const expanded = mode === "expanded"
  if (useNarrow()) return null
  return (
    <div className="no-drag flex shrink-0 items-center gap-0.5">
      {mode !== "modal" && (
        <IconButton title={expanded ? "Collapse into the side panel" : "Expand into a dialog"} onClick={() => setPanelExpanded(!expanded)}>
          {expanded ? <Minimize2 size={14} /> : <Maximize2 size={14} />}
        </IconButton>
      )}
      <IconButton title="Close (Esc)" onClick={() => (mode === "modal" ? closeTaskModal() : closeTask())}>
        <X size={16} />
      </IconButton>
    </div>
  )
}
