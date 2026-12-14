import { Effect, Exit, Schema } from "effect"
import type { AtomRegistry } from "effect/reactivity"
import type { CSSProperties } from "react"
import { type CallError, isPenColor, mutate, PEN_COLOR_NAMES, PEN_COLORS, type HostPen as Pen, type HostTask as Task } from "@huntaway/client"
import { type PenColor, ProfileId } from "@huntaway/contracts"
import { board } from "../../state/board"
import { exitError, runExit } from "../../state/mutation"
import { penTabAtom } from "../../state/prefs"
import { registry } from "../../state/registry"
import { openTask } from "../../state/route"
import { profileNameOf, type State } from "../boardHelpers"

export type HostPen = Pen & { host_id: string }
export interface PenTab {
  key: string
  name: string
  pens: HostPen[]
  active: boolean
  color: PenColor
}
export type PenLabel = { key: string; name: string; color: PenColor; profile: string }
export const penKey = (name: string) => name.trim().toLowerCase()

export function penColor(p: Pick<Pen, "name" | "color">): PenColor {
  if (isPenColor(p.color)) return p.color
  let h = 0
  for (const ch of penKey(p.name)) h = (h * 31 + ch.charCodeAt(0)) >>> 0
  return PEN_COLOR_NAMES[h % PEN_COLOR_NAMES.length] ?? "blue"
}

export function penStyle(color: PenColor, strength = 16): CSSProperties {
  const c = PEN_COLORS[color]
  return {
    color: `light-dark(${c.light}, ${c.dark})`,
    backgroundColor: `color-mix(in srgb, ${c.base} ${strength}%, transparent)`,
    borderColor: `color-mix(in srgb, ${c.base} ${strength * 2.5}%, transparent)`,
  }
}

export function penLabel(s: Pick<State, "pens" | "profiles" | "localHostId">, t: Task): PenLabel | null {
  if (!t.pen_id) return null
  const pen = s.pens.find((p) => p.host_id === t.host_id && p.id === t.pen_id)
  if (!pen) return null
  const profile = profileNameOf(s, pen)
  if (!profile) return null
  const key = penKey(pen.name)
  const tab =
    (pen.host_id === s.localHostId ? pen : s.pens.find((p) => p.host_id === s.localHostId && penKey(p.name) === key && profileNameOf(s, p) === profile)) ?? pen
  return { key, name: tab.name, color: penColor(tab), profile }
}

export function penTabs(pens: ReadonlyArray<HostPen>, profiles: Set<string>, localHostId: string | null): PenTab[] {
  const tabs = new Map<string, PenTab & { order: number[] }>()
  const place = new Map<HostPen, number>()
  const byHost = new Map<string, HostPen[]>()
  for (const p of pens) {
    if (profiles.has(`${p.host_id}:${p.profile_id}`)) byHost.set(p.host_id, [...(byHost.get(p.host_id) ?? []), p])
  }
  for (const list of byHost.values()) list.toSorted((a, b) => a.position - b.position).forEach((p, i) => place.set(p, i))
  for (const [, list] of [...byHost.entries()].toSorted(([a], [b]) => Number(b === localHostId) - Number(a === localHostId))) {
    for (const p of list) {
      const key = penKey(p.name)
      const tab = tabs.get(key) ?? { key, name: p.name, pens: [], active: false, color: penColor(p), order: [] }
      tab.pens.push(p)
      tab.active ||= p.active
      tab.order.push(place.get(p) ?? 0)
      tabs.set(key, tab)
    }
  }
  const local = (t: PenTab) => Number(!t.pens.some((p) => p.host_id === localHostId))
  return [...tabs.values()]
    .toSorted((a, b) => Math.min(...a.order) - Math.min(...b.order) || local(a) - local(b) || a.key.localeCompare(b.key))
    .map(({ key, name, pens: ps, active, color }): PenTab => ({ key, name, pens: ps, active, color }))
}

export const inTab = (tab: PenTab, t: Task) => !!t.pen_id && tab.pens.some((p) => p.host_id === t.host_id && p.id === t.pen_id)
export const tabOf = (tabs: PenTab[], t: Task) => tabs.find((tab) => inTab(tab, t))
export const canPen = (t: Task) =>
  !(t.kind !== "task" || t.task_type === "assistant" || t.task_type === "routine" || t.task_type === "pens" || t.task_type === "pen")

const allTried = <E>(changes: ReadonlyArray<Effect.Effect<unknown, E, AtomRegistry.AtomRegistry>>): Effect.Effect<void, E, AtomRegistry.AtomRegistry> =>
  Effect.forEach(changes, (change) => Effect.exit(change), { concurrency: "unbounded" }).pipe(
    Effect.flatMap((exits) => {
      const failed = exits.find(Exit.isFailure)
      return failed ? Effect.failCause(failed.cause) : Effect.void
    }),
  )

