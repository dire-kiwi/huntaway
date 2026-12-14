import { Context, Effect, FileSystem, Layer, Path } from "effect"
import { ServerConfig } from "./ServerConfig.ts"
import { StartupError } from "./StartupError.ts"

const makeDataDir = (root: string) => {
  const at = (...parts: ReadonlyArray<string>) => [root, ...parts].join("/")
  return {
    root,
    database: at("board.db"),
    backups: at("backups"),
    attachments: at("attachments"),
    attachment: (id: string) => at("attachments", id),
    runs: at("runs"),
    runDir: (runId: string) => at("runs", runId),
    projectDir: (projectId: string) => at("projects", projectId),
    profileDir: (profileId: string) => at("profiles", profileId),
    documents: (taskId: string) => at("documents", taskId),
    file: (name: string) => at(name),
  }
}

export type DataDirShape = ReturnType<typeof makeDataDir>

export class DataDir extends Context.Service<DataDir, DataDirShape>()("huntaway-server/platform/DataDir") {
  static readonly make = makeDataDir

  static readonly layer = Layer.effect(
    DataDir,
    Effect.gen(function* () {
      const config = yield* ServerConfig
      const fs = yield* FileSystem.FileSystem
      const wanted = (yield* Path.Path).resolve(config.dataDir)
      const root = yield* Effect.gen(function* () {
        yield* fs.makeDirectory(wanted, { recursive: true, mode: 0o700 })
        yield* fs.chmod(wanted, 0o700)
        return yield* fs.realPath(wanted)
      }).pipe(Effect.mapError((e) => new StartupError({ reason: `can't use the data folder ${wanted}: ${e.message}` })))
      return DataDir.of(makeDataDir(root))
    }),
  )
}
