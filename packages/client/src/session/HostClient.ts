import { Context } from "effect"
import type { RpcClientError, RpcClient, RpcGroup } from "effect/rpc"
import { HostRpcs, HubRpcs, PublicRpcs } from "@huntaway/contracts"

export const ClientRpcs = PublicRpcs.merge(HostRpcs, HubRpcs)
export type ClientRpcs = RpcGroup.Rpcs<typeof ClientRpcs>

export class HostClient extends Context.Service<HostClient, RpcClient.RpcClient.Flat<ClientRpcs, RpcClientError.RpcClientError>>()(
  "@huntaway/client/session/HostClient",
) {}
