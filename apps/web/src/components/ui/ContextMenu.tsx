import { clsx } from "clsx"
import { Check, ChevronRight } from "lucide-react"
import { createContext, Fragment, useCallback, useContext, useEffect, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react"
import { useNarrow } from "../../narrow"
import { after } from "../../state/timers"

export type MenuItem = {
  label: ReactNode
  checked?: boolean | undefined
  divider?: boolean | undefined
  danger?: boolean | undefined
  items?: MenuItem[] | undefined
  onSelect?: (() => void) | undefined
}

const Refit = createContext<() => HTMLElement | null>(() => null)
const ownItems = (menu: Element) => [...menu.querySelectorAll<HTMLElement>("[role^=menuitem]")].filter((el) => el.closest("[role=menu]") === menu)
const focusMenu = (el: HTMLElement) => (el.querySelector<HTMLElement>("[aria-checked=true]") ?? el.querySelector<HTMLElement>("[role^=menuitem]"))?.focus()
const panelClass = "fixed z-50 min-w-44 rounded-lg border border-line bg-panel p-1 shadow-2xl shadow-black/50 max-h-[calc(100%-8px)] overflow-y-auto"
const itemClass = "flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-[13px] outline-none hover:bg-white/5 focus:bg-white/5 narrow:py-2.5"

export function ContextMenu({ x, y, title, items, onClose }: { x: number; y: number; title?: ReactNode | undefined; items: MenuItem[]; onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null)
  const [pos, setPos] = useState({ left: x, top: y })
  const anchor = useRef<Element | undefined>(undefined)
  const place = useCallback((): HTMLElement | null => {
    const el = ref.current
    if (!el) return null
    const r = el.getBoundingClientRect()
    const at = { left: Math.max(4, Math.min(x, window.innerWidth - r.width - 4)), top: Math.max(4, Math.min(y, window.innerHeight - r.height - 4)) }
    el.style.left = `${at.left}px`
    el.style.top = `${at.top}px`
    setPos((p) => (p.left === at.left && p.top === at.top ? p : at))
    return el
  }, [x, y])
  useLayoutEffect(() => {
    const el = place()
    if (!el) return undefined
    anchor.current = document.elementsFromPoint(x, y).find((e) => !el.contains(e))
    focusMenu(el)
    const watch = new ResizeObserver(() => place())
    watch.observe(el)
    return () => watch.disconnect()
  }, [x, y, place])
  useEffect(() => {
    const close = () => after(0, onClose)
    const onDown = (e: MouseEvent) => {
      if (!(e.target instanceof Node && ref.current?.contains(e.target))) close()
    }
    const onScroll = (e: Event) => {
      const target = e.target
      if (!(target instanceof Node) || ref.current?.contains(target)) return
      if (target instanceof Element && target.hasAttribute("data-autoscroll") && !(anchor.current && target.contains(anchor.current))) return
      close()
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" || e.key === "Tab") {
        e.preventDefault()
        close()
        return
      }
      const root = ref.current
      const focused = document.activeElement
      const menu = (root && focused && root.contains(focused) && focused.closest("[role=menu]")) || root
      const all = menu ? ownItems(menu) : []
      const i = all.findIndex((el) => el === focused)
      const next = { ArrowDown: i + 1, ArrowUp: i - 1, Home: 0, End: all.length - 1 }[e.key]
      if (next === undefined || !all.length) return
      e.preventDefault()
      all[(next + all.length) % all.length]?.focus()
    }
    window.addEventListener("mousedown", onDown, true)
    window.addEventListener("keydown", onKey, true)
    window.addEventListener("scroll", onScroll, true)
    window.addEventListener("resize", close)
    window.addEventListener("blur", close)
    return () => {
      window.removeEventListener("mousedown", onDown, true)
      window.removeEventListener("keydown", onKey, true)
      window.removeEventListener("scroll", onScroll, true)
      window.removeEventListener("resize", close)
      window.removeEventListener("blur", close)
    }
  }, [onClose])
  return (
    <div ref={ref} data-modal role="menu" style={pos} className={panelClass} onContextMenu={(e) => e.preventDefault()}>
      {title && <div className="px-2 pt-1 pb-1.5 text-[11.5px] text-faint">{title}</div>}
      <Refit.Provider value={place}>
        <Items items={items} onClose={onClose} />
      </Refit.Provider>
    </div>
  )
}

