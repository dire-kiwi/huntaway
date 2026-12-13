import { Duration, Effect, Option } from "effect"
import { AsyncResult, Atom } from "effect/reactivity"
import { HostId, type Unavailable } from "@huntaway/contracts"
import { hostBoardAtom } from "./board/watch.ts"
import { groupKey, groupsInvalidatedBy, invalidateGroups, triggers } from "./invalidate.ts"
import { type AnyError, type AnySuccess, callOnClient, callRpc, type CallError, type Methods } from "./rpc.ts"
import { hostRuntime } from "./session/sessions.ts"

export type QueryResult<M extends keyof Methods> = AsyncResult.AsyncResult<Methods[M]["success"], CallError<M>>

export interface QueryOptions {
  readonly refresh?: Duration.Input | undefined
  readonly focus?: boolean | undefined
}

interface Key {
  readonly method: keyof Methods
  readonly host: string
  readonly payload: unknown
  readonly refresh: number
  readonly focus: boolean
}

type Source = Omit<Key, "refresh" | "focus">

const triggerOf = Atom.family((key: Source) =>
  Atom.make((get): string | number => {
    const trigger: unknown = triggers[key.method]
    if (typeof trigger !== "function") return ""
    const board = Option.getOrUndefined(AsyncResult.value(get(hostBoardAtom(HostId.make(key.host)))))
    const value: unknown = board === undefined ? "" : trigger(board, key.payload)
    return typeof value === "number" ? value : String(value)
  }),
)

const read = Atom.family((key: Source) => {
  const call = hostRuntime(HostId.make(key.host)).atom((get) => {
    get(triggerOf(key))
    return callOnClient(key.method, key.payload)
  })
  const reactive = Atom.withReactivity([groupKey(key.host, key.method.slice(0, key.method.indexOf(".")))])
  return key.method === "plugins.page" ? reactive(Atom.setIdleTTL(call, 0)).pipe(Atom.setIdleTTL(0)) : reactive(call).pipe(Atom.setIdleTTL("10 seconds"))
})

const kept = Atom.family((key: Key) => {
  const { refresh, focus, ...source } = key
  const polled = refresh > 0 ? Atom.withRefresh(read(source), refresh) : read(source)
  return focus ? Atom.refreshOnWindowFocus(polled) : polled
})

const isQueryOf = <M extends keyof Methods>(
  _method: M,
  atom: Atom.Atom<AsyncResult.AsyncResult<AnySuccess, AnyError | Unavailable>>,
): atom is Atom.Atom<QueryResult<M>> => Atom.isAtom(atom)

export function query<M extends keyof Methods>(method: M, host: string, payload: Methods[M]["payload"], options?: QueryOptions): Atom.Atom<QueryResult<M>> {
  const atom: Atom.Atom<AsyncResult.AsyncResult<AnySuccess, AnyError | Unavailable>> = kept({
    method,
    host,
    payload,
    refresh: options?.refresh === undefined ? 0 : Duration.toMillis(Duration.fromInputUnsafe(options.refresh)),
    focus: options?.focus === true,
  })
  return isQueryOf(method, atom) ? atom : Atom.make(AsyncResult.initial())
}

export const mutate = <M extends keyof Methods>(method: M, host: string, payload: Methods[M]["payload"]) =>
  callRpc(host, method, payload).pipe(Effect.ensuring(invalidateGroups(host, groupsInvalidatedBy(method))))
