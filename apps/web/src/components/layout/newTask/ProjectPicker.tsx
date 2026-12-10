import { clsx } from "clsx"
import { Check, ChevronDown, Folder, FolderGit2, NotebookPen, Search, X } from "lucide-react"
import { useCallback, useEffect, useId, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type KeyboardEvent as ReactKeyboardEvent } from "react"
import type { HostProfile as Profile, HostProject as Project } from "@huntaway/client"
import { highlighted, searchWords } from "../../board/boardQuery"

const EDGE = 8
const GAP = 4
const MAX_HEIGHT = 280

export type PlaceChoice =
  | {
      kind: "project"
      project: Project
      value: string
      key: string
      label: string
      host?: string | undefined
      group?: string | undefined
    }
  | {
      kind: "group"
      group: string
      value: string
      label: string
      hint: string
    }
  | {
      kind: "scratch"
      profile: Profile
      value: string
      label: string
      hint: string
    }

export type FilterablePlaceChoice =
  | {
      kind: "project"
      value: string
      key: string
      label: string
      host?: string | undefined
      group?: string | undefined
    }
  | {
      kind: "group"
      value: string
      label: string
      hint: string
    }
  | {
      kind: "scratch"
      value: string
      label: string
      hint: string
    }

/** Filters and ranks destination choices in the New task project picker. */
export function filterPlaceChoices<C extends FilterablePlaceChoice>(choices: ReadonlyArray<C>, query: string): C[] {
  const words = searchWords(query)
  if (words.length === 0) return [...choices]
  const whole = words.join(" ")
  const ranked: { choice: C; score: number }[] = []

  for (const choice of choices) {
    const keyLower = choice.kind === "project" ? choice.key.toLowerCase() : choice.kind === "group" ? "group" : "none"
    const labelLower = choice.label.toLowerCase()
    const extra = choice.kind === "project" ? `${choice.group ?? ""}\n${choice.host ?? ""}`.toLowerCase() : choice.hint.toLowerCase()
    const hay = `${keyLower}\n${labelLower}\n${extra}`
    if (!words.every((w) => hay.includes(w))) continue

    let score = 5
    if (keyLower === whole) score = 0
    else if (labelLower === whole) score = 1
    else if (keyLower.startsWith(whole)) score = 2
    else if (labelLower.startsWith(whole)) score = 3
    else if (labelLower.split(/[\s._/-]+/).some((part) => part.startsWith(whole))) score = 4

    ranked.push({ choice, score })
  }

  return ranked.toSorted((a, b) => a.score - b.score).map((r) => r.choice)
}

function ChoiceIcon({ choice }: { choice: PlaceChoice }) {
  if (choice.kind === "scratch") return <NotebookPen size={13} className="shrink-0 text-accent" />
  if (choice.kind === "group") return <Folder size={13} className="shrink-0 text-accent" />
  return <FolderGit2 size={13} className="shrink-0 text-accent" />
}

/**
 * Searchable project / destination dropdown inside NewTaskModal (HE-161).
 * When `autoOpen` is true (opened via the new task shortcut or global new task button), it mounts active and open so
 * the user can immediately type to search or press Enter to confirm and jump straight into the task description.
 */
