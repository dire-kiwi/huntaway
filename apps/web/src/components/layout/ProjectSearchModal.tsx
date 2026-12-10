import { clsx } from "clsx"
import { Folder, Pin, Search, Star, X } from "lucide-react"
import { useEffect, useId, useMemo, useRef, useState } from "react"
import { createPortal } from "react-dom"
import type { HostProject as Project } from "@huntaway/client"
import type { Host } from "@huntaway/contracts"
import { hiddenKey } from "../../projectGroups"
import { isProjectSearchChord } from "../../shortcuts"
import type { LayoutMode } from "../../state/prefs"
import { highlighted, searchWords } from "../board/boardQuery"
import { ProfileAvatar } from "../board/Board"
import { Kbd, RunningDot } from "../ui"
import { Counts, type Stats } from "./sidebar/NavItem"
import type { ProfileOf } from "./sidebar/useProfileOf"
import type { ProjectMarks } from "./sidebar/useProjectMarks"
import { searchProjects, type ProjectSearchHit } from "./projectSearch"

/**
 * Global project quick-switcher modal (HE-161): opened from anywhere via the project search shortcut (`g` or Ctrl/Cmd+K)
 * or the sidebar search button. Filters projects by name, key, group, path, profile or host, and navigates with Enter.
 */
export function ProjectSearchModal({
  projects,
  hosts,
  activeProfile,
  activeProject,
  profileCount,
  mode,
  stats,
  profileOf,
  marks,
  onPick,
  onClose,
}: {
  projects: ReadonlyArray<Project>
  hosts: ReadonlyArray<Host>
  activeProfile: string | undefined
  activeProject: string | null | undefined
  profileCount: number
  mode: LayoutMode
  stats: Record<string, Stats>
  profileOf: ProfileOf
  marks: ProjectMarks
  /** Called when a project is chosen. `openBoard` is true on Shift+Enter in threads mode to open its kanban board. */
  onPick: (project: Project, opts?: { openBoard?: boolean }) => void
  onClose: () => void
}) {
  const [query, setQuery] = useState("")
  const [chosen, setChosen] = useState({ query: "", index: 0 })
  const inputRef = useRef<HTMLInputElement>(null)
  const listRef = useRef<HTMLDivElement>(null)
  const pressedBackdrop = useRef(false)
  const pickedRef = useRef(false)
  const id = useId()

  // Restore focus to what had it before opening, unless a project was picked and navigated to.
  const [before] = useState(() => (document.activeElement instanceof HTMLElement ? document.activeElement : null))
  useEffect(() => {
    inputRef.current?.focus()
    return () => {
      if (!pickedRef.current && before?.isConnected) before.focus()
    }
  }, [before])

  // Ctrl+K / Cmd+K while open toggles the search modal closed; Escape closes it from anywhere.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault()
        e.stopPropagation()
        onClose()
      } else if (isProjectSearchChord(e)) {
        e.preventDefault()
        e.stopPropagation()
        onClose()
      }
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [onClose])

  const hostById = useMemo(() => new Map(hosts.map((h) => [h.id, h])), [hosts])
  const hostCount = hosts.length
  const words = useMemo(() => searchWords(query), [query])

  const hits = useMemo(
    () =>
      searchProjects(projects, query, {
        activeProfile,
        profileOf,
        hostName: (hid) => hostById.get(hid)?.name,
        isFavorite: marks.isFavorite,
        isPinned: marks.isPinned,
        isHidden: (p) => marks.hidden.has(hiddenKey(p)),
      }),
    [projects, query, activeProfile, profileOf, hostById, marks.isFavorite, marks.isPinned, marks.hidden],
  )

  const activeIndex = hits.length > 0 ? Math.min(chosen.query === query ? chosen.index : 0, hits.length - 1) : -1
  const setActive = (index: number) => setChosen({ query, index })

  useEffect(() => {
    if (activeIndex >= 0) listRef.current?.querySelector(`[data-hit="${activeIndex}"]`)?.scrollIntoView({ block: "nearest" })
  }, [activeIndex])

  const choose = (hit: ProjectSearchHit, openBoard = false) => {
    pickedRef.current = true
    onClose()
    onPick(hit.project, { openBoard })
  }

  const mark = (text: string) => (words.length ? highlighted(text, words).map((r) => (r.match ? <mark key={r.start}>{r.text}</mark> : r.text)) : text)

  const optionId = (i: number) => `${id}-project-${i}`

  return createPortal(
    <div
      data-modal
      className="fixed inset-0 z-50 flex items-start justify-center bg-black/60 p-4 pt-[12vh] backdrop-blur-[2px] narrow:p-2 narrow:pt-[max(0.5rem,env(safe-area-inset-top))]"
      onMouseDown={(e) => (pressedBackdrop.current = e.target === e.currentTarget && e.button === 0)}
      onClick={(e) => {
        const shouldClose = pressedBackdrop.current && e.target === e.currentTarget
        pressedBackdrop.current = false
        if (shouldClose) onClose()
      }}
    >
      <div
        role="dialog"
        aria-modal="true"
        aria-label="Search projects"
        className="flex max-h-[70vh] w-full max-w-lg flex-col overflow-hidden rounded-xl border border-line bg-panel shadow-2xl shadow-black/50 outline-none"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="flex shrink-0 items-center gap-2 border-b border-line px-3.5 py-2.5">
          <Search size={15} className="shrink-0 text-faint" />
          <input
            ref={inputRef}
            type="text"
            value={query}
            role="combobox"
            aria-expanded={true}
            aria-controls={`${id}-list`}
            aria-autocomplete="list"
            aria-activedescendant={activeIndex >= 0 ? optionId(activeIndex) : undefined}
            aria-label="Search projects"
            placeholder="Search projects by name, key, group or profile…"
            onChange={(e) => {
              setQuery(e.target.value)
              setChosen({ query: e.target.value, index: 0 })
            }}
            onKeyDown={(e) => {
              if (e.nativeEvent.isComposing) return
              if (e.key === "ArrowDown" || (e.ctrlKey && !e.metaKey && !e.altKey && (e.key === "n" || e.key === "j"))) {
                e.preventDefault()
                if (hits.length) setActive((activeIndex + 1) % hits.length)
              } else if (e.key === "ArrowUp" || (e.ctrlKey && !e.metaKey && !e.altKey && (e.key === "p" || e.key === "k"))) {
                e.preventDefault()
                if (hits.length) setActive((activeIndex - 1 + hits.length) % hits.length)
              } else if (e.key === "Enter" && activeIndex >= 0) {
                const hit = hits[activeIndex]
                if (!hit) return
                e.preventDefault()
                choose(hit, e.shiftKey)
              }
            }}
            className="min-w-0 flex-1 bg-transparent text-[13.5px] text-fg placeholder:text-faint outline-none"
          />
          {query && (
            <button
              type="button"
              aria-label="Clear search"
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => {
                setQuery("")
                setChosen({ query: "", index: 0 })
              }}
              className="flex h-5 w-5 items-center justify-center rounded text-faint hover:text-fg"
            >
              <X size={13} />
            </button>
          )}
          <Kbd>Esc</Kbd>
        </div>

        <div ref={listRef} id={`${id}-list`} role="listbox" aria-label="Projects" className="min-h-0 flex-1 overflow-y-auto p-1.5">
          {hits.length === 0 ? (
            <div className="px-3 py-6 text-center text-[12.5px] text-muted">{projects.length === 0 ? "No projects yet" : `No projects match “${query}”`}</div>
          ) : (
            hits.map((hit, i) => {
              const p = hit.project
              const s = stats[p.id]
              const isCurrent = activeProject === p.id
              const showProfile = profileCount > 1 && hit.profile !== undefined && hit.profile !== activeProfile
              const offline = hostById.get(p.host_id)?.connected === false
              return (
                <button
                  key={`${p.host_id}:${p.id}`}
                  id={optionId(i)}
                  data-hit={i}
                  type="button"
                  role="option"
                  aria-selected={i === activeIndex}
                  onMouseMove={() => i !== activeIndex && setActive(i)}
                  onClick={(e) => choose(hit, e.shiftKey)}
                  className={clsx(
                    "flex w-full items-center gap-2.5 rounded-lg px-2.5 py-2 text-left text-[13px] transition-colors [&_mark]:rounded-[2px] [&_mark]:bg-accent/30 [&_mark]:text-fg",
                    i === activeIndex ? "bg-raised text-fg" : "text-muted hover:text-fg",
                    hit.hidden && "opacity-70",
                  )}
                >
                  <span className="flex h-5 min-w-8 shrink-0 items-center justify-center rounded bg-white/[0.06] px-1 font-mono text-[10px] font-semibold text-muted">
                    {mark(p.key)}
                  </span>
                  <span className="min-w-0 flex-1">
                    <span className="flex items-center gap-1.5">
                      <span className="truncate font-medium text-fg">{mark(p.name)}</span>
                      {isCurrent && <span className="shrink-0 rounded bg-accent/15 px-1.5 py-px text-[10px] font-medium text-accent">current</span>}
                      {hit.hidden && <span className="shrink-0 text-[10.5px] text-faint">hidden</span>}
                      {offline && <span className="shrink-0 text-[10.5px] text-red-400">offline</span>}
                    </span>
                    {(p.group_name || hostCount > 1) && (
                      <span className="mt-0.5 flex items-center gap-1.5 truncate text-[11px] text-faint">
                        {p.group_name && (
                          <span className="inline-flex items-center gap-1">
                            <Folder size={10} className="shrink-0" />
                            {mark(p.group_name)}
                          </span>
                        )}
                        {p.group_name && hostCount > 1 && hit.host && <span>·</span>}
                        {hostCount > 1 && hit.host && <span>{mark(hit.host)}</span>}
                      </span>
                    )}
                  </span>
                  <span className="flex shrink-0 items-center gap-1.5">
                    {s?.running ? <RunningDot /> : null}
                    <Counts attention={s?.attention ?? 0} ready={s?.ready ?? 0} />
                    {hit.favorite && <Star size={11} className="shrink-0 text-amber-300/80" aria-label="Favorite" />}
                    {hit.pinned && <Pin size={11} className="shrink-0 text-faint" aria-label="Pinned" />}
                    {showProfile && hit.profile && (
                      <span className="inline-flex items-center gap-1 rounded bg-white/[0.05] px-1.5 py-0.5 text-[10.5px] text-muted">
                        <ProfileAvatar name={hit.profile} muted className="h-3.5 w-3.5 text-[8.5px]" />
                        {mark(hit.profile)}
                      </span>
                    )}
                  </span>
                </button>
              )
            })
          )}
        </div>

        <div className="flex shrink-0 items-center justify-between border-t border-line bg-panel-2/40 px-3.5 py-1.5 text-[11px] text-faint">
          <div className="flex items-center gap-3">
            <span className="flex items-center gap-1">
              <Kbd>↑</Kbd>
              <Kbd>↓</Kbd> navigate
            </span>
            <span className="flex items-center gap-1">
              <Kbd>↵</Kbd> {mode === "threads" ? "filter threads" : "open"}
            </span>
            {mode === "threads" && (
              <span className="flex items-center gap-1">
                <Kbd>⇧↵</Kbd> kanban board
              </span>
            )}
          </div>
          <span>
            {hits.length} project{hits.length === 1 ? "" : "s"}
          </span>
        </div>
      </div>
    </div>,
    document.body,
  )
}
