import { useAtomValue } from "@effect/atom-react"
import { boardAtom, type Board } from "@huntaway/client"
import { Atom } from "effect/reactivity"
import { registry } from "./registry"

export const useBoard = <T>(selector: (b: Board) => T): T => useAtomValue(boardAtom, selector)
export const board: { readonly get: () => Board } = { get: () => registry.get(boardAtom) }
export const deletedTasksAtom: Atom.Writable<ReadonlyArray<string>> = Atom.make<ReadonlyArray<string>>([]).pipe(Atom.keepAlive)

export function markTaskDeleted(id: string): void {
  registry.update(deletedTasksAtom, (prev) => (prev.includes(id) ? prev : [...prev, id]))
}
