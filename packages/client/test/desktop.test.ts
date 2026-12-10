import { describe, expect, it } from "@effect/vitest"
import { Effect } from "effect"
import { AsyncResult } from "effect/reactivity"
import { TaskId, Timestamp, type DesktopFrame, type DesktopFrameResult } from "@huntaway/contracts"
import { boardAtom, desktopFrameAtom } from "../src/index.ts"
import { fakeHost } from "./fakeHost.ts"
import { registryFor, until } from "./registry.ts"

const T1 = TaskId.make("task-1")
const AT = Timestamp.make("2026-12-10T12:00:00.000Z")

const makeFrame = (data: string, hash: string): DesktopFrame => ({
  mime: "image/png",
  data,
  width: 64,
  height: 64,
  pid: 4242,
  window_id: 7,
  at: AT,
  hash,
})

describe("desktopFrameAtom", () => {
  it.effect("polls with if_none_match through a single atom across alternating frames A -> B -> A without oscillating (HE-159)", () =>
    Effect.gen(function* () {
      const a = yield* fakeHost("host-a")
      const frameA = makeFrame("frame-a", "hash-a")
      const frameB = makeFrame("frame-b", "hash-b")
      const sequence: ReadonlyArray<DesktopFrameResult> = [
        { frame: frameA },
        { frame: frameB },
        { frame: frameA },
        { frame: null, unchanged: true },
        { frame: null, reason: "Driver stopped." },
      ]
      const seenHashes: Array<string | undefined> = []
      let step = 0
      a.on("desktop.frame", (payload) =>
        Effect.sync(() => {
          const hash =
            typeof payload === "object" && payload !== null && "if_none_match" in payload && typeof payload.if_none_match === "string"
              ? payload.if_none_match
              : undefined
          seenHashes.push(hash)
          return sequence[step++] ?? { frame: null, unchanged: true }
        }),
      )

      const registry = yield* registryFor(a)
      yield* until(registry, boardAtom, (b) => b.loaded)
      const atom = desktopFrameAtom(a.id, T1)
      expect(desktopFrameAtom(a.id, T1)).toBe(atom)
      registry.mount(atom)

      const r1 = yield* until(registry, atom, (r) => AsyncResult.isSuccess(r) && r.value.frame?.hash === "hash-a")
      expect(AsyncResult.getOrThrow(r1)).toEqual({ frame: frameA, reason: null })

      registry.refresh(atom)
      const r2 = yield* until(registry, atom, (r) => AsyncResult.isSuccess(r) && r.value.frame?.hash === "hash-b")
      expect(AsyncResult.getOrThrow(r2)).toEqual({ frame: frameB, reason: null })

      // Returning to frame A must cleanly show A with if_none_match="hash-b", not bounce back to B.
      registry.refresh(atom)
      const r3 = yield* until(registry, atom, (r) => AsyncResult.isSuccess(r) && r.value.frame?.hash === "hash-a")
      expect(AsyncResult.getOrThrow(r3)).toEqual({ frame: frameA, reason: null })

      // Unchanged reply keeps frame A with no reason.
      registry.refresh(atom)
      yield* until(registry, atom, (r) => AsyncResult.isSuccess(r) && seenHashes.length === 4)
      expect(AsyncResult.getOrThrow(registry.get(atom))).toEqual({ frame: frameA, reason: null })

      // Driver stopped keeps frame A and surfaces the reason.
      registry.refresh(atom)
      const r5 = yield* until(registry, atom, (r) => AsyncResult.isSuccess(r) && r.value.reason === "Driver stopped.")
      expect(AsyncResult.getOrThrow(r5)).toEqual({ frame: frameA, reason: "Driver stopped." })

      expect(seenHashes).toEqual([undefined, "hash-a", "hash-b", "hash-a", "hash-a"])
    }).pipe(Effect.scoped),
  )
})
