import { useAtomValue } from "@effect/atom-react"
import { boardAtom, callHub, callRpc, invalidateGroups, localHostIdAtom, mutate, query, type CallError, type Methods, type QueryResult } from "@huntaway/client"
import { LinkId, type Host } from "@huntaway/contracts"
import { Cause, Effect, Exit, Option, Schedule } from "effect"
import { AsyncResult, Atom, type AtomRegistry } from "effect/reactivity"
import { useCallback } from "react"
import { exitError, runExit, useAction, type ActionState } from "../../../state/mutation"
import { resultValue } from "../../ui"
import { compareVersions } from "../versions"

export const hubMutate = <M extends keyof Methods>(
  method: M,
  payload: Methods[M]["payload"],
): Effect.Effect<Methods[M]["success"], CallError<M>, AtomRegistry.AtomRegistry> =>
  Effect.flatMap(Atom.get(localHostIdAtom), (hub) => (hub === null ? callHub(method, payload) : mutate(method, hub, payload)))

export function useHubMutation<M extends keyof Methods>(
  method: M,
): readonly [ActionState, (payload: Methods[M]["payload"]) => Promise<Exit.Exit<Methods[M]["success"], CallError<M>>>] {
  const [state, run] = useAction()
  return [state, useCallback((payload: Methods[M]["payload"]) => run(hubMutate(method, payload)), [method, run])]
}

export const orReject = <A, E>(exit: Exit.Exit<A, E>): Promise<A> =>
  Exit.isSuccess(exit) ? Promise.resolve(exit.value) : Promise.reject(Cause.squash(exit.cause))

export const hubRpc = <M extends keyof Methods>(method: M, payload: Methods[M]["payload"]): Promise<Methods[M]["success"]> =>
  runExit(hubMutate(method, payload)).then(orReject)

const noStatus: Atom.Atom<QueryResult<"admin.status">> = Atom.make<QueryResult<"admin.status">>(AsyncResult.initial())

export function useUpdateCommit(local: Host | undefined): string | null {
  const status = resultValue(useAtomValue(local ? query("admin.status", local.id, undefined) : noStatus))
  return (status?.source_dir ? status.source_commit : null) ?? local?.commit ?? null
}

export interface UpdateOffer {
  readonly can: boolean
  readonly release: boolean
  readonly to: string | null
}

export function offerOf(host: Host, local: Host | undefined, target: string | null): UpdateOffer {
  const outdated = host.status === "needs_update"
  const release = host.updates_from === "releases"
  const releaseTarget = release && local?.version && host.version && compareVersions(local.version, host.version) > 0 ? local.version : null
  const differs = !!host.commit && !!target && host.commit !== target
  const live = host.status === "connected" || outdated
  const can = !host.local && host.mode !== "mesh" && live && (release ? !!releaseTarget : !!host.commit && !!target && (differs || outdated))
  return { can, release, to: release ? releaseTarget : target }
}

export interface UpdateState {
  readonly phase: string | null
  readonly error: string | null
  readonly upToDate: boolean
}

const idleUpdate: UpdateState = { phase: null, error: null, upToDate: false }
export const hostUpdateAtom = Atom.family((_host: string) => Atom.make<UpdateState>(idleUpdate).pipe(Atom.keepAlive))

const statusOf = (host: string) => callRpc(host, "admin.status", undefined).pipe(Effect.timeoutOption("5 seconds"))

const follow = (host: string, boot: string | null, back: (listed: Host) => boolean): Effect.Effect<void, never, AtomRegistry.AtomRegistry> => {
  const atom = hostUpdateAtom(host)
  const step = Effect.gen(function* () {
    const listed = (yield* Atom.get(boardAtom)).hosts.find((h) => h.id === host)
    if (listed && back(listed)) return yield* Atom.set(atom, idleUpdate).pipe(Effect.as(true))
    const read = yield* Effect.exit(statusOf(host))
    if (Exit.isFailure(read)) return yield* Atom.update(atom, (s) => ({ ...s, phase: "restarting" })).pipe(Effect.as(false))
    if (Option.isNone(read.value)) return false
    const st = read.value.value
    if (boot ? st.boot_id !== boot : !st.restart) return yield* Atom.set(atom, idleUpdate).pipe(Effect.as(true))
    if (st.restart?.phase === "failed") return yield* Atom.set(atom, { ...idleUpdate, error: st.restart.error ?? "update failed" }).pipe(Effect.as(true))
    if (st.restart?.phase) yield* Atom.update(atom, (s) => ({ ...s, phase: st.restart?.phase ?? s.phase }))
    return false
  })
  return step.pipe(
    Effect.repeat({ schedule: Schedule.spaced("1.5 seconds"), until: (done) => done }),
    Effect.timeoutOption("30 minutes"),
    Effect.flatMap((done) => (Option.isNone(done) ? Atom.set(atom, { ...idleUpdate, error: "it hasn't come back after 30 minutes" }) : Effect.void)),
  )
}

const sendUpdate = (host: Host, offer: UpdateOffer) =>
  Effect.gen(function* () {
    const atom = hostUpdateAtom(host.id)
    yield* Atom.set(atom, { ...idleUpdate, phase: "starting" })
    const boot = host.connected
      ? yield* statusOf(host.id).pipe(
          Effect.map((st) => Option.getOrNull(Option.map(st, (s) => s.boot_id))),
          Effect.catchCause(() => Effect.succeed(null)),
        )
      : null
    const exit = yield* Effect.exit(hubMutate("hub.hosts.pushUpdate", { id: LinkId.make(host.id) }))
    yield* invalidateGroups(host.id, ["admin"])
    if (Exit.isFailure(exit)) return yield* Atom.set(atom, { ...idleUpdate, error: exitError(exit) ?? "update failed" }).pipe(Effect.as(null))
    if (exit.value.up_to_date) return yield* Atom.set(atom, { ...idleUpdate, upToDate: true }).pipe(Effect.as(null))
    return () => follow(host.id, boot, (listed) => !!offer.to && (offer.release ? listed.version === offer.to : listed.commit === offer.to))
  }).pipe(
    Effect.catchCause((cause) =>
      Atom.set(hostUpdateAtom(host.id), { ...idleUpdate, error: exitError(Exit.failCause(cause)) ?? "update failed" }).pipe(Effect.as(null)),
    ),
  )

export const clusterOf = (first: Host, hosts: ReadonlyArray<Host>, local: Host | undefined, target: string | null): ReadonlyArray<Host> => [
  first,
  ...hosts.filter((h) => h.id !== first.id && offerOf(h, local, target).can),
]

export const updateHosts = (
  hosts: ReadonlyArray<Host>,
  local: Host | undefined,
  target: string | null,
): Effect.Effect<void, never, AtomRegistry.AtomRegistry> =>
  Effect.forEach(
    hosts,
    (host) =>
      Effect.flatMap(Atom.get(hostUpdateAtom(host.id)), (s) => (s.phase === null ? sendUpdate(host, offerOf(host, local, target)) : Effect.succeed(null))),
    { concurrency: 4 },
  ).pipe(
    Effect.flatMap((follows) =>
      Effect.all(
        follows.flatMap((f) => (f === null ? [] : [f()])),
        { concurrency: "unbounded", discard: true },
      ),
    ),
  )
