import { mutate, type CallError, type Methods } from "@huntaway/client"
import { Cause, Effect, Exit } from "effect"
import { AsyncResult, Atom, type AtomRegistry } from "effect/reactivity"
import { useCallback, useState } from "react"
import { registry } from "./registry"

export function runExit<A, E>(effect: Effect.Effect<A, E, AtomRegistry.AtomRegistry>): Promise<Exit.Exit<A, E>> {
  const { promise, resolve } = Promise.withResolvers<Exit.Exit<A, E>>()
  const fn = Atom.fn<void>()(() => Effect.exit(effect).pipe(Effect.tap((exit) => Effect.sync(() => resolve(exit)))))
  const unmount = registry.mount(fn)
  registry.set(fn, undefined)
  return promise.finally(unmount)
}

export interface ActionState {
  readonly busy: boolean
  readonly error: string | null
  readonly failure: unknown
}

export const failureOf = (result: AsyncResult.AsyncResult<unknown, unknown>): unknown =>
  !AsyncResult.isFailure(result) || Cause.hasInterruptsOnly(result.cause) ? undefined : Cause.squash(result.cause)

export function useAction(): readonly [ActionState, <A, E>(effect: Effect.Effect<A, E, AtomRegistry.AtomRegistry>) => Promise<Exit.Exit<A, E>>, () => void] {
  const [own, setOwn] = useState<{ readonly running: number; readonly failure: unknown }>({ running: 0, failure: undefined })
  const run = useCallback(<A, E>(effect: Effect.Effect<A, E, AtomRegistry.AtomRegistry>): Promise<Exit.Exit<A, E>> => {
    setOwn((s) => ({ running: s.running + 1, failure: undefined }))
    return runExit(effect).then((exit) => {
      const failed = Exit.isFailure(exit) && !Cause.hasInterruptsOnly(exit.cause)
      setOwn((s) => ({ running: s.running - 1, failure: failed ? Cause.squash(exit.cause) : s.failure }))
      return exit
    })
  }, [])
  const clear = useCallback(() => setOwn((s) => (s.failure === undefined ? s : { ...s, failure: undefined })), [])
  return [{ busy: own.running > 0, error: own.failure === undefined ? null : errorText(own.failure), failure: own.failure }, run, clear]
}

export function useMutation<M extends keyof Methods>(
  method: M,
): readonly [ActionState, (host: string, payload: Methods[M]["payload"]) => Promise<Exit.Exit<Methods[M]["success"], CallError<M>>>] {
  const [state, run] = useAction()
  const call = useCallback((host: string, payload: Methods[M]["payload"]) => run(mutate(method, host, payload)), [method, run])
  return [state, call]
}

export const isTagged = <T extends string>(e: unknown, tag: T): e is { readonly _tag: T } =>
  typeof e === "object" && e !== null && "_tag" in e && e._tag === tag

const textOf = (e: object, key: string): string | undefined => {
  const v: unknown = Reflect.get(e, key)
  return typeof v === "string" && v !== "" ? v : undefined
}

export const errorText = (e: unknown): string => {
  if (typeof e === "object" && e !== null && "_tag" in e && typeof e._tag === "string") {
    const [what, id, field, reason, detail] = ["what", "id", "field", "reason", "detail"].map((k) => textOf(e, k))
    if (e._tag === "NotFound") return `No ${what ?? "such thing"}${id ? ` ${id}` : ""} here.`
    if (e._tag === "Invalid") return field ? `${field}: ${reason ?? "not valid"}` : (reason ?? "Not valid.")
    if (e._tag === "Conflict") return detail ?? reason ?? "It conflicts with the board as it is now."
    if (e._tag === "Unavailable") return `${what ? `${what.charAt(0).toUpperCase()}${what.slice(1)}: ` : ""}${reason ?? "not available"}`
    return (e instanceof Error ? e.message : "") || reason || detail || e._tag
  }
  return e instanceof Error ? e.message : String(e)
}

export const exitError = (exit: Exit.Exit<unknown, unknown>): string | null =>
  Exit.isSuccess(exit) || Cause.hasInterruptsOnly(exit.cause) ? null : errorText(Cause.squash(exit.cause))
