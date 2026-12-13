import { Clock, Context, Effect, Layer, Ref } from "effect"
import type { DesktopTarget, TaskId } from "@huntaway/contracts"
import { nowTimestamp } from "../platform/columns.ts"

export const LEASE_MS = 120_000
export type Holder = { readonly task_id: TaskId; readonly at: number }

export class DesktopClaims extends Context.Service<DesktopClaims>()("huntaway-server/desktop/DesktopClaims", {
  make: Effect.gen(function* () {
    const holder = yield* Ref.make<Holder | null>(null)
    const targets = yield* Ref.make<ReadonlyMap<TaskId, DesktopTarget>>(new Map())
    return {
      claim: (task: TaskId, at?: number) =>
        Effect.flatMap(at === undefined ? Clock.currentTimeMillis : Effect.succeed(at), (now) =>
          Ref.modify(holder, (h): readonly [Holder | null, Holder | null] =>
            h !== null && h.task_id !== task && now - h.at < LEASE_MS ? [h, h] : [null, { task_id: task, at: now }],
          ),
        ),
      holder: Effect.flatMap(Clock.currentTimeMillis, (now) => Effect.map(Ref.get(holder), (h) => (h !== null && now - h.at < LEASE_MS ? h : null))),
      release: (task?: TaskId) => Ref.update(holder, (h) => (task === undefined || h?.task_id === task ? null : h)),
      setTarget: (task: TaskId, pid: number, windowId: number | null) =>
        Effect.flatMap(nowTimestamp, (at) => Ref.update(targets, (all) => new Map([...all, [task, { pid, window_id: windowId, at }]]))),
      target: (task: TaskId) => Effect.map(Ref.get(targets), (all) => all.get(task) ?? null),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
