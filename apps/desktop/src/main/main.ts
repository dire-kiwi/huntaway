import { NodeRuntime, NodeServices } from "@effect/platform-node"
import { Config, Console, Effect, Layer, Option } from "effect"
import { Digest } from "effect/crypto"
import { FetchHttpClient } from "effect/http"
import { app } from "electron"
import { configDir, Desktop } from "./Desktop.ts"
import type { DesktopInputs } from "./Desktop.ts"
import { Servers } from "./Servers.ts"
import { runWindows } from "./Windows.ts"

const inputs: DesktopInputs = {
  appData: app.getPath("appData"),
  appPath: app.getAppPath(),
  shellDir: __dirname,
  appVersion: app.getVersion(),
  electronVersion: process.versions.electron ?? "",
  isPackaged: app.isPackaged,
  resourcesPath: process.resourcesPath,
  platform: process.platform,
  arch: process.arch,
}

const early = Effect.gen(function* () {
  app.setPath("userData", yield* configDir(inputs.appData))
  const devUrl = yield* Config.String("HUNTAWAY_DEV_URL").pipe(Config.option)
  if (Option.isNone(devUrl) && !app.requestSingleInstanceLock()) {
    yield* Effect.yieldNow
    app.quit()
    return false
  }
  return true
})

const shell = Effect.gen(function* () {
  const remote = (yield* Desktop).file.serverUrl
  if (remote !== null && remote.startsWith("http:") && URL.canParse(remote)) {
    if (app.isReady()) yield* Console.error("desktop.json was read after Electron was ready: notifications from an http: serverUrl may not work")
    app.commandLine.appendSwitch("unsafely-treat-insecure-origin-as-secure", new URL(remote).origin)
  }
  yield* (yield* Servers).prestart
  yield* Effect.promise(() => app.whenReady())
  return yield* runWindows
}).pipe(Effect.scoped)

const shellLayer = Servers.layer.pipe(
  Layer.provideMerge(Desktop.layerFrom(inputs)),
  Layer.provideMerge(Layer.mergeAll(FetchHttpClient.layer, Digest.layerWebCrypto)),
  Layer.provideMerge(NodeServices.layer),
)

early.pipe(
  Effect.flatMap((goOn) => (goOn ? shell.pipe(Effect.provide(shellLayer), Effect.ensuring(Effect.sync(() => app.quit()))) : Effect.void)),
  Effect.provide(NodeServices.layer),
  NodeRuntime.runMain,
)
