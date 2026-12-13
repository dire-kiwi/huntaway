import { useSyncExternalStore } from "react"
import { parseJson, toJson } from "./components/ui/json"

const MAC = /Mac|iPhone|iPad/.test(globalThis.navigator?.platform ?? "")
export const PROJECT_SEARCH_CHORD = MAC ? "⌘K" : "Ctrl+K"
export const isProjectSearchChord = (e: KeyboardEvent) => (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && !e.isComposing && e.key.toLowerCase() === "k"

export const SHORTCUTS = [
  { id: "profile.next", group: "Anywhere", label: "Next profile", key: "p" },
  { id: "profile.previous", group: "Anywhere", label: "Previous profile", key: "P" },
  { id: "assistant", group: "Anywhere", label: "Open the profile's assistant", key: "a" },
  { id: "project.search", group: "Anywhere", label: "Search projects", key: "g" },
  { id: "task.new", group: "Anywhere", label: "New task", key: "c" },
  { id: "search", group: "Board", label: "Go to the search field", key: "/" },
  { id: "triage.next", group: "Triage view", label: "Next task", key: "j" },
  { id: "triage.previous", group: "Triage view", label: "Previous task", key: "k" },
  { id: "compare.next", group: "Compare view, one at a time", label: "Next task", key: "]" },
  { id: "compare.previous", group: "Compare view, one at a time", label: "Previous task", key: "[" },
] as const

export type ShortcutId = (typeof SHORTCUTS)[number]["id"]
export type ShortcutKeys = Record<ShortcutId, string>

export const FIXED_SHORTCUTS: { group: string; label: string; keys: string }[] = [
  { group: "Anywhere", label: "Close the open dialog, menu, panel or task", keys: "Esc" },
  { group: "Anywhere", label: "Search projects", keys: PROJECT_SEARCH_CHORD },
  { group: "Anywhere", label: "Submit a dialog or an editor", keys: MAC ? "⌘↵" : "Ctrl+Enter" },
  { group: "Anywhere", label: "Pick an answer on the latest question card", keys: "1–9" },
  {
    group: "Anywhere",
    label: "Dictate into the message field: press to start and again to finish, or hold while you speak",
    keys: MAC ? "⌘⇧D" : "Ctrl+Shift+D",
  },
  { group: "Triage view", label: "Open the task's thread", keys: "Enter" },
  { group: "Compare view, one at a time", label: "Next or previous task", keys: "→ ←" },
  { group: "Compare view, one at a time", label: "Go to a task", keys: "1–9" },
  { group: "Changes tab", label: "Its own keys: press ? there for the list", keys: "?" },
]

export const DEFAULT_SHORTCUTS: ShortcutKeys = {
  "profile.next": "p",
  "profile.previous": "P",
  assistant: "a",
  "project.search": "g",
  "task.new": "c",
  search: "/",
  "triage.next": "j",
  "triage.previous": "k",
  "compare.next": "]",
  "compare.previous": "[",
} satisfies { [S in (typeof SHORTCUTS)[number] as S["id"]]: S["key"] }

export const isShortcutKey = (key: unknown): key is string => typeof key === "string" && Array.from(key).length === 1 && key.trim() !== ""
const place = (id: ShortcutId) => (id.startsWith("compare.") ? "compare" : SHORTCUTS.find((s) => s.id === id)?.group === "Anywhere" ? "anywhere" : "board")
const together = (a: ShortcutId, b: ShortcutId) => place(a) === place(b) || place(a) === "anywhere" || place(b) === "anywhere"

export function shortcutTaken(keys: ShortcutKeys, id: ShortcutId, key: string): string | null {
  if (/^[1-9]$/.test(key)) return place(id) === "compare" ? "Go to a task" : "Pick an answer on the latest question card"
  const other = SHORTCUTS.find((s) => s.id !== id && together(s.id, id) && keys[s.id] === key)
  return other ? (other.group === SHORTCUTS.find((s) => s.id === id)?.group ? other.label : `${other.label} (${other.group})`) : null
}

const KEY = "ia.shortcuts"
let unsaved: string | null = null

function readSaved(): string | null {
  try {
    return localStorage.getItem(KEY)
  } catch {
    return unsaved
  }
}

function parseKeys(raw: string | null): ShortcutKeys {
  const keys = { ...DEFAULT_SHORTCUTS }
  try {
    const saved = parseJson(raw ?? "{}")
    if (typeof saved === "object" && saved !== null)
      for (const s of SHORTCUTS) {
        const key: unknown = Reflect.get(saved, s.id)
        if (isShortcutKey(key)) keys[s.id] = key
      }
  } catch {
    // defaults
  }
  for (;;) {
    const clashing = SHORTCUTS.filter((s) => keys[s.id] !== s.key && shortcutTaken(keys, s.id, keys[s.id]))
    if (!clashing.length) return keys
    for (const s of clashing) keys[s.id] = s.key
  }
}

let cached: { raw: string | null; keys: ShortcutKeys } | null = null

export function shortcutKeys(): ShortcutKeys {
  const raw = readSaved()
  if (!cached || cached.raw !== raw) cached = { raw, keys: parseKeys(raw) }
  return cached.keys
}

const listeners = new Set<() => void>()

export function saveShortcut(id: ShortcutId, key: string | null) {
  const keys = { ...shortcutKeys(), [id]: key ?? DEFAULT_SHORTCUTS[id] }
  const raw = toJson(Object.fromEntries(SHORTCUTS.filter((s) => keys[s.id] !== s.key).map((s) => [s.id, keys[s.id]])))
  try {
    localStorage.setItem(KEY, raw)
  } catch {
    unsaved = raw
  }
  listeners.forEach((l) => l())
}

function onShortcuts(cb: () => void) {
  const storage = (e: StorageEvent) => e.key === KEY && cb()
  listeners.add(cb)
  window.addEventListener("storage", storage)
  return () => {
    listeners.delete(cb)
    window.removeEventListener("storage", storage)
  }
}

export const useShortcutKeys = () => useSyncExternalStore(onShortcuts, shortcutKeys)
export const isShortcut = (e: { key: string }, id: ShortcutId) => e.key === shortcutKeys()[id]
export const forPage = (e: KeyboardEvent) =>
  !e.ctrlKey &&
  !e.metaKey &&
  !e.altKey &&
  !(e.target instanceof Element && e.target.closest("input, textarea, [role=combobox], [role=textbox], [contenteditable], .monaco-editor")) &&
  !document.querySelector("[data-modal], [data-task-modal]")
