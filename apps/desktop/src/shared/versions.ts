export const BOOT_API = 1
export const RELEASE_REPO = "dire-kiwi/huntaway"

const SEMVER = /^v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$/
type Parsed = readonly [number, number, number, ReadonlyArray<string>]

export const parseVersion = (v: unknown): Parsed | null => {
  const m = typeof v === "string" ? SEMVER.exec(v.trim()) : null
  return m === null ? null : [Number(m[1]), Number(m[2]), Number(m[3]), m[4] === undefined ? [] : m[4].split(".")]
}

export const compareVersions = (a: unknown, b: unknown): number => {
  const [x, y] = [parseVersion(a), parseVersion(b)]
  if (x === null || y === null) return Number.NaN
  for (const i of [0, 1, 2] as const) if (x[i] !== y[i]) return x[i] - y[i]
  const [p, q] = [x[3], y[3]]
  if (p.length === 0 || q.length === 0) return q.length - p.length
  for (let i = 0; i < Math.min(p.length, q.length); i++) {
    const [s, t] = [p[i] ?? "", q[i] ?? ""]
    if (s === t) continue
    const [n, m] = [/^\d+$/.test(s), /^\d+$/.test(t)]
    if (n && m) return Number(s) - Number(t)
    return n !== m ? (n ? -1 : 1) : s < t ? -1 : 1
  }
  return p.length - q.length
}

export type AppState = Readonly<Record<string, unknown>>

export const asObject = (value: unknown): Readonly<Record<string, unknown>> =>
  typeof value === "object" && value !== null && !Array.isArray(value) ? Object.fromEntries(Object.entries(value)) : {}

export const stringList = (state: AppState, key: string): ReadonlyArray<string> =>
  Array.isArray(state[key]) ? state[key].filter((v): v is string => typeof v === "string") : []

export const markBad = (state: AppState, version: string): AppState => {
  const bad = stringList(state, "bad")
  return { ...state, bad: bad.includes(version) ? bad : [...bad, version], ...(state["trying"] === version ? { trying: null } : {}) }
}

export const serverExe = (platform: string): string => (platform === "win32" ? "huntaway.exe" : "huntaway")
export const serverFiles = (exe: string): ReadonlyArray<string> => [exe, exe.replace(/^huntaway/, "ia-shim"), "ui/index.html"]

export const chooseServer = (options: {
  readonly state: AppState
  readonly minVersion: string
  readonly skip?: ReadonlyArray<string>
  readonly installed: (version: string) => boolean
}): string | null => {
  const bad = new Set([...stringList(options.state, "bad"), ...(options.skip ?? [])])
  for (const v of [options.state["trying"], options.state["current"], options.state["previous"]])
    if (typeof v === "string" && !bad.has(v) && compareVersions(v, options.minVersion) >= 0 && options.installed(v)) return v
  return null
}

export const chooseShell = (options: {
  readonly state: AppState
  readonly shellBad: ReadonlyArray<string>
  readonly appVersion: string
  readonly installed: (version: string) => boolean
  readonly usable: (version: string) => boolean
}): string | null => {
  const version = chooseServer({ state: options.state, minVersion: options.appVersion, installed: options.installed })
  return version !== null && !options.shellBad.includes(version) && options.usable(version) ? version : null
}

export const shellSuits = (meta: unknown, electronVersion: string): boolean => {
  const shell = asObject(meta)
  return (
    typeof shell["electron"] === "string" &&
    shell["electron"].split(".")[0] === electronVersion.split(".")[0] &&
    typeof shell["boot"] === "number" &&
    shell["boot"] <= BOOT_API
  )
}

export interface BootApi {
  readonly api: number
  readonly running: { readonly version: string } | null
  readonly choose: () => { readonly version: string } | null
}

export const shellChange = (options: {
  readonly boot: { readonly running: string | null; readonly chosen: string | null } | null
  readonly stampNow: string | null
  readonly startStamp: string
}): string | null => {
  const { boot } = options
  if (boot !== null && boot.chosen !== boot.running) return "an update brought a different desktop shell"
  if (boot !== null && boot.running !== null) return null
  return options.stampNow !== null && options.stampNow !== options.startStamp ? "the desktop app changed on disk" : null
}

export type UpdateKind = "appimage" | "pacman"
export const updateKind = (install: string | null): UpdateKind | null =>
  install === null ? null : install.startsWith("appimage:") ? "appimage" : install === "pacman" ? "pacman" : null

export const installKind = (options: {
  readonly platform: string
  readonly appimage: string | null
  readonly resourcesPath: string
  readonly pacmanOwns: () => boolean
}): string => {
  if (options.appimage) return `appimage:${options.appimage}`
  if (options.platform === "darwin") {
    const bundle = options.resourcesPath.replace(/\/+$/, "").split("/").slice(0, -2).join("/")
    if (bundle.endsWith(".app")) return `mac:${bundle}`
  }
  return options.platform === "linux" && options.resourcesPath.startsWith("/opt/") && options.pacmanOwns() ? "pacman" : "other"
}

export const assetPlatform = (platform: string, arch: string): string => `${platform === "darwin" ? "mac" : platform}-${arch}`

export const packageName = (kind: UpdateKind, version: string, platform: string): string => {
  if (kind === "pacman") return `huntaway-${version}-${platform}.pacman`
  const [os = "", arch = ""] = platform.split("-")
  return `huntaway-${version}-${os}-${arch === "x64" ? "x86_64" : arch}.AppImage`
}

export const releaseEnv = (options: {
  readonly releaseUpdates: string | null
  readonly version: string
  readonly shell: string
  readonly install: string
  readonly bundled: string
}): Readonly<Record<string, string>> => ({
  HUNTAWAY_RELEASE_UPDATES: options.releaseUpdates ?? RELEASE_REPO,
  HUNTAWAY_DESKTOP_VERSION: options.version,
  HUNTAWAY_DESKTOP_SHELL: options.shell,
  HUNTAWAY_DESKTOP_INSTALL: options.install,
  HUNTAWAY_BUNDLED_SERVER: options.bundled,
})
