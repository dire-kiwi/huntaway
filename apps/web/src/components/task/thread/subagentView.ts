import { useAtomValue } from "@effect/atom-react"
import { Atom } from "effect/reactivity"
import { registry } from "../../../state/registry"
import { millisOf } from "../../ui"

export type SubagentStatus = "running" | "completed" | "failed" | "stopped"

export interface Subagent {
  id: string
  description: string
  prompt: string
  agentType?: string
  model?: string
  background: boolean
  status: SubagentStatus
  activity?: string
  summary?: string
  toolUses?: number
  awaitingApproval?: boolean
  startedAt: string
  endedAt?: string
  parent: string | null
}

export const subagentTitle = (s: Pick<Subagent, "description" | "prompt" | "agentType">) =>
  s.description || (s.prompt.split("\n")[0] ?? "").slice(0, 80) || s.agentType || "Subagent"

export function duration(s: Subagent): string | null {
  if (!s.endedAt) return null
  const ms = millisOf(s.endedAt) - millisOf(s.startedAt)
  if (!(ms >= 0)) return null
  const sec = Math.round(ms / 1000)
  return sec < 60 ? `${sec}s` : `${Math.floor(sec / 60)}m ${sec % 60}s`
}

export const subagentFocusAtom = Atom.make<{
  readonly focus: { readonly taskId: string; readonly id: string; readonly n: number } | null
  readonly handled: number
}>({ focus: null, handled: 0 }).pipe(Atom.keepAlive)

const reveal = (taskId: string, id: string): void => registry.update(subagentFocusAtom, (s) => ({ ...s, focus: { taskId, id, n: (s.focus?.n ?? 0) + 1 } }))
const handle = (n: number): void => registry.update(subagentFocusAtom, (s) => (n > s.handled ? { ...s, handled: n } : s))

type FocusState = Atom.Type<typeof subagentFocusAtom> & { readonly reveal: typeof reveal; readonly handle: typeof handle }

export function useSubagentFocus<A>(select: (s: FocusState) => A): A {
  return useAtomValue(subagentFocusAtom, (s) => select({ ...s, reveal, handle }))
}

export const subagentViewAtom = Atom.make<Readonly<Record<string, string | undefined>>>({}).pipe(Atom.keepAlive)
export const showSubagent = (taskId: string, id: string | null): void => registry.update(subagentViewAtom, (open) => ({ ...open, [taskId]: id ?? undefined }))

interface ViewState {
  readonly open: Readonly<Record<string, string | undefined>>
  readonly show: typeof showSubagent
}

export const useSubagentView = Object.assign(
  function useSubagentView<A>(select: (s: ViewState) => A): A {
    return useAtomValue(subagentViewAtom, (open) => select({ open, show: showSubagent }))
  },
  { getState: (): ViewState => ({ open: registry.get(subagentViewAtom), show: showSubagent }) },
)
