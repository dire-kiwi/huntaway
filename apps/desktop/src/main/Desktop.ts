import { Config, Context, Effect, FileSystem, Layer, Option, Path, Schema } from "effect"
import { configDirFor, dataDirFor, DEFAULT_PORT } from "../shared/paths.ts"
import { asObject } from "../shared/versions.ts"

export interface DesktopFile {
  readonly port: number | null
  readonly dataDir: string | null
  readonly host: string | null
  readonly serverBin: string | null
  readonly serverUrl: string | null
  readonly token: string | null
  readonly skipDbBackup: boolean
}

export interface DesktopShape extends Omit<DesktopInputs, "appData" | "resourcesPath"> {
  readonly configDir: string
  readonly configPath: string
  readonly file: DesktopFile
  readonly port: number
  readonly dataDir: string
  readonly dataDirGiven: boolean
  readonly resourcesDir: string | null
  readonly devUrl: string | null
  readonly releaseUpdates: string | null
  readonly releaseApi: string
  readonly serverBin: string | null
  readonly launcher: string | null
  readonly appimage: string | null
  readonly checkoutRoot: string | null
  readonly desktopEnv: string | null
  readonly home: string
  readonly loginShell: string
  readonly path: string
}

export interface DesktopInputs {
  readonly appData: string
  readonly appPath: string
  readonly shellDir: string
  readonly appVersion: string
  readonly electronVersion: string
  readonly isPackaged: boolean
  readonly resourcesPath: string
  readonly platform: string
  readonly arch: string
}

const Json = Schema.fromJsonString(Schema.Unknown)
const optionalEnv = (name: string) => Config.String(name).pipe(Config.option, Config.map(Option.getOrNull))

export const configDir = (appData: string) => Effect.map(optionalEnv("HUNTAWAY_DESKTOP_DIR"), (envDir) => configDirFor({ envDir, appData }))

export const desktopFile = (value: unknown): DesktopFile => {
  const o = asObject(value)
  const str = (key: string) => (typeof o[key] === "string" && o[key] !== "" ? o[key] : null)
  const port = o["port"]
  return {
    port: typeof port === "number" && Number.isInteger(port) && port > 0 ? port : null,
    dataDir: str("dataDir"),
    host: str("host"),
    serverBin: str("serverBin"),
    serverUrl: str("serverUrl"),
    token: str("token"),
    skipDbBackup: o["skipDbBackup"] === true,
  }
}

export class Desktop extends Context.Service<Desktop, DesktopShape>()("huntaway-desktop/main/Desktop") {
  static readonly layerFrom = (inputs: DesktopInputs) =>
    Layer.effect(
      Desktop,
      Effect.gen(function* () {
        const [fs, path] = yield* Effect.all([FileSystem.FileSystem, Path.Path], { concurrency: 1 })
        const dir = yield* configDir(inputs.appData)
        const configPath = path.join(dir, "desktop.json")
        const text = yield* fs.readFileString(configPath).pipe(Effect.option)
        const parsed = Option.isSome(text) ? yield* Schema.decodeEffect(Json)(text.value).pipe(Effect.option) : Option.none()
        const file = desktopFile(Option.getOrUndefined(parsed))
        const home = yield* Config.String("HOME").pipe(Config.withDefault("/"))
        const envDataDir = yield* optionalEnv("HUNTAWAY_DATA_DIR")
        const envPort = yield* Config.Int("HUNTAWAY_PORT").pipe(Config.option, Config.map(Option.getOrNull))
        const releaseApi = yield* optionalEnv("HUNTAWAY_RELEASE_API")
        return Desktop.of({
          ...inputs,
          configDir: dir,
          configPath,
          file,
          port: envPort ?? file.port ?? DEFAULT_PORT,
          dataDir: dataDirFor({ envDataDir, configDataDir: file.dataDir, home, xdgDataHome: yield* optionalEnv("XDG_DATA_HOME") }),
          dataDirGiven: Boolean(envDataDir) || file.dataDir !== null,
          resourcesDir: (yield* optionalEnv("HUNTAWAY_PACKAGED_RESOURCES")) ?? (inputs.isPackaged ? inputs.resourcesPath : null),
          devUrl: yield* optionalEnv("HUNTAWAY_DEV_URL"),
          releaseUpdates: yield* optionalEnv("HUNTAWAY_RELEASE_UPDATES"),
          releaseApi: (releaseApi?.trim() || "https://api.github.com").replace(/\/+$/, ""),
          serverBin: (yield* optionalEnv("HUNTAWAY_SERVER_BIN")) ?? file.serverBin,
          launcher: yield* optionalEnv("HUNTAWAY_LAUNCHER"),
          appimage: yield* optionalEnv("APPIMAGE"),
          checkoutRoot: inputs.isPackaged ? null : path.resolve(inputs.shellDir, "..", "..", ".."),
          desktopEnv: yield* optionalEnv("XDG_CURRENT_DESKTOP"),
          home,
          loginShell: yield* Config.String("SHELL").pipe(Config.withDefault("/bin/sh")),
          path: yield* Config.String("PATH").pipe(Config.withDefault("/usr/bin:/bin")),
        })
      }),
    )

  static readonly layerTest = (config: Partial<DesktopShape> & { readonly dataDir: string; readonly port: number }) =>
    Layer.succeed(
      Desktop,
      Desktop.of({
        configDir: config.dataDir,
        configPath: `${config.dataDir}/desktop.json`,
        file: desktopFile({}),
        dataDirGiven: true,
        resourcesDir: null,
        devUrl: null,
        releaseUpdates: null,
        releaseApi: "http://127.0.0.1:9",
        serverBin: null,
        launcher: null,
        appimage: null,
        appVersion: "0.1.0",
        electronVersion: "45.3.0",
        isPackaged: false,
        appPath: config.dataDir,
        shellDir: config.dataDir,
        checkoutRoot: null,
        platform: "linux",
        arch: "x64",
        desktopEnv: null,
        home: config.dataDir,
        loginShell: "/bin/sh",
        path: "/usr/bin:/bin",
        ...config,
      }),
    )
}

export const releaseUpdatesOff = (desktop: DesktopShape): boolean =>
  desktop.resourcesDir === null || desktop.file.serverUrl !== null || desktop.releaseUpdates?.trim() === ""
