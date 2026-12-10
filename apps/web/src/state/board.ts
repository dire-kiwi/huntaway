import { useAtomValue } from "@effect/atom-react"
import { type Board, boardAtom } from "@huntaway/client"
import { Atom } from "effect/reactivity"
import { registry } from "./registry"

/**
 * Reads the board, as `useStore(selector)` did: the component draws again only when what `selector` picks changes
 * (`Object.is`). The board is every host's, merged, with optimistic moves in flight.
 */
export function useBoard<T>(selector: (b: Board) => T): T {
  return useAtomValue(boardAtom, selector)
}

/** The board as it is now, outside React (event handlers, module code): what `useStore.getState()` was. */
export const board: { readonly get: () => Board } = { get: () => registry.get(boardAtom) }

/** Tasks deleted by this tab whose delete event may not have reached `boardAtom` yet (HE-160). */
export const deletedTasksAtom: Atom.Writable<ReadonlyArray<string>> = Atom.make<ReadonlyArray<string>>([]).pipe(Atom.keepAlive)

/** Records `id` as deleted immediately after `tasks.delete` succeeds so views don't bounce back to it before the event arrives. */
export function markTaskDeleted(id: string): void {
  registry.update(deletedTasksAtom, (prev) => (prev.includes(id) ? prev : [...prev, id]))
}
