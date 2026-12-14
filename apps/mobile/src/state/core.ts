import { scheduleTask, useAtomValue } from "@effect/atom-react"
import { optimisticMove } from "@huntaway/client"
import type { TaskPatch } from "@huntaway/contracts"
import { Cause, Clock, DateTime, Effect, Exit, Stream } from "effect"
import { AsyncResult, Atom, AtomRegistry } from "effect/reactivity"
import * as SecureStore from "expo-secure-store"
import { useCallback, useState } from "react"
import { Platform } from "react-native"
import { runMounted } from "../logic/board"

export const registry: AtomRegistry.AtomRegistry = AtomRegistry.make({ scheduleTask, defaultIdleTTL: 400 })

export const nowMillis = (): number => DateTime.toEpochMillis(DateTime.nowUnsafe())

const ticks = Atom.family((step: number) => Atom.make(Stream.tick(step).pipe(Stream.mapEffect(() => Clock.currentTimeMillis, { concurrency: 1 }))))

export const useNow = (step: number): number => useAtomValue(ticks(step), (r) => Math.floor(AsyncResult.getOrElse(r, nowMillis) / step) * step)

interface WebStorage {
  getItem(key: string): string | null
  setItem(key: string, value: string): void
  removeItem(key: string): void
}

const isWebStorage = (v: unknown): v is WebStorage => typeof v === "object" && v !== null && "getItem" in v && "setItem" in v && "removeItem" in v
const webStorage = (): WebStorage | null => {
  const ls: unknown = Platform.OS === "web" ? Reflect.get(globalThis, "localStorage") : undefined
  return isWebStorage(ls) ? ls : null
}

const storeOpts: SecureStore.SecureStoreOptions = { keychainAccessible: SecureStore.WHEN_UNLOCKED_THIS_DEVICE_ONLY }

export const load = (key: string): Promise<string | null> =>
  Platform.OS === "web" ? Promise.resolve(webStorage()?.getItem(key) ?? null) : SecureStore.getItemAsync(key, storeOpts).catch(() => null)

export const save = (key: string, value: string | null): Promise<void> => {
  if (Platform.OS === "web") {
    const ls = webStorage()
    if (value === null) ls?.removeItem(key)
    else ls?.setItem(key, value)
    return Promise.resolve()
  }
  return (value === null ? SecureStore.deleteItemAsync(key, storeOpts) : SecureStore.setItemAsync(key, value, storeOpts)).catch(() => undefined)
}

export function runExit<A, E>(effect: Effect.Effect<A, E, AtomRegistry.AtomRegistry>, done: (exit: Exit.Exit<A, E>) => void): void {
  let unmount: (() => void) | undefined
  const fn = Atom.fn<void>()(() =>
    Effect.exit(effect).pipe(
      Effect.tap((exit) =>
        Effect.sync(() => {
          done(exit)
          void Promise.resolve().then(() => unmount?.())
        }),
      ),
    ),
  )
  unmount = registry.mount(fn)
  registry.set(fn, undefined)
}

export function moveTask(task: { readonly host_id: string; readonly id: string }, patch: TaskPatch, failed: (why: string) => void): void {
  runMounted(registry, optimisticMove({ host_id: task.host_id, id: task.id }), patch, (result) => {
    if (result._tag === "Failure" && !Cause.hasInterruptsOnly(result.cause)) failed(errorText(Cause.squash(result.cause)))
  })
}

export interface ActionState {
  readonly busy: boolean
  readonly error: string | null
}

export type Run = <A, E>(effect: Effect.Effect<A, E, AtomRegistry.AtomRegistry>, onExit?: (exit: Exit.Exit<A, E>) => void) => void

export function useAction(): readonly [ActionState, Run] {
  const [own, setOwn] = useState<{ readonly running: number; readonly error: string | null }>({ running: 0, error: null })
  const run = useCallback<Run>((effect, onExit) => {
    setOwn((st) => ({ running: st.running + 1, error: null }))
    runExit(effect, (exit) => {
      const error = exitError(exit)
      setOwn((st) => ({ running: st.running - 1, error: error ?? st.error }))
      onExit?.(exit)
    })
  }, [])
  return [{ busy: own.running > 0, error: own.error }, run]
}

const textOf = (e: object, key: string): string | undefined => {
  const v: unknown = Reflect.get(e, key)
  return typeof v === "string" && v !== "" ? v : undefined
}

export const errorText = (e: unknown): string => {
  if (typeof e === "object" && e !== null && "_tag" in e && typeof e._tag === "string") {
    const [what, id, field, reason, detail] = ["what", "id", "field", "reason", "detail"].map((k) => textOf(e, k))
    if (e._tag === "NotFound") return `No ${what ?? "such thing"}${id === undefined ? "" : ` ${id}`} here.`
    if (e._tag === "Invalid") return field === undefined ? (reason ?? "Not valid.") : `${field}: ${reason ?? "not valid"}`
    if (e._tag === "Conflict") return detail ?? reason ?? "It conflicts with the board as it is now."
    if (e._tag === "Unavailable") return `${what === undefined ? "" : `${what.charAt(0).toUpperCase()}${what.slice(1)}: `}${reason ?? "not available"}`
    if (e._tag === "Unauthorized") return "The board turned this token down."
    if (e._tag === "Forbidden") return "This token may not do that."
    return (e instanceof Error ? e.message : "") || (reason ?? detail ?? e._tag)
  }
  return e instanceof Error ? e.message : String(e)
}

export const exitError = (exit: Exit.Exit<unknown, unknown>): string | null =>
  Exit.isSuccess(exit) || Cause.hasInterruptsOnly(exit.cause) ? null : errorText(Cause.squash(exit.cause))
