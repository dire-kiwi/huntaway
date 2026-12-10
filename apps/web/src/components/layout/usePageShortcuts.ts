import { useEffect, useRef } from "react"
import { assistantHome } from "@huntaway/client"
import { navigate } from "../../state/route"
import { forPage, isProjectSearchChord, isShortcut } from "../../shortcuts"
import { profileNames } from "../boardHelpers"
import { board } from "../../state/board"

export interface PageShortcutActions {
  onProjectSearch: () => void
  onNewTask: () => void
}

/**
 * The shortcuts that work on every page (HA-396, HE-161): the next or previous profile, at the page it was last on as
 * clicking it in the sidebar opens (`switchTo`, HE-64), the assistant of `active`, project search (`g` or Ctrl/Cmd+K),
 * and new task (`c`). Not in the Changes tab, whose keys are its own whether or not a panel has one for the key, and a
 * key the page took first (a question card's digits) stays that page's.
 */
export function usePageShortcuts(active: string | undefined, switchTo: (name: string) => void, actions: PageShortcutActions) {
  const latest = useRef({ active, ...actions })
  useEffect(() => {
    latest.current = { active, ...actions }
  })
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.repeat) return
      const target = e.target instanceof Element ? e.target : null
      if (target?.closest("[data-own-keys]")) return
      // Ctrl+K / Cmd+K opens project search even from a focused button or field, unless a dialog/terminal/code editor is active.
      if (isProjectSearchChord(e)) {
        if (target?.closest(".xterm, .monaco-editor") || document.querySelector("[data-modal], [data-task-modal]")) return
        e.preventDefault()
        latest.current.onProjectSearch()
        return
      }
      if (!forPage(e)) return
      if (isShortcut(e, "project.search")) {
        e.preventDefault()
        latest.current.onProjectSearch()
        return
      }
      if (isShortcut(e, "task.new")) {
        e.preventDefault()
        latest.current.onNewTask()
        return
      }
      const step = isShortcut(e, "profile.next") ? 1 : isShortcut(e, "profile.previous") ? -1 : 0
      if (!step && !isShortcut(e, "assistant")) return
      const { profiles, hosts } = board.get()
      const names = profileNames(profiles)
      const current = latest.current.active
      if (current === undefined || !names.includes(current)) return
      if (!step) {
        // As the sidebar has no Assistant row for a profile without one.
        if (!assistantHome(profiles, hosts, current)) return
        e.preventDefault()
        return navigate({ name: "assistant", profile: current })
      }
      if (names.length < 2) return
      e.preventDefault()
      switchTo(names[(names.indexOf(current) + step + names.length) % names.length] ?? current)
    }
    window.addEventListener("keydown", onKey)
    return () => window.removeEventListener("keydown", onKey)
  }, [switchTo])
}
