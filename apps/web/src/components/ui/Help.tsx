import { clsx } from "clsx"
import { CircleHelp } from "lucide-react"
import { useId, useLayoutEffect, useRef, useState, type ReactNode } from "react"
import { useDismiss } from "./hooks"

const EDGE = 8

export function Help({ label, children, className }: { label: string; children: ReactNode; className?: string | undefined }) {
  const [shown, setShown] = useState<"hover" | "pinned" | null>(null)
  const open = shown !== null
  const root = useDismiss<HTMLSpanElement>(open, () => setShown(null))
  const button = useRef<HTMLButtonElement>(null)
  const popover = useRef<HTMLSpanElement>(null)
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null)
  const id = useId()
  useLayoutEffect(() => {
    if (!open) return undefined
    const place = () => {
      const b = button.current?.getBoundingClientRect()
      const p = popover.current?.getBoundingClientRect()
      if (!b || !p) return
      const under = b.bottom + p.height + EDGE <= window.innerHeight || b.top - p.height < EDGE
      setPos({ left: Math.max(EDGE, Math.min(b.left - 10, window.innerWidth - p.width - EDGE)), top: under ? b.bottom : b.top - p.height })
    }
    place()
    window.addEventListener("scroll", place, true)
    window.addEventListener("resize", place)
    return () => {
      window.removeEventListener("scroll", place, true)
      window.removeEventListener("resize", place)
    }
  }, [open])
  return (
    <span
      ref={root}
      className={clsx("inline-flex", className)}
      onPointerEnter={(e) => e.pointerType === "mouse" && setShown((s) => s ?? "hover")}
      onPointerLeave={() => setShown((s) => (s === "hover" ? null : s))}
      onBlur={(e) => {
        if (e.relatedTarget instanceof Node && !e.currentTarget.contains(e.relatedTarget)) setShown(null)
      }}
    >
      <button
        ref={button}
        type="button"
        aria-label={`Help: ${label}`}
        aria-expanded={open}
        aria-describedby={open ? id : undefined}
        onClick={() => setShown(shown === "pinned" ? null : "pinned")}
        onFocus={(e) => e.currentTarget.matches(":focus-visible") && setShown((s) => s ?? "hover")}
        className={clsx(
          "inline-flex h-4 w-4 items-center justify-center rounded-full outline-none transition-colors hover:text-fg focus-visible:ring-2 focus-visible:ring-accent/40",
          open ? "text-fg" : "text-faint",
        )}
      >
        <CircleHelp size={13} />
      </button>
      {open && (
        <span
          ref={popover}
          id={id}
          role="tooltip"
          className={clsx("fixed z-50 block w-80 max-w-[calc(100vw-16px)] py-1.5", !pos && "invisible")}
          style={pos ?? { left: 0, top: 0 }}
        >
          <span className="block space-y-1.5 rounded-lg border border-line-strong bg-panel-2 px-3 py-2 text-left text-[12px] font-normal leading-relaxed text-muted shadow-xl shadow-black/50 [&_code]:font-mono [&_code]:text-[11.5px] [&_code]:text-fg">
            {children}
          </span>
        </span>
      )}
    </span>
  )
}
