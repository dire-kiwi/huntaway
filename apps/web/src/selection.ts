import { useAtomValue } from "@effect/atom-react"
import { Atom } from "effect/reactivity"
import { registry } from "./state/registry"

interface SelectionState {
  readonly ids: ReadonlySet<string>
  readonly set: (ids: Iterable<string>) => void
  readonly clear: () => void
}

const NONE: ReadonlySet<string> = new Set()
export const selectionAtom: Atom.Writable<ReadonlySet<string>> = Atom.make(NONE).pipe(Atom.keepAlive)

const state = (ids: ReadonlySet<string>): SelectionState => ({
  ids,
  set: (next) => registry.set(selectionAtom, new Set(next)),
  clear: () => {
    if (registry.get(selectionAtom).size) registry.set(selectionAtom, NONE)
  },
})

const useSelectionOf = <U>(selector: (s: SelectionState) => U): U => useAtomValue(selectionAtom, (ids) => selector(state(ids)))

export const useSelection: { <U>(selector: (s: SelectionState) => U): U; getState: () => SelectionState } = Object.assign(useSelectionOf, {
  getState: () => state(registry.get(selectionAtom)),
})

export const useSelectable = (taskId: string): { "data-task": string; "data-selected": "true" | undefined } => ({
  "data-task": taskId,
  "data-selected": useAtomValue(selectionAtom, (ids) => ids.has(taskId)) ? "true" : undefined,
})
