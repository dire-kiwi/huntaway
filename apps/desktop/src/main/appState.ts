import { Effect, FileSystem, Option, Path, Schema } from "effect"
import { asObject, markBad } from "../shared/versions.ts"

const Json = Schema.fromJsonString(Schema.Unknown)
const PrettyJson = Schema.fromJsonString(Schema.Unknown, { space: 2 })

export const readJsonObject = Effect.fn("appState.readJson")(function* (file: string) {
  const text = yield* (yield* FileSystem.FileSystem).readFileString(file).pipe(Effect.option)
  return Option.isNone(text) ? asObject(undefined) : asObject(Option.getOrUndefined(yield* Schema.decodeEffect(Json)(text.value).pipe(Effect.option)))
})

export const readAppState = Effect.fn("appState.read")(function* (appDir: string) {
  return yield* readJsonObject((yield* Path.Path).join(appDir, "state.json"))
})

export const writeJsonFile = Effect.fn("appState.writeJson")(function* (file: string, value: unknown) {
  const fs = yield* FileSystem.FileSystem
  const tmp = `${file}.${process.pid}.tmp`
  yield* fs.writeFileString(tmp, `${yield* Schema.encodeEffect(PrettyJson)(value).pipe(Effect.orDie)}\n`)
  yield* fs.rename(tmp, file)
})

export const markVersionBad = Effect.fn("appState.markBad")(function* (appDir: string, version: string) {
  const path = yield* Path.Path
  yield* writeJsonFile(path.join(appDir, "state.json"), markBad(yield* readAppState(appDir), version))
})
