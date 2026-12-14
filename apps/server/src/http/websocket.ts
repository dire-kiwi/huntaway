import { RpcSerialization } from "effect/rpc"

export const MAX_MESSAGE = 16 * 1024 * 1024
export const websocketOptions = { perMessageDeflate: { threshold: 1024 }, maxPayload: MAX_MESSAGE } as const
export const RpcNdjsonServer = RpcSerialization.layerNdjsonWith({ maxBufferSize: MAX_MESSAGE })