export function ProjectPicker({
  choices,
  selectedValue,
  autoOpen = false,
  onPick,
  onFocusEditor,
}: {
  choices: ReadonlyArray<PlaceChoice>
  selectedValue: string
  autoOpen?: boolean | undefined
  onPick: (choice: PlaceChoice) => void
  onFocusEditor: () => void
}) {
  const [open, setOpen] = useState(autoOpen)
  const [query, setQuery] = useState("")
  const [chosen, setChosen] = useState<{ query: string; index: number } | null>(null)
  const [pos, setPos] = useState<CSSProperties | null>(null)
  const triggerRef = useRef<HTMLDivElement>(null)
  const inputRef = useRef<HTMLInputElement>(null)
  const listRef = useRef<HTMLDivElement>(null)
  const id = useId()

  const selected = choices.find((c) => c.value === selectedValue) ?? choices[0]
  const words = useMemo(() => searchWords(query), [query])
  const filtered = useMemo(() => filterPlaceChoices(choices, query), [choices, query])

  const defaultIndex =
    words.length === 0
      ? Math.max(
          0,
          filtered.findIndex((c) => c.value === selectedValue),
        )
      : 0
  const activeIndex = filtered.length > 0 ? Math.min(chosen && chosen.query === query ? chosen.index : defaultIndex, filtered.length - 1) : -1
  const setActive = (index: number) => setChosen({ query, index })

  const openList = (initialQuery = "") => {
    setQuery(initialQuery)
    setChosen(null)
    setPos(null)
    setOpen(true)
  }

  const closeList = useCallback(() => {
    setOpen(false)
    setQuery("")
    setChosen(null)
  }, [])

  const pick = (choice: PlaceChoice) => {
    closeList()
    onPick(choice)
  }

  // Focus the search input whenever the dropdown opens (including on initial mount when `autoOpen` is true).
  useEffect(() => {
    if (open) inputRef.current?.focus()
  }, [open])

  // Position the listbox fixed in the viewport so the modal's overflow container never clips it.
  useLayoutEffect(() => {
    if (!open) return undefined
    const place = () => {
      const b = triggerRef.current?.getBoundingClientRect()
      const l = listRef.current
      if (!b || !l) return
      const want = Math.min(l.scrollHeight + 2, MAX_HEIGHT)
      const below = window.innerHeight - b.bottom - GAP - EDGE
      const above = b.top - GAP - EDGE
      const under = below >= want || below >= above
      const maxHeight = Math.min(MAX_HEIGHT, Math.max(80, under ? below : above))
      setPos({
        left: Math.max(EDGE, Math.min(b.left, window.innerWidth - b.width - EDGE)),
        ...(under ? { top: b.bottom + GAP } : { bottom: window.innerHeight - b.top + GAP }),
        width: b.width,
        maxHeight,
      })
    }
    place()
    const onScroll = (e: Event) => {
      if (!(e.target instanceof Node && listRef.current?.contains(e.target))) place()
    }
    window.addEventListener("scroll", onScroll, true)
    window.addEventListener("resize", place)
    return () => {
      window.removeEventListener("scroll", onScroll, true)
      window.removeEventListener("resize", place)
    }
  }, [open])

  // Escape closes the dropdown and moves focus to the description editor without closing the modal.
  useEffect(() => {
    if (!open) return undefined
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return
      e.preventDefault()
      e.stopPropagation()
      closeList()
      onFocusEditor()
    }
    window.addEventListener("keydown", onKey, true)
    return () => window.removeEventListener("keydown", onKey, true)
  }, [open, closeList, onFocusEditor])

  const placed = pos !== null
  useEffect(() => {
    if (open && placed && activeIndex >= 0) {
      listRef.current?.querySelector(`[data-place-hit="${activeIndex}"]`)?.scrollIntoView({ block: "nearest" })
    }
  }, [open, placed, activeIndex])

  const mark = (text: string) => (words.length ? highlighted(text, words).map((r) => (r.match ? <mark key={r.start}>{r.text}</mark> : r.text)) : text)

  const optionId = (i: number) => `${id}-place-${i}`

  const onInputKeyDown = (e: ReactKeyboardEvent<HTMLInputElement>) => {
    if (e.nativeEvent.isComposing) return
    if (e.key === "ArrowDown" || (e.ctrlKey && !e.metaKey && !e.altKey && (e.key === "n" || e.key === "j"))) {
      e.preventDefault()
      if (filtered.length) setActive((activeIndex + 1) % filtered.length)
    } else if (e.key === "ArrowUp" || (e.ctrlKey && !e.metaKey && !e.altKey && (e.key === "p" || e.key === "k"))) {
      e.preventDefault()
      if (filtered.length) setActive((activeIndex - 1 + filtered.length) % filtered.length)
    } else if (e.key === "Enter" && !e.ctrlKey && !e.metaKey && !e.altKey) {
      e.preventDefault()
      const hit = activeIndex >= 0 ? filtered[activeIndex] : undefined
      if (hit) pick(hit)
    } else if (e.key === "Tab" && !e.shiftKey) {
      e.preventDefault()
      closeList()
      onFocusEditor()
    } else if (e.key === "Tab" && e.shiftKey) {
      closeList()
    }
  }

  const onButtonKeyDown = (e: ReactKeyboardEvent<HTMLButtonElement>) => {
    if (e.ctrlKey || e.metaKey || e.altKey) return
    if (["ArrowDown", "ArrowUp", "Enter", " "].includes(e.key)) {
      e.preventDefault()
      openList()
    } else if (e.key.length === 1 && e.key.trim() !== "") {
      e.preventDefault()
      openList(e.key)
    }
  }

  return (
    <div ref={triggerRef} className="relative">
      {open ? (
        <div className="flex h-9 w-full items-center gap-2 rounded-md border border-accent/60 bg-panel px-2.5 ring-2 ring-accent/15">
          <Search size={13} className="shrink-0 text-faint" />
          <input
            ref={inputRef}
            type="text"
            value={query}
            role="combobox"
            aria-expanded={true}
            aria-controls={`${id}-list`}
            aria-autocomplete="list"
            aria-activedescendant={activeIndex >= 0 ? optionId(activeIndex) : undefined}
            aria-label="Project"
            placeholder={selected ? `Pick a project… (${selected.label})` : "Pick a project…"}
            onChange={(e) => {
              setQuery(e.target.value)
              setChosen({ query: e.target.value, index: 0 })
            }}
            onKeyDown={onInputKeyDown}
            onBlur={() => closeList()}
            className="min-w-0 flex-1 bg-transparent text-[13px] text-fg placeholder:text-faint outline-none"
          />
          {query && (
            <button
              type="button"
              aria-label="Clear project search"
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => {
                setQuery("")
                setChosen(null)
              }}
              className="flex h-5 w-5 items-center justify-center rounded text-faint hover:text-fg"
            >
              <X size={12} />
            </button>
          )}
          <ChevronDown size={13} className="shrink-0 rotate-180 text-faint transition-transform" />
        </div>
      ) : (
        <button
          type="button"
          role="combobox"
          aria-expanded={false}
          aria-haspopup="listbox"
          aria-label="Project"
          onClick={() => openList()}
          onKeyDown={onButtonKeyDown}
          className="flex h-9 w-full items-center gap-2 rounded-md border border-line bg-panel px-2.5 text-left text-[13px] text-fg outline-none hover:border-line-strong focus-visible:border-accent/60 focus-visible:ring-2 focus-visible:ring-accent/15"
        >
          {selected && <ChoiceIcon choice={selected} />}
          {selected?.kind === "project" && (
            <span className="shrink-0 rounded bg-white/[0.06] px-1.5 py-px font-mono text-[10.5px] font-semibold text-muted">{selected.key}</span>
          )}
          <span className="min-w-0 flex-1 truncate">{selected?.label ?? "Pick a project"}</span>
          {selected?.kind === "project" && selected.host && <span className="shrink-0 text-[11.5px] text-faint">{selected.host}</span>}
          <ChevronDown size={13} className="shrink-0 text-faint" />
        </button>
      )}

      {open && (
        <div
          ref={listRef}
          id={`${id}-list`}
          role="listbox"
          aria-label="Projects"
          style={pos ?? { left: 0, top: 0 }}
          onMouseDown={(e) => {
            e.preventDefault()
            e.stopPropagation()
          }}
          className={clsx(
            "fixed z-50 overflow-y-auto rounded-lg border border-line-strong bg-panel-2 p-1 text-fg shadow-2xl shadow-black/50 [&_mark]:rounded-[2px] [&_mark]:bg-accent/30 [&_mark]:text-fg",
            !pos && "invisible",
          )}
        >
          {filtered.length === 0 ? (
            <div className="px-2.5 py-2 text-[12.5px] text-muted">No matching projects</div>
          ) : (
            filtered.map((c, i) => {
              const isSelected = c.value === selectedValue
              return (
                <button
                  key={c.value}
                  id={optionId(i)}
                  data-place-hit={i}
                  type="button"
                  role="option"
                  aria-selected={i === activeIndex}
                  onMouseMove={() => i !== activeIndex && setActive(i)}
                  onClick={() => pick(c)}
                  className={clsx(
                    "flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-[12.5px]",
                    i === activeIndex ? "bg-raised text-fg" : "text-muted hover:text-fg",
                  )}
                >
                  <span className="w-3.5 shrink-0 text-accent">{isSelected && <Check size={13} />}</span>
                  {c.kind === "project" ? (
                    <>
                      <span className="shrink-0 rounded bg-white/[0.06] px-1.5 py-px font-mono text-[10px] font-semibold text-muted">{mark(c.key)}</span>
                      <span className="min-w-0 flex-1 truncate text-fg">{mark(c.label)}</span>
                      {c.group && <span className="shrink-0 text-[11px] text-faint">{mark(c.group)}</span>}
                      {c.host && <span className="shrink-0 text-[11px] text-faint">{mark(c.host)}</span>}
                    </>
                  ) : (
                    <>
                      <ChoiceIcon choice={c} />
                      <span className="min-w-0 flex-1 truncate text-fg">{mark(c.label)}</span>
                      <span className="shrink-0 text-[11px] text-faint">{mark(c.hint)}</span>
                    </>
                  )}
                </button>
              )
            })
          )}
        </div>
      )}
    </div>
  )
}
