import { Effect, FileSystem, Path, Schema } from "effect"
import { fileURLToPath } from "node:url"

export const threadFixturesDir = fileURLToPath(new URL("../fixtures/threads", import.meta.url))
export type ThreadHarness = "claude" | "codex"
export type JsonObject = Readonly<Record<string, unknown>>

export interface ThreadScenario {
  readonly harness: ThreadHarness
  readonly name: string
  readonly dir: string
}

export interface ThreadScenarioData extends ThreadScenario {
  readonly fixture: JsonObject
  readonly session: ReadonlyArray<JsonObject>
  readonly expected: ReadonlyArray<JsonObject>
}

const parse = Schema.decodeUnknownEffect(Schema.fromJsonString(Schema.Record(Schema.String, Schema.Unknown)))

export const readJsonFile = (file: string) => Effect.flatMap(FileSystem.FileSystem, (fs) => Effect.flatMap(fs.readFileString(file), parse)).pipe(Effect.orDie)

export const readJsonLines = (file: string) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const lines = (yield* fs.readFileString(file)).split("\n").filter((line) => line.trim() !== "")
    return yield* Effect.forEach(lines, (line) => parse(line), { concurrency: 1 })
  }).pipe(Effect.orDie)

export const threadScenarios = Effect.gen(function* () {
  const fs = yield* FileSystem.FileSystem
  const path = yield* Path.Path
  const lists = yield* Effect.forEach(
    ["claude", "codex"] as const,
    (harness) =>
      Effect.map(fs.readDirectory(path.join(threadFixturesDir, harness)), (names) =>
        names.toSorted().map((name): ThreadScenario => ({ harness, name, dir: path.join(threadFixturesDir, harness, name) })),
      ),
    { concurrency: 1 },
  )
  return lists.flat()
}).pipe(Effect.orDie)

export const readThreadScenario = (scenario: ThreadScenario) =>
  Effect.gen(function* () {
    const path = yield* Path.Path
    const fixture = yield* readJsonFile(path.join(scenario.dir, "fixture.json"))
    const session = yield* readJsonLines(path.join(scenario.dir, "session.jsonl"))
    const expected = yield* readJsonLines(path.join(scenario.dir, "expected.jsonl"))
    return { ...scenario, fixture, session, expected } satisfies ThreadScenarioData
  })
