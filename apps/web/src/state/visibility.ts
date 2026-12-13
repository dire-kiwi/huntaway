import { useAtomValue } from "@effect/atom-react"
import { Atom } from "effect/reactivity"

const visibleNow = (): boolean => typeof document === "undefined" || document.visibilityState === "visible"

export const visibleAtom: Atom.Atom<boolean> = Atom.make((get) => {
  if (typeof document === "undefined") return true
  const changed = (): void => get.setSelf(visibleNow())
  document.addEventListener("visibilitychange", changed)
  get.addFinalizer(() => document.removeEventListener("visibilitychange", changed))
  return visibleNow()
})

export const useVisible = (): boolean => useAtomValue(visibleAtom)
