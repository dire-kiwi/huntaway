import { useAtomValue } from "@effect/atom-react"
import { Atom } from "effect/reactivity"
import {
  cameFrom,
  hasPanel,
  href,
  panelUrl,
  parse,
  parseCompare,
  parseModal,
  parsePanel,
  pluginQuery,
  stateFrom,
  taskCompareUrl,
  withoutModal,
  type Panel,
  type Route,
} from "../router"
import { layoutModeAtom } from "./prefs"
import { registry } from "./registry"

interface Location {
  readonly pathname: string
  readonly search: string
  readonly from: string | null
}

const here = (): Location => ({ pathname: window.location.pathname, search: window.location.search, from: stateFrom(window.history.state) })

const locationAtom: Atom.Atom<Location> = Atom.make((get) => {
  const onPop = (): void => get.setSelf(here())
  window.addEventListener("popstate", onPop)
  get.addFinalizer(() => window.removeEventListener("popstate", onPop))
  return here()
}).pipe(Atom.keepAlive)

const pathAtom: Atom.Atom<string> = Atom.make((get) => get(locationAtom).pathname)
const searchAtom: Atom.Atom<string> = Atom.make((get) => get(locationAtom).search)
const current = (): string => window.location.pathname + window.location.search

export function navigate(to: Route | string, options: boolean | { readonly replace?: boolean } = false): void {
  const replace = typeof options === "boolean" ? options : options.replace === true
  const url = typeof to === "string" ? to : href(to)
  const was = current()
  if (url === was) return
  const from = cameFrom(url, was, stateFrom(window.history.state), replace)
  const state = from === null ? null : { from }
  if (replace) window.history.replaceState(state, "", url)
  else window.history.pushState(state, "", url)
  registry.refresh(locationAtom)
}

export const onNavigate = (cb: () => void): (() => void) => registry.subscribe(locationAtom, cb)
export const useRoute = (): Route => useAtomValue(pathAtom, parse)
export const useCameFrom = (): string | null => useAtomValue(locationAtom, (l) => l.from)
export const usePanel = (): Panel | null => useAtomValue(searchAtom, parsePanel)
export const usePanelOpen = (taskId: string): boolean => useAtomValue(searchAtom, (search) => parsePanel(search)?.taskId === taskId)
export const usePluginQuery = (): string => useAtomValue(searchAtom, pluginQuery)
export const useTaskModal = (): string | null => useAtomValue(searchAtom, parseModal)
export const useCompareFlag = (): boolean => useAtomValue(searchAtom, parseCompare)

export function openTask(taskId: string, options: { readonly expanded?: boolean; readonly replace?: boolean } = {}): void {
  const replace = options.replace === true
  const path = window.location.pathname
  if (registry.get(layoutModeAtom) === "threads" || !hasPanel(parse(path))) return navigate({ name: "task", taskId }, replace)
  navigate(panelUrl(path, { taskId, expanded: options.expanded ?? parsePanel(window.location.search)?.expanded ?? true }), replace)
}

export function openTaskModal(taskId: string): void {
  const url = withoutModal(current())
  navigate(`${url}${url.includes("?") ? "&" : "?"}modal=${encodeURIComponent(taskId)}`)
}

export const closeTaskModal = (replace = false): void => navigate(withoutModal(current()), replace)

export function setPanelExpanded(expanded: boolean): void {
  const panel = parsePanel(window.location.search)
  if (panel) navigate(panelUrl(window.location.pathname, { ...panel, expanded }), true)
}

export function openCompare(taskId: string): void {
  const path = window.location.pathname
  if (registry.get(layoutModeAtom) === "threads" || !hasPanel(parse(path))) return navigate(taskCompareUrl(taskId))
  navigate(panelUrl(path, { taskId, expanded: parsePanel(window.location.search)?.expanded ?? true, compare: true }))
}

export function closeCompare(): void {
  const panel = parsePanel(window.location.search)
  if (panel) return navigate(panelUrl(window.location.pathname, { ...panel, compare: false }))
  if (parseCompare(window.location.search)) navigate(window.location.pathname)
}

export const closeTask = (replace = false): void => navigate(window.location.pathname, replace)
