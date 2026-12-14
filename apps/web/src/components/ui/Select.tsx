import { clsx } from "clsx"
import { Check, ChevronDown } from "lucide-react"
import {
  Children,
  isValidElement,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type ComponentProps,
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
} from "react"

const EDGE = 8
const GAP = 4
const MAX_HEIGHT = 360
const TYPEAHEAD_MS = 700

type Option = { value: string; label: ReactNode; text: string; disabled: boolean }

const textOf = (node: ReactNode): string =>
  typeof node === "string" || typeof node === "number" ? String(node) : Array.isArray(node) ? node.map((n: ReactNode) => textOf(n)).join("") : ""

function optionsOf(children: ReactNode): Option[] {
  return Children.toArray(children).flatMap((child) => {
    if (!isValidElement<ComponentProps<"option">>(child) || child.type !== "option") return []
    const { value, children: label, disabled } = child.props
    const text = textOf(label)
    return [{ value: value === undefined ? text : String(value), label, text: text.trim(), disabled: !!disabled }]
  })
}

function step(options: Option[], from: number, dir: 1 | -1) {
  for (let i = from + dir; i >= 0 && i < options.length; i += dir) if (!options[i]?.disabled) return i
  return from
}

const stop = (e: { preventDefault: () => void; stopPropagation: () => void }) => {
  e.preventDefault()
  e.stopPropagation()
}

