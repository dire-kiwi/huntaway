import { Effect, FileSystem, Schema } from "effect"
import { REPO_ROOT } from "./fakeAgent.ts"
import { fakeBin } from "./helpers.ts"

export const FAKE_CUA_DRIVER = `${REPO_ROOT}packages/testing/bin/fake-cua-driver`

export const FakeCuaCall = Schema.Struct({ tool: Schema.String, args: Schema.Record(Schema.String, Schema.Unknown) })
export type FakeCuaCall = typeof FakeCuaCall.Type
const Calls = Schema.Array(Schema.fromJsonString(FakeCuaCall))

export interface FakeCuaDriver {
  readonly bin: string
  readonly calls: Effect.Effect<ReadonlyArray<FakeCuaCall>>
  readonly fail: (tool: string | null) => Effect.Effect<void>
}

export const fakeCuaDriver = Effect.gen(function* () {
  const fs = yield* FileSystem.FileSystem
  const { dir, bin } = yield* fakeBin("cua-driver", "HUNTAWAY_FAKE_CUA_DIR", "{dir}", FAKE_CUA_DRIVER)
  return {
    bin,
    calls: fs.readFileString(`${dir}/calls.jsonl`).pipe(
      Effect.orElseSucceed(() => ""),
      Effect.flatMap((text) => Schema.decodeEffect(Calls)(text.split("\n").filter(Boolean))),
      Effect.orDie,
    ),
    fail: (tool) => (tool === null ? fs.remove(`${dir}/fail`, { force: true }) : fs.writeFileString(`${dir}/fail`, tool)).pipe(Effect.orDie),
  } satisfies FakeCuaDriver
})