export function attempt<E>(change: Effect.Effect<unknown, E, AtomRegistry.AtomRegistry>, onError: (msg: string) => void): void {
  void runExit(change).then((exit) => {
    const failed = exitError(exit)
    if (failed !== null) onError(failed)
  })
}

export function settled<A, E>(change: Effect.Effect<A, E, AtomRegistry.AtomRegistry>): Promise<A | undefined> {
  return runExit(change).then((exit) => {
    if (Exit.isSuccess(exit)) return exit.value
    const failed = exitError(exit)
    if (failed === null) return undefined
    throw new Error(failed)
  })
}

export const moveToPen = (tasks: ReadonlyArray<Task>, name: string | null): Effect.Effect<void, CallError<"tasks.update">, AtomRegistry.AtomRegistry> =>
  Effect.suspend(() =>
    allTried(
      tasks.filter(canPen).flatMap((t) => {
        const pen =
          name === null ? null : board.get().pens.find((p) => p.host_id === t.host_id && p.profile_id === t.profile_id && penKey(p.name) === penKey(name))
        return pen !== undefined && (pen?.id ?? null) === (t.pen_id ?? null) ? [] : [mutate("tasks.update", t.host_id, { id: t.id, patch: { pen: name } })]
      }),
    ),
  )

export class PenRefused extends Schema.TaggedError<PenRefused, { readonly brand: unique symbol }>()("PenRefused", { reason: Schema.String }) {}

const pickHost = (profiles: Map<string, string>) => {
  const hosts = board.get().hosts.filter((h) => h.connected && profiles.has(h.id))
  const host = hosts.find((h) => h.local) ?? hosts[0]
  const profile = host && profiles.get(host.id)
  return host && profile ? { host, profile: ProfileId.make(profile) } : null
}

export const createPen = (profiles: Map<string, string>, name: string): Effect.Effect<void, CallError<"pens.create"> | PenRefused, AtomRegistry.AtomRegistry> =>
  Effect.gen(function* () {
    const picked = pickHost(profiles)
    if (!picked) return yield* new PenRefused({ reason: "No host with this profile is connected" })
    return yield* Effect.asVoid(mutate("pens.create", picked.host.id, { pen: { profile_id: picked.profile, name } }))
  })

export const changeTab = (
  tab: PenTab,
  change: { name?: string | undefined; active?: boolean | undefined; color?: PenColor | undefined },
): Effect.Effect<void, CallError<"pens.update">, AtomRegistry.AtomRegistry> =>
  allTried(tab.pens.map((p) => mutate("pens.update", p.host_id, { id: p.id, patch: change })))

export const openPensThread = (profiles: Map<string, string>): Effect.Effect<void, CallError<"pens.thread"> | PenRefused, AtomRegistry.AtomRegistry> =>
  Effect.gen(function* () {
    const picked = pickHost(profiles)
    if (!picked) return yield* new PenRefused({ reason: "No host with this profile is connected" })
    const thread = yield* mutate("pens.thread", picked.host.id, { profile_id: picked.profile })
    return openTask(thread.id)
  })

export const openPenThread = (tab: PenTab): Effect.Effect<void, CallError<"pens.penThread">, AtomRegistry.AtomRegistry> =>
  Effect.gen(function* () {
    const local = board.get().localHostId
    const pen = tab.pens.find((p) => p.host_id === local) ?? tab.pens[0]
    if (!pen) return undefined
    const thread = yield* mutate("pens.penThread", pen.host_id, { id: pen.id })
    return openTask(thread.id)
  })

export const deleteTab = (tab: PenTab): Effect.Effect<void, CallError<"pens.delete">, AtomRegistry.AtomRegistry> =>
  allTried(tab.pens.map((p) => mutate("pens.delete", p.host_id, { id: p.id })))

export function moveTab(tabs: PenTab[], tab: PenTab, to: number): Effect.Effect<void, CallError<"pens.update">, AtomRegistry.AtomRegistry> {
  const order = tabs.filter((t) => t !== tab)
  order.splice(Math.max(0, Math.min(order.length, to)), 0, tab)
  return allTried(
    tab.pens.map((p) => {
      const index = order.flatMap((t) => t.pens.filter((x) => x.host_id === p.host_id)).findIndex((x) => x.id === p.id)
      return mutate("pens.update", p.host_id, { id: p.id, patch: { index } })
    }),
  )
}

export const saveTab = (profile: string, key: string): void => registry.set(penTabAtom(profile), key || null)
export const ACTIVE_VIEW = " active"
export const INACTIVE_VIEW = " inactive"
export type PenView = typeof ACTIVE_VIEW | typeof INACTIVE_VIEW
export const isPenView = (key: string): key is PenView => key === ACTIVE_VIEW || key === INACTIVE_VIEW
export const viewTabs = (tabs: PenTab[], view: PenView) => tabs.filter((t) => t.active === (view === ACTIVE_VIEW))
export type PenLanes = { tabs: PenTab[]; collapsed: Set<string>; onToggle: (key: string) => void; empty: string }
