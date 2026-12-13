import { useAtomValue } from "@effect/atom-react"
import { Clock, DateTime, Stream } from "effect"
import { AsyncResult, Atom } from "effect/reactivity"

export const nowMillis = (): number => DateTime.toEpochMillis(DateTime.nowUnsafe())

const ticks = Atom.family((step: number) => Atom.make(Stream.tick(step).pipe(Stream.mapEffect(() => Clock.currentTimeMillis, { concurrency: 1 }))))

export const useNow = (step: number): number => useAtomValue(ticks(step), (r) => Math.floor(AsyncResult.getOrElse(r, nowMillis) / step) * step)
