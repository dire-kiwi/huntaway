import { Effect } from "effect"
import { startFakeAsana } from "../bin/fake-asana.ts"
import type { FakeAsanaData } from "../bin/fake-asana.ts"

export { ASANA_TOKEN, asanaTaskJson, DEFAULT_ASANA } from "../bin/fake-asana.ts"
export type { FakeAsanaData } from "../bin/fake-asana.ts"

export const fakeAsana = (data?: FakeAsanaData) =>
  Effect.acquireRelease(
    Effect.promise(() => startFakeAsana(data)),
    (s) => Effect.sync(s.close),
  ).pipe(Effect.map((s) => s.url))
