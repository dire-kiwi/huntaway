import { mkdirSync, readFileSync, renameSync, statSync, writeFileSync } from "node:fs"
import { join } from "node:path"
import { asObject, chooseShell, serverExe, serverFiles, shellSuits, stringList } from "../shared/versions.ts"

export const readJson = (file: string): Readonly<Record<string, unknown>> => {
  try {
    return asObject(JSON.parse(readFileSync(file, "utf8")))
  } catch {
    return {}
  }
}

export const writeJson = (file: string, value: unknown): void => {
  const tmp = `${file}.${process.pid}.tmp`
  writeFileSync(tmp, `${JSON.stringify(value, null, 2)}\n`)
  renameSync(tmp, file)
}

const isFile = (path: string): boolean => {
  try {
    return statSync(path).isFile()
  } catch {
    return false
  }
}

export const readShellState = (appDir: string): Readonly<Record<string, unknown>> => readJson(join(appDir, "shell-state.json"))
export const writeShellState = (appDir: string, state: Readonly<Record<string, unknown>>): void => {
  mkdirSync(appDir, { recursive: true })
  writeJson(join(appDir, "shell-state.json"), state)
}

export const tryingOf = (state: Readonly<Record<string, unknown>>): { readonly version: string; readonly pid: number } | null => {
  const trying = asObject(state["trying"])
  return typeof trying["version"] === "string" && typeof trying["pid"] === "number" ? { version: trying["version"], pid: trying["pid"] } : null
}

export const markShellBad = (appDir: string, version: string): void => {
  const state = readShellState(appDir)
  const bad = stringList(state, "bad")
  const { trying: _trying, ...rest } = state
  writeShellState(appDir, { ...(tryingOf(state)?.version === version ? rest : state), bad: bad.includes(version) ? bad : [...bad, version] })
}

export const alive = (pid: number): boolean => {
  if (!Number.isInteger(pid) || pid <= 0) return false
  try {
    process.kill(pid, 0)
    return true
  } catch (error) {
    return typeof error === "object" && error !== null && "code" in error && error.code === "EPERM"
  }
}

export interface ShellChoice {
  readonly appDir: string
  readonly appVersion: string
  readonly electronVersion: string
  readonly platform?: string
}

export const findShell = (options: ShellChoice): { readonly dir: string; readonly version: string } | null => {
  const exe = serverExe(options.platform ?? process.platform)
  const version = chooseShell({
    state: readJson(join(options.appDir, "state.json")),
    shellBad: stringList(readShellState(options.appDir), "bad"),
    appVersion: options.appVersion,
    installed: (v) => serverFiles(exe).every((file) => isFile(join(options.appDir, v, file))),
    usable: (v) =>
      isFile(join(options.appDir, v, "electron", "main.cjs")) &&
      shellSuits(readJson(join(options.appDir, v, "electron", "shell.json")), options.electronVersion),
  })
  return version === null ? null : { dir: join(options.appDir, version, "electron"), version }
}

export const settleCrash = (appDir: string, log: (line: string) => void): boolean => {
  const trying = tryingOf(readShellState(appDir))
  if (trying === null) return false
  if (trying.pid !== process.pid && alive(trying.pid)) return true
  log(`the desktop shell ${trying.version} stopped without quitting; using the one in the package`)
  markShellBad(appDir, trying.version)
  return false
}
