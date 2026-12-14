import { createContext, useContext, useSyncExternalStore, type ReactNode } from "react"
import { useSubagentFocus, type Subagent } from "./subagentView"
import type { Call, ThreadModel } from "./threadModel"

type ThreadData = ThreadModel & {
  running: boolean
  cwd?: string | null | undefined
  hostId: string
  taskId: string
  follow: () => void
  more: boolean
  loadEarlier: () => void
}

const EMPTY: ThreadData = {
  items: [],
  results: new Map(),
  subagents: new Map(),
  callParent: new Map(),
  lastSent: 0,
  childItems: new Map(),
  running: false,
  hostId: "",
  taskId: "",
  follow: () => {},
  more: false,
  loadEarlier: () => {},
}

export class ThreadSource {
  private listeners = new Set<() => void>()
  data: ThreadData
  constructor(data: ThreadData = EMPTY) {
    this.data = data
  }
  subscribe = (l: () => void) => {
    this.listeners.add(l)
    return () => void this.listeners.delete(l)
  }
  publish() {
    for (const l of this.listeners) l()
  }
  update(data: ThreadData) {
    this.data = data
    this.publish()
  }
}

export const ThreadCtx = createContext<ThreadSource | null>(null)
const NO_SOURCE = new ThreadSource()

export function useThread<T>(pick: (t: ThreadData) => T): T {
  const source = useContext(ThreadCtx) ?? NO_SOURCE
  return useSyncExternalStore(source.subscribe, () => pick(source.data))
}

export const SubagentRowCtx = createContext<((call: Call, sub: Subagent) => ReactNode) | null>(null)
export const InMainThread = createContext(true)

export function usePendingFocus() {
  const taskId = useThread((t) => t.taskId)
  const main = useContext(InMainThread)
  return useSubagentFocus((s) => (main && s.focus && s.focus.taskId === taskId && s.focus.n > s.handled ? s.focus : null))
}

export function lineage(subagents: ReadonlyMap<string, Subagent>, id: string): string[] {
  const out: string[] = []
  for (let cur: string | null | undefined = id; cur && !out.includes(cur); cur = subagents.get(cur)?.parent) out.push(cur)
  return out
}
