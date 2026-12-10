import { Duration, Effect } from "effect"
import type { AsyncResult } from "effect/reactivity"
import { Atom } from "effect/reactivity"
import { HostId, TaskId, type DesktopFrame } from "@huntaway/contracts"
import type { CallError } from "./rpc.ts"
import { HostClient } from "./session/HostClient.ts"
import { hostRuntime } from "./session/sessions.ts"

/** What the desktop view shows for one task: the latest frame (retained while unchanged or stopped) and any status reason. */
export interface DesktopFrameView {
  readonly frame: DesktopFrame | null
  readonly reason: string | null
}

export type DesktopFrameResult = AsyncResult.AsyncResult<DesktopFrameView, CallError<"desktop.frame">>

const MAX_CACHED_FRAMES = 20

const frameCacheAtom = Atom.make(() => new Map<string, DesktopFrame>()).pipe(Atom.keepAlive)

const rememberFrame = (cache: Map<string, DesktopFrame>, key: string, frame: DesktopFrame): void => {
  cache.delete(key)
  cache.set(key, frame)
  while (cache.size > MAX_CACHED_FRAMES) {
    const oldest = cache.keys().next()
    if (oldest.done === true) break
    cache.delete(oldest.value)
  }
}

const source = Atom.family((key: string) => {
  const [host = "", taskId = ""] = key.split("\u0000")
  const id = TaskId.make(taskId)
  return hostRuntime(HostId.make(host))
    .atom((get) =>
      Effect.gen(function* () {
        const client = yield* HostClient
        const cache = get.once(frameCacheAtom)
        const latest = cache.get(key) ?? null
        const res = yield* client("desktop.frame", latest?.hash === undefined ? { task_id: id } : { task_id: id, if_none_match: latest.hash })
        if (res.frame !== null) {
          rememberFrame(cache, key, res.frame)
          return { frame: res.frame, reason: null }
        }
        if (res.unchanged === true) {
          return { frame: latest, reason: null }
        }
        return { frame: latest, reason: res.reason ?? null }
      }),
    )
    .pipe(Atom.setIdleTTL("10 seconds"))
})

const polled = Atom.family((key: string) => {
  const [host = "", taskId = "", ms = "0"] = key.split("\u0000")
  const base = source(`${host}\u0000${taskId}`)
  const every = Number(ms)
  return every > 0 ? Atom.withRefresh(base, Duration.millis(every)) : base
})

/**
 * Polls `desktop.frame` for a task through a single atom per `(host, task)` so `if_none_match` never fragments the
 * query cache or oscillates when frames alternate (HE-159).
 */
export const desktopFrameAtom = (host: string, taskId: TaskId, refresh?: Duration.Input): Atom.Atom<DesktopFrameResult> => {
  const ms = refresh === undefined ? 0 : Duration.toMillis(Duration.fromInputUnsafe(refresh))
  return polled(`${host}\u0000${taskId}\u0000${ms}`)
}
