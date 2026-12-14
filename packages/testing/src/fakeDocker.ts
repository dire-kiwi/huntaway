import { Effect, FileSystem, Schema } from "effect"
import { REPO_ROOT } from "./fakeAgent.ts"
import { fakeBin } from "./helpers.ts"

export const FAKE_DOCKER = `${REPO_ROOT}packages/testing/bin/fake-docker`

const Calls = Schema.Array(Schema.fromJsonString(Schema.Array(Schema.String)))
const Files = Schema.fromJsonString(
  Schema.Struct({ containers: Schema.Record(Schema.String, Schema.Struct({ files: Schema.Record(Schema.String, Schema.String) })) }),
)

export interface FakeDocker {
  readonly bin: string
  readonly calls: Effect.Effect<ReadonlyArray<ReadonlyArray<string>>>
  readonly files: (name: string) => Effect.Effect<Readonly<Record<string, string>>>
  readonly setSpacesdPort: (port: number) => Effect.Effect<void>
  readonly setFail: (command: string, reason: string | null) => Effect.Effect<void>
  readonly setDown: (down: boolean) => Effect.Effect<void>
}

export const fakeDocker = Effect.gen(function* () {
  const fs = yield* FileSystem.FileSystem
  const { dir, bin } = yield* fakeBin("docker", "HUNTAWAY_FAKE_DOCKER_DIR", "{dir}", FAKE_DOCKER)
  return {
    bin,
    calls: fs.readFileString(`${dir}/calls.jsonl`).pipe(
      Effect.orElseSucceed(() => ""),
      Effect.flatMap((text) => Schema.decodeEffect(Calls)(text.split("\n").filter(Boolean))),
      Effect.orDie,
    ),
    files: (name) =>
      fs.readFileString(`${dir}/state.json`).pipe(
        Effect.flatMap(Schema.decodeEffect(Files)),
        Effect.map((s) => s.containers[name]?.files ?? {}),
        Effect.orDie,
      ),
    setSpacesdPort: (port) => fs.writeFileString(`${dir}/spacesd-port`, `${port}`).pipe(Effect.orDie),
    setFail: (command, reason) =>
      (reason === null ? fs.remove(`${dir}/fail-${command}`, { force: true }) : fs.writeFileString(`${dir}/fail-${command}`, reason)).pipe(Effect.orDie),
    setDown: (down) => (down ? fs.writeFileString(`${dir}/down`, "") : fs.remove(`${dir}/down`, { force: true })).pipe(Effect.orDie),
  } satisfies FakeDocker
})