export function Select({
  value,
  onChange,
  children,
  className,
  title,
  disabled,
  "aria-label": ariaLabel,
}: {
  value: string | number
  onChange: (value: string) => void
  children: ReactNode
  className?: string | undefined
  title?: string | undefined
  disabled?: boolean | undefined
  "aria-label"?: string | undefined
}) {
  const options = optionsOf(children)
  const picked = options.findIndex((o) => o.value === String(value))
  const shown = options[picked] ?? options[0]
  const [open, setOpen] = useState(false)
  const [highlighted, setHighlighted] = useState<string | null>(null)
  const kept = options.findIndex((o) => o.value === highlighted && !o.disabled)
  const active = kept >= 0 ? kept : picked >= 0 && !options[picked]?.disabled ? picked : step(options, -1, 1)
  const activeValue = options[active]?.value
  const setActive = (i: number) => setHighlighted(options[i]?.value ?? null)
  const button = useRef<HTMLButtonElement>(null)
  const list = useRef<HTMLSpanElement>(null)
  const [pos, setPos] = useState<CSSProperties | null>(null)
  const typed = useRef({ text: "", at: -Infinity })
  const id = useId()
  const optionId = (optionValue: string | undefined) => `${id}-option-${optionValue}`

  const show = () => {
    setHighlighted(null)
    setPos(null)
    setOpen(true)
    button.current?.focus()
  }
  const choose = (i: number) => {
    const o = options[i]
    if (o && !o.disabled && o.value !== String(value)) onChange(o.value)
  }

  useLayoutEffect(() => {
    if (!open) return undefined
    const place = () => {
      const b = button.current?.getBoundingClientRect()
      const l = list.current
      if (!b || !l) return
      const want = Math.min(l.scrollHeight + 2, MAX_HEIGHT)
      const below = window.innerHeight - b.bottom - GAP - EDGE
      const above = b.top - GAP - EDGE
      const under = below >= want || below >= above
      const maxHeight = Math.min(MAX_HEIGHT, under ? below : above)
      const width = Math.max(l.offsetWidth, b.width)
      setPos({
        left: Math.max(EDGE, Math.min(b.left, window.innerWidth - width - EDGE)),
        top: under ? b.bottom + GAP : b.top - GAP - Math.min(want, maxHeight),
        minWidth: b.width,
        maxWidth: window.innerWidth - 2 * EDGE,
        maxHeight,
      })
    }
    place()
    const onScroll = (e: Event) => {
      if (!(e.target instanceof Node && list.current?.contains(e.target))) place()
    }
    window.addEventListener("scroll", onScroll, true)
    window.addEventListener("resize", place)
    return () => {
      window.removeEventListener("scroll", onScroll, true)
      window.removeEventListener("resize", place)
    }
  }, [open])

  useEffect(() => {
    if (!open) return undefined
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return
      e.preventDefault()
      e.stopPropagation()
      setOpen(false)
    }
    window.addEventListener("keydown", onKey, true)
    return () => window.removeEventListener("keydown", onKey, true)
  }, [open])

  const placed = pos !== null
  useEffect(() => {
    if (open && placed) document.getElementById(`${id}-option-${activeValue}`)?.scrollIntoView({ block: "nearest" })
  }, [open, placed, activeValue, id])

  const find = (key: string, from: number, at: number) => {
    const t = typed.current
    t.text = at - t.at > TYPEAHEAD_MS ? key.toLowerCase() : t.text + key.toLowerCase()
    t.at = at
    const again = /^(.)\1*$/su.test(t.text)
    const order = options.map((_, i) => (from + (again ? 1 : 0) + i) % options.length)
    const matches = (i: number, text: string) => !options[i]?.disabled && options[i]?.text.toLowerCase().startsWith(text)
    return order.find((i) => matches(i, t.text)) ?? (again ? order.find((i) => matches(i, t.text.slice(0, 1))) : undefined)
  }
  const typing = (e: ReactKeyboardEvent) => e.key.length === 1 && (e.key !== " " || e.timeStamp - typed.current.at <= TYPEAHEAD_MS)

  const onKeyDown = (e: ReactKeyboardEvent) => {
    if (e.ctrlKey || e.metaKey) return
    if (!open) {
      if (["ArrowDown", "ArrowUp", "Enter", " "].includes(e.key) && !typing(e)) {
        e.preventDefault()
        show()
      } else if (typing(e) && !e.altKey) {
        e.preventDefault()
        const i = find(e.key, Math.max(picked, 0), e.timeStamp)
        if (i !== undefined) choose(i)
      }
      return
    }
    const to = { ArrowDown: step(options, active, 1), ArrowUp: step(options, active, -1), Home: step(options, -1, 1), End: step(options, options.length, -1) }[
      e.key
    ]
    if (to !== undefined) {
      e.preventDefault()
      setActive(to)
    } else if (typing(e)) {
      e.preventDefault()
      const i = find(e.key, active, e.timeStamp)
      if (i !== undefined) setActive(i)
    } else if (e.key === "Enter" || e.key === " ") {
      e.preventDefault()
      choose(active)
      setOpen(false)
    } else if (e.key === "Tab") setOpen(false)
  }

  return (
    <>
      {open && (
        <span
          ref={list}
          id={`${id}-list`}
          role="listbox"
          style={pos ?? { left: 0, top: 0 }}
          onMouseDown={stop}
          onClick={stop}
          className={clsx(
            "fixed z-50 block overflow-y-auto rounded-lg border border-line bg-panel p-1 text-fg shadow-2xl shadow-black/50",
            !pos && "invisible",
          )}
        >
          {options.map((o, i) => (
            <span
              key={o.value}
              id={optionId(o.value)}
              role="option"
              aria-selected={i === picked}
              data-value={o.value}
              aria-disabled={o.disabled || undefined}
              onMouseMove={() => !o.disabled && i !== active && setActive(i)}
              onClick={() => {
                if (o.disabled) return
                choose(i)
                setOpen(false)
              }}
              className={clsx(
                "flex cursor-default items-center gap-2 whitespace-nowrap rounded-md px-2 py-1.5 text-[13px] narrow:py-2.5",
                o.disabled ? "text-faint" : i === active && "bg-white/8",
              )}
            >
              <span className="w-3.5 shrink-0 text-accent">{i === picked && <Check size={14} />}</span>
              {o.label}
            </span>
          ))}
        </span>
      )}
      <button
        ref={button}
        type="button"
        role="combobox"
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? `${id}-list` : undefined}
        aria-activedescendant={open && pos ? optionId(activeValue) : undefined}
        aria-label={ariaLabel}
        title={title}
        disabled={disabled}
        data-value={shown?.value ?? ""}
        onClick={() => (open ? setOpen(false) : show())}
        onKeyDown={onKeyDown}
        onKeyUp={(e) => e.key === " " && e.preventDefault()}
        onBlur={() => setOpen(false)}
        className={clsx("inline-flex cursor-default items-center gap-1 text-left outline-none focus-visible:border-accent/60 disabled:opacity-60", className)}
      >
        <span className="grid min-w-0 flex-1 grid-cols-[minmax(0,1fr)]">
          <span className="col-start-1 row-start-1 truncate">{shown?.label}</span>
          {options.map((o) => (
            <span key={o.value} aria-hidden data-text={o.text} className="invisible col-start-1 row-start-1 h-0 truncate before:content-[attr(data-text)]" />
          ))}
        </span>
        <ChevronDown size={13} className="shrink-0 opacity-60" />
      </button>
    </>
  )
}
