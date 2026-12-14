import { Context, Effect, type Stream } from "effect"
import { Atom, type AtomRegistry } from "effect/reactivity"
import type { Rpc, RpcClient, RpcClientError } from "effect/rpc"
import { HostId, type Unavailable } from "@huntaway/contracts"
import { type ClientRpcs, HostClient } from "./session/HostClient.ts"
import { hostRuntime, hubRuntime } from "./session/sessions.ts"

type ByTag<K extends string> = Rpc.ExtractTag<ClientRpcs, K>

type Callable = {
  readonly [K in ClientRpcs["_tag"]]: Rpc.Success<ByTag<K>> extends Stream.Stream<infer _A, infer _E, infer _R> ? never : K
}[ClientRpcs["_tag"]]

type CallResult<M extends Callable> = RpcClient.RpcClient.Result<ByTag<M>, RpcClientError.RpcClientError, false, false>

export type Methods = {
  readonly [K in Callable]: {
    readonly payload: Rpc.PayloadConstructor<ByTag<K>>
    readonly success: Effect.Success<CallResult<K>>
    readonly error: Effect.Error<CallResult<K>>
  }
}

export type AnySuccess = Methods[keyof Methods]["success"]
export type AnyError = Methods[keyof Methods]["error"]
export type CallError<M extends keyof Methods> = Methods[M]["error"] | Unavailable

type Call = <M extends keyof Methods>(method: M, payload: Methods[M]["payload"]) => Effect.Effect<Methods[M]["success"], Methods[M]["error"]>
const isCall = (client: unknown): client is Call => typeof client === "function"
const isLooseCall = (client: unknown): client is (method: keyof Methods, payload: unknown) => Effect.Effect<AnySuccess, AnyError> =>
  typeof client === "function"
const notFn = () => Effect.die(new Error("the host's RPC client is not a function"))

const callOn = <M extends keyof Methods>(
  runtime: Atom.AtomRuntime<HostClient, Unavailable>,
  method: M,
  payload: Methods[M]["payload"],
): Effect.Effect<Methods[M]["success"], CallError<M>, AtomRegistry.AtomRegistry> =>
  Effect.flatMap(Atom.getResult(runtime, { suspendOnWaiting: true }), (context) => {
    const client: unknown = Context.get(context, HostClient)
    return isCall(client) ? client(method, payload) : notFn()
  })

export const callRpc = <M extends keyof Methods>(
  host: string,
  method: M,
  payload: Methods[M]["payload"],
): Effect.Effect<Methods[M]["success"], CallError<M>, AtomRegistry.AtomRegistry> => callOn(hostRuntime(HostId.make(host)), method, payload)

export const callHub = <M extends keyof Methods>(
  method: M,
  payload: Methods[M]["payload"],
): Effect.Effect<Methods[M]["success"], CallError<M>, AtomRegistry.AtomRegistry> => callOn(hubRuntime, method, payload)

export const callOnClient = (method: keyof Methods, payload: unknown): Effect.Effect<AnySuccess, AnyError, HostClient> =>
  HostClient.use((client: unknown) => (isLooseCall(client) ? client(method, payload) : notFn()))