function Items({ items, onClose, back }: { items: MenuItem[]; onClose: () => void; back?: (() => void) | undefined }) {
  const narrow = useNarrow()
  const [open, setOpen] = useState<number | null>(null)
  const pending = useRef<(() => void) | null>(null)
  const cancel = () => {
    pending.current?.()
    pending.current = null
  }
  const hover = (place: number | null) => {
    cancel()
    if (place !== open) pending.current = after(120, () => setOpen(place))
  }
  useEffect(() => () => pending.current?.(), [])
  return items
    .map((item, place) => ({ item, place, key: `item-${place}` }))
    .map(({ item, place, key }) => {
      const sub = item.items
      const divider = item.divider && place > 0 && <div role="separator" className="mx-1 my-1 h-px bg-line" />
      const mark = <span className="w-3.5 shrink-0 text-accent">{item.checked && <Check size={14} />}</span>
      return (
        <Fragment key={key}>
          {divider}
          {!sub ? (
            <button
              role="menuitemradio"
              aria-checked={!!item.checked}
              onMouseEnter={() => !narrow && hover(null)}
              onKeyDown={(e) => {
                if (e.key !== "ArrowLeft" || !back) return
                e.preventDefault()
                e.stopPropagation()
                back()
              }}
              onClick={() => {
                onClose()
                item.onSelect?.()
              }}
              className={clsx(itemClass, item.danger ? "text-red-400" : "text-fg")}
            >
              {mark}
              {item.label}
            </button>
          ) : (
            <SubMenu
              item={item}
              sub={sub}
              open={open === place}
              inline={narrow}
              mark={mark}
              onHover={() => !narrow && hover(place)}
              onStay={cancel}
              onOpen={(v) => {
                cancel()
                setOpen(v ? place : null)
              }}
              onBack={back}
              onClose={onClose}
            />
          )}
        </Fragment>
      )
    })
}

function SubMenu({
  item,
  sub,
  open,
  inline,
  mark,
  onHover,
  onStay,
  onOpen,
  onBack,
  onClose,
}: {
  item: MenuItem
  sub: MenuItem[]
  open: boolean
  inline: boolean
  mark: ReactNode
  onHover: () => void
  onStay: () => void
  onOpen: (open: boolean) => void
  onBack: (() => void) | undefined
  onClose: () => void
}) {
  const button = useRef<HTMLButtonElement>(null)
  const panel = useRef<HTMLDivElement>(null)
  const focusFirst = useRef(false)
  return (
    <>
      <button
        ref={button}
        role="menuitem"
        aria-haspopup="menu"
        aria-expanded={open}
        onMouseEnter={onHover}
        onKeyDown={(e) => {
          if (e.key === "ArrowLeft" && onBack) {
            e.preventDefault()
            e.stopPropagation()
            onBack()
          } else if (e.key === "ArrowRight" && !inline) {
            e.preventDefault()
            focusFirst.current = true
            onOpen(true)
          }
        }}
        onClick={(e) => {
          focusFirst.current = e.detail === 0
          onOpen(inline ? !open : true)
        }}
        className={clsx(itemClass, "text-fg", open && "bg-white/5")}
      >
        {mark}
        <span className="min-w-0 flex-1">{item.label}</span>
        <ChevronRight size={13} className={clsx("shrink-0 text-faint transition-transform", inline && open && "rotate-90")} />
      </button>
      {open &&
        (inline ? (
          <InPlace trigger={button}>
            <Items items={sub} onClose={onClose} />
          </InPlace>
        ) : (
          <Floating anchor={button} panel={panel} focusFirst={focusFirst} onStay={onStay}>
            <Items
              items={sub}
              onClose={onClose}
              back={() => {
                onOpen(false)
                button.current?.focus()
              }}
            />
          </Floating>
        ))}
    </>
  )
}

function InPlace({ trigger, children }: { trigger: RefObject<HTMLElement | null>; children: ReactNode }) {
  const ref = useRef<HTMLDivElement>(null)
  const refit = useContext(Refit)
  useLayoutEffect(() => {
    const menu = refit()
    const group = ref.current?.getBoundingClientRect()
    const item = trigger.current?.getBoundingClientRect()
    if (!menu || !group || !item) return
    const box = menu.getBoundingClientRect()
    const below = group.bottom - (box.bottom - 4)
    if (below > 0) menu.scrollTop += Math.min(below, item.top - (box.top + 4))
  }, [refit, trigger])
  return (
    <div ref={ref} role="group" className="ml-3 border-l border-line pl-1">
      {children}
    </div>
  )
}

function Floating({
  anchor,
  panel,
  focusFirst,
  onStay,
  children,
}: {
  anchor: RefObject<HTMLElement | null>
  panel: RefObject<HTMLDivElement | null>
  focusFirst: RefObject<boolean>
  onStay: () => void
  children: ReactNode
}) {
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null)
  useLayoutEffect(() => {
    const el = panel.current
    const a = anchor.current?.getBoundingClientRect()
    if (!el || !a) return
    const r = el.getBoundingClientRect()
    const right = a.right + 6
    const left = right + r.width + 4 <= window.innerWidth ? right : a.left - r.width - 6
    setPos({ left: Math.max(4, Math.min(left, window.innerWidth - r.width - 4)), top: Math.max(4, Math.min(a.top - 5, window.innerHeight - r.height - 4)) })
  }, [anchor, panel])
  const placed = pos !== null
  useLayoutEffect(() => {
    const el = panel.current
    if (placed && el && focusFirst.current) focusMenu(el)
  }, [placed, panel, focusFirst])
  return (
    <div ref={panel} role="menu" style={pos ?? { left: 0, top: 0, visibility: "hidden" }} onMouseEnter={onStay} className={panelClass}>
      {children}
    </div>
  )
}
