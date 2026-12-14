import { homedir } from "node:os"
import { join } from "node:path"
import { app } from "electron"
import { configDirFor, dataDirFor } from "../shared/paths.ts"
import { BOOT_API } from "../shared/versions.ts"
import type { BootApi } from "../shared/versions.ts"
import { findShell, markShellBad, readJson, readShellState, settleCrash, tryingOf, writeShellState } from "./shells.ts"

const SURVIVED_MS = 20_000
const env = (name: string): string | null => process.env[name] ?? null
const own = () => require(join(__dirname, "main.cjs"))

const boot = (): void => {
  const resources = env("HUNTAWAY_PACKAGED_RESOURCES") ?? (app.isPackaged ? process.resourcesPath : null)
  const config = readJson(join(configDirFor({ envDir: env("HUNTAWAY_DESKTOP_DIR"), appData: app.getPath("appData") }), "desktop.json"))
  if (resources === null || typeof config["serverUrl"] === "string" || env("HUNTAWAY_RELEASE_UPDATES")?.trim() === "") return void own()
  const appDir = join(
    dataDirFor({
      envDataDir: env("HUNTAWAY_DATA_DIR"),
      configDataDir: typeof config["dataDir"] === "string" ? config["dataDir"] : null,
      home: homedir(),
      xdgDataHome: env("XDG_DATA_HOME"),
    }),
    "app",
  )
  const params = { appDir, appVersion: app.getVersion(), electronVersion: process.versions.electron ?? "" }
  const otherRunning = settleCrash(appDir, (line) => console.error(line))
  const choice = findShell(params)
  const api: BootApi = { api: BOOT_API, running: choice, choose: () => findShell(params) }
  Reflect.set(globalThis, "huntawayBoot", api)
  if (choice === null) return void own()

  const clearMarker = () => {
    try {
      const state = readShellState(appDir)
      if (tryingOf(state)?.pid === process.pid) {
        const { trying: _trying, ...rest } = state
        writeShellState(appDir, rest)
      }
    } catch {
      // Best-effort cleanup.
    }
  }
  if (!otherRunning) writeShellState(appDir, { ...readShellState(appDir), trying: { version: choice.version, pid: process.pid } })
  try {
    console.log(`loading the desktop shell from huntaway ${choice.version}: ${choice.dir}`)
    require(join(choice.dir, "main.cjs"))
  } catch (error) {
    console.error(`the desktop shell in huntaway ${choice.version} failed to load: ${error instanceof Error ? (error.stack ?? error.message) : String(error)}`)
    markShellBad(appDir, choice.version)
    const appimage = env("APPIMAGE")
    app.relaunch(appimage === null ? undefined : { execPath: appimage, args: process.argv.slice(1) })
    app.exit(0)
    return
  }
  setTimeout(clearMarker, SURVIVED_MS).unref()
  app.on("before-quit", clearMarker)
}

boot()
