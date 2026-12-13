import { useAtomValue } from "@effect/atom-react"
import { Atom } from "effect/reactivity"
import { useSyncExternalStore } from "react"
import { registry } from "./state/registry"

export const NARROW_QUERY = "(max-width: 699.98px)"
export const TOUCH_QUERY = "(pointer: coarse)"

const useMedia = (query: string) =>
  useSyncExternalStore(
    (cb) => {
      const m = window.matchMedia(query)
      m.addEventListener("change", cb)
      return () => m.removeEventListener("change", cb)
    },
    () => window.matchMedia(query).matches,
  )

export const useNarrow = () => useMedia(NARROW_QUERY)
export const useTouch = () => useMedia(TOUCH_QUERY)

export const drawerOpenAtom: Atom.Writable<boolean> = Atom.make(false).pipe(Atom.keepAlive)

interface DrawerState {
  readonly open: boolean
  readonly setOpen: (open: boolean) => void
}

const drawer = (open: boolean): DrawerState => ({ open, setOpen: (next) => registry.set(drawerOpenAtom, next) })
const useDrawerOf = <U>(selector: (d: DrawerState) => U): U => useAtomValue(drawerOpenAtom, (open) => selector(drawer(open)))

export const useDrawer: { <U>(selector: (d: DrawerState) => U): U; getState: () => DrawerState } = Object.assign(useDrawerOf, {
  getState: () => drawer(registry.get(drawerOpenAtom)),
})

const IOS = /iPhone|iPad|iPod/.test(navigator.userAgent) || (navigator.platform === "MacIntel" && navigator.maxTouchPoints > 1)

export function setUpViewport() {
  const meta = document.querySelector<HTMLMetaElement>('meta[name="viewport"]')
  if (IOS && meta && !meta.content.includes("maximum-scale")) meta.content += ", maximum-scale=1"
  const vv = window.visualViewport
  if (!vv) return
  const root = document.documentElement
  const update = () => {
    if (vv.scale <= 1.01 && window.innerHeight - vv.height > 80) {
      root.style.setProperty("--app-height", `${Math.round(vv.height)}px`)
      if (window.scrollY) window.scrollTo(0, 0)
    } else root.style.removeProperty("--app-height")
  }
  vv.addEventListener("resize", update)
  vv.addEventListener("scroll", update)
  update()
}
