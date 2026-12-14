import { useAtomValue } from "@effect/atom-react"
import { query, type QueryResult } from "@huntaway/client"
import type { PluginInfo } from "@huntaway/contracts"
import { AsyncResult, Atom } from "effect/reactivity"
import { resultError, resultValue } from "../ui/Loading"

const none: Atom.Atom<QueryResult<"plugins.list">> = Atom.make<QueryResult<"plugins.list">>(AsyncResult.initial())
const empty: ReadonlyArray<PluginInfo> = []

export function usePluginList(host: string | null): ReadonlyArray<PluginInfo> | null {
  const result = useAtomValue(host ? query("plugins.list", host, undefined) : none)
  return resultValue(result) ?? (resultError(result) === null ? null : empty)
}

export const usePlugins = (host: string | null): ReadonlyArray<PluginInfo> => usePluginList(host) ?? empty
