import { Effect, FileSystem, Option, Schema } from "effect"
import { emptyInstalled, fromRecord, toRecord } from "./installed.ts"
import type { Installed } from "./installed.ts"
import { parseVersion } from "./semver.ts"
import { RELEASE_FILES } from "./tarball.ts"

const StateJson = Schema.fromJsonString(Schema.Record(Schema.String, Schema.Unknown))

export const versionDir = (app: string, v: string): string | null => (parseVersion(v) === null ? null : `${app}/${v}`)

export const complete = (dir: string) =>
  Effect.flatMap(FileSystem.FileSystem, (fs) =>
    Effect.forEach(
      RELEASE_FILES,
      (f) =>
        fs.stat(`${dir}/${f}`).pipe(
          Effect.map((i) => i.type === "File"),
          Effect.orElseSucceed(() => false),
        ),
      {
        concurrency: 1,
      },
    ).pipe(Effect.map((files) => files.every(Boolean))),
  )

export const readInstalled = (app: string) =>
  Effect.gen(function* () {
    const text = yield* (yield* FileSystem.FileSystem).readFileString(`${app}/state.json`).pipe(Effect.option)
    if (Option.isNone(text)) return emptyInstalled
    return yield* Schema.decodeEffect(StateJson)(text.value).pipe(
      Effect.map(fromRecord),
      Effect.catch((e) => Effect.logWarning(`ignoring ${app}/state.json: ${e.message}`).pipe(Effect.as(emptyInstalled))),
    )
  })

export const writeInstalled = (app: string, s: Installed) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const text = yield* Schema.encodeEffect(StateJson)(toRecord(s)).pipe(Effect.orDie)
    const tmp = `${app}/state.json.${process.pid}.tmp`
    yield* fs.makeDirectory(app, { recursive: true })
    yield* fs.writeFileString(tmp, `${text}\n`)
    yield* fs.rename(tmp, `${app}/state.json`).pipe(Effect.tapError(() => fs.remove(tmp, { force: true }).pipe(Effect.ignore)))
  })

export const runningFromApp = (app: string, exe: string | null) =>
  Effect.gen(function* () {
    if (exe === null) return null
    const fs = yield* FileSystem.FileSystem
    const real = yield* fs.realPath(exe).pipe(Effect.orElseSucceed(() => null))
    const root = yield* fs.realPath(app).pipe(Effect.orElseSucceed(() => null))
    if (real === null || root === null || !real.endsWith("/huntaway")) return null
    const dir = real.slice(0, -"/huntaway".length)
    const v = dir.slice(dir.lastIndexOf("/") + 1)
    return dir.slice(0, dir.lastIndexOf("/")) === root && parseVersion(v) !== null ? v : null
  })
