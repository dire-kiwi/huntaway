import { Duration, Effect, Schedule } from "effect"
import { Atom } from "effect/reactivity"
import { registry } from "./registry"

function start(effect: Effect.Effect<void>): () => void {
  const state = { done: false, unmount: (): void => {} }
  const stop = (): void => {
    if (state.done) return
    state.done = true
    state.unmount()
  }
  const fn = Atom.fn<void>()(() => Effect.ensuring(effect, Effect.sync(stop)))
  state.unmount = registry.mount(fn)
  registry.set(fn, undefined)
  return () => {
    if (state.done) return
    registry.set(fn, Atom.Interrupt)
    stop()
  }
}

export const after = (duration: Duration.Input, f: () => void): (() => void) =>
  start(Effect.sleep(Math.max(1, Duration.toMillis(Duration.fromInputUnsafe(duration)))).pipe(Effect.andThen(Effect.sync(f))))

export const every = (duration: Duration.Input, f: () => void): (() => void) =>
  start(Effect.sync(f).pipe(Effect.delay(duration), Effect.repeat(Schedule.spaced(duration)), Effect.asVoid))
