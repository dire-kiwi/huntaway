import { boardAtom, callHub, serverUrlAtom, tokenAtom, tokenPendingAtom } from "@huntaway/client"
import { Cause, Exit } from "effect"
import { isTagged, runExit } from "./mutation"
import { registry } from "./registry"
import { loadStorage, saveStorage } from "./storage"

const TOKEN_KEY = "ia.token"
const OPEN_KEY = "ia.openBoard"

export const isOpenBoard = (): boolean => loadStorage(OPEN_KEY) === "1"
export const rpcUrl = (location: Pick<Location, "protocol" | "host">): string => `${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/api/rpc`

function captureTokenFromUrl(): void {
  const url = new URL(window.location.href)
  const token = url.searchParams.get("token")
  if (!token) return
  saveStorage(TOKEN_KEY, token)
  url.searchParams.delete("token")
  window.history.replaceState(window.history.state, "", url.pathname + url.search + url.hash)
}

export function signIn(token: string): void {
  saveStorage(TOKEN_KEY, token)
  registry.set(tokenAtom, token)
}

function fetchOpenToken(): Promise<boolean> {
  return runExit(callHub("public.openToken", undefined)).then((exit) => {
    if (Exit.isFailure(exit)) {
      if (isTagged(Cause.squash(exit.cause), "NotFound")) saveStorage(OPEN_KEY, "0")
      return false
    }
    saveStorage(OPEN_KEY, "1")
    const { token } = exit.value
    if (!token || token === registry.get(tokenAtom)) return false
    signIn(token)
    return true
  })
}

export function startAuth(): void {
  captureTokenFromUrl()
  registry.set(serverUrlAtom, rpcUrl(window.location))
  const token = loadStorage(TOKEN_KEY)
  registry.set(tokenAtom, token ?? "")
  if (token === null) {
    registry.set(tokenPendingAtom, true)
    void fetchOpenToken().finally(() => registry.set(tokenPendingAtom, false))
  } else if (loadStorage(OPEN_KEY) !== "0") void fetchOpenToken()
  let refused = false
  registry.subscribe(
    boardAtom,
    (b) => {
      const now = b.authed === false
      if (now && !refused && loadStorage(OPEN_KEY) !== "0") void fetchOpenToken()
      refused = now
    },
    { immediate: true },
  )
  window.addEventListener("storage", (e) => {
    if (e.key === TOKEN_KEY) registry.set(tokenAtom, e.newValue ?? "")
  })
}
