import { Config, Context, Effect, FileSystem, Layer, Option, Redacted, Schema } from "effect"
import { Flag } from "effect/cli"
import { userInfo } from "node:os"
import { StartupError } from "./StartupError.ts"

const optStr = (name: string, env: string, desc: string) =>
  Flag.String(name).pipe(Flag.withDescription(desc), Flag.withFallbackConfig(Config.String(env)), Flag.optional)
const boolFlag = (name: string, env: string, desc: string) =>
  Flag.Boolean(name).pipe(Flag.withDescription(desc), Flag.withFallbackConfig(Config.Boolean(env)), Flag.withDefault(false))
const optRedacted = (name: string, env: string, desc: string) =>
  Flag.Redacted(name).pipe(Flag.withDescription(desc), Flag.withFallbackConfig(Config.Redacted(env)), Flag.optional)

export const serveFlags = {
  host: optStr("host", "HUNTAWAY_HOST", "Address to listen on (default 0.0.0.0)"),
  port: Flag.Int("port").pipe(
    Flag.withDescription("Port to listen on (0 picks a free one)"),
    Flag.withFallbackConfig(Config.Int("HUNTAWAY_PORT")),
    Flag.withDefault(7879),
  ),
  dataDir: optStr("data-dir", "HUNTAWAY_DATA_DIR", "The board's data folder (default ~/.local/share/huntaway-effect)"),
  uiDir: optStr("ui-dir", "HUNTAWAY_UI_DIR", "The built web UI to serve (default apps/web/dist of this checkout)"),
  name: optStr("name", "HUNTAWAY_NAME", "This host's name"),
  token: optRedacted("token", "HUNTAWAY_TOKEN", "The board token (default: the data folder's auth_token, made on first start)"),
  demo: boolFlag("demo", "HUNTAWAY_DEMO", "Seed a Default profile with a Demo project on a board with no profiles"),
  openToken: boolFlag("open-token", "HUNTAWAY_OPEN_TOKEN", "Give the token to any browser that asks (previews and test servers)"),
  profiles: Flag.String("profile").pipe(
    Flag.withDescription("NAME=DIR: make sure a profile of that name exists, on that Claude config folder (repeatable)"),
    Flag.atLeast(0),
  ),
  skipDbBackup: boolFlag("skip-db-backup", "HUNTAWAY_SKIP_DB_BACKUP", "Start even when the database cannot be backed up before migrating"),
  shimBin: optStr(
    "shim-bin",
    "HUNTAWAY_SHIM_BIN",
    "The ia-shim binary agents run under (default: the checkout's target/{release,debug}, else beside bin/huntaway)",
  ),
  claudeBin: optStr("claude-bin", "HUNTAWAY_CLAUDE_BIN", "The Claude Code program agents' runs start (default claude, on PATH)"),
  ghBin: optStr("gh-bin", "HUNTAWAY_GH_BIN", "The GitHub CLI the gh tools and the board's own GitHub calls run (default gh, on PATH)"),
  codexBin: optStr("codex-bin", "HUNTAWAY_CODEX_BIN", "The Codex program Codex runs and queries start (default codex, on PATH)"),
  noAgents: boolFlag("no-agents", "HUNTAWAY_NO_AGENTS", "Run no agent at all (test servers)"),
  hub: optStr("hub", "HUNTAWAY_HUB", "URL[,URL]: hubs to dial in to as one of their hosts (with --hub-token)"),
  hubToken: optRedacted("hub-token", "HUNTAWAY_HUB_TOKEN", "The hub token of the hubs given with --hub"),
  noDiscovery: boolFlag("no-discovery", "HUNTAWAY_NO_DISCOVERY", "Neither answer nor send mDNS queries for other hosts (test servers)"),
  sourceDir: optStr("source-dir", "HUNTAWAY_SOURCE_DIR", "The source checkout to rebuild from (default: the checkout this server runs from, if any)"),
  updateFrom: optStr("update-from", "HUNTAWAY_UPDATE_FROM", "URL of a deployment of the board whose commit this host offers to update to"),
  releaseUpdates: optStr("release-updates", "HUNTAWAY_RELEASE_UPDATES", "OWNER/REPO: update from that GitHub repository's releases"),
  telemetryUrl: optStr(
    "telemetry-url",
    "HUNTAWAY_TELEMETRY_URL",
    "The ClickHouse telemetry goes to while the host's settings have none (http://USER:PASSWORD@HOST:8123/DATABASE)",
  ),
}

/** Server env vars stripped from child agent/project environments so nested servers do not inherit them. */
export const SERVE_ENV = [
  "HUNTAWAY_HOST",
  "HUNTAWAY_PORT",
  "HUNTAWAY_DATA_DIR",
  "HUNTAWAY_UI_DIR",
  "HUNTAWAY_SOURCE_DIR",
  "HUNTAWAY_UPDATE_FROM",
  "HUNTAWAY_RELEASE_UPDATES",
  "HUNTAWAY_RELEASE_API",
  "HUNTAWAY_NAME",
  "HUNTAWAY_HUB",
  "HUNTAWAY_HUB_TOKEN",
  "HUNTAWAY_TOKEN",
  "HUNTAWAY_DEMO",
  "HUNTAWAY_OPEN_TOKEN",
  "HUNTAWAY_PROFILES",
  "HUNTAWAY_DESKTOP_VERSION",
  "HUNTAWAY_DESKTOP_SHELL",
  "HUNTAWAY_DESKTOP_INSTALL",
  "HUNTAWAY_BUNDLED_SERVER",
  "HUNTAWAY_TELEMETRY_URL",
  "HUNTAWAY_SKIP_DB_BACKUP",
  "HUNTAWAY_NO_AGENTS",
  "HUNTAWAY_NO_DISCOVERY",
  "HUNTAWAY_SSH_BIN",
  "HUNTAWAY_GH_BIN",
  "HUNTAWAY_ASANA_URL",
  "HUNTAWAY_CUA_DRIVER",
  "HUNTAWAY_CUA_DRIVER_RELEASE",
  "HUNTAWAY_DESKTOP_LOCKED",
  "HUNTAWAY_DOCKER",
  "HUNTAWAY_SPACES_IMAGE",
  "HUNTAWAY_CHROME",
  "HUNTAWAY_CHROME_RELEASE",
  "HUNTAWAY_CHROME_SANDBOX",
  "HUNTAWAY_TASK_ID",
] as const

const AGENT_ENV: Readonly<Record<string, undefined>> = Object.fromEntries(SERVE_ENV.map((name) => [name, undefined]))

export type ServeFlags = Omit<ServeArgs, "host"> & { readonly host: Option.Option<string> }
export const DEFAULT_HOST = "0.0.0.0"
export const serveArgs = (flags: ServeFlags, defaultHost: string = DEFAULT_HOST): ServeArgs => ({
  ...flags,
  host: Option.getOrElse(flags.host, () => defaultHost),
})

export interface ServeArgs {
  readonly host: string
  readonly port: number
  readonly dataDir: Option.Option<string>
  readonly uiDir: Option.Option<string>
  readonly name: Option.Option<string>
  readonly token: Option.Option<Redacted.Redacted>
  readonly demo: boolean
  readonly openToken: boolean
  readonly profiles: ReadonlyArray<string>
  readonly skipDbBackup: boolean
  readonly shimBin?: Option.Option<string>
  readonly claudeBin?: Option.Option<string>
  readonly ghBin?: Option.Option<string>
  readonly codexBin?: Option.Option<string>
  readonly noAgents?: boolean
  readonly hub?: Option.Option<string>
  readonly hubToken?: Option.Option<Redacted.Redacted>
  readonly noDiscovery?: boolean
  readonly sourceDir?: Option.Option<string>
  readonly updateFrom?: Option.Option<string>
  readonly releaseUpdates?: Option.Option<string>
  readonly telemetryUrl?: Option.Option<string>
}

export const CuaReleaseConfig = Schema.Struct({ version: Schema.String, url: Schema.String, bytes: Schema.Int, sha256: Schema.String })
export type CuaReleaseConfig = typeof CuaReleaseConfig.Type

export const ChromeReleaseConfig = Schema.Struct({
  version: Schema.String,
  url: Schema.String,
  bytes: Schema.Int,
  sha256: Schema.String,
  program: Schema.String,
})
export type ChromeReleaseConfig = typeof ChromeReleaseConfig.Type

export interface ServerConfigShape {
  readonly host: string
  readonly port: number
  readonly dataDir: string
  readonly uiDir: string | null
  readonly skillsDir: string | null
  readonly name: string | null
  readonly token: Redacted.Redacted | null
  readonly demo: boolean
  readonly openToken: boolean
  readonly profiles: ReadonlyArray<{ readonly name: string; readonly dir: string }>
  readonly skipDbBackup: boolean
  readonly version: string
  readonly commit: string | null
  readonly home: string
  readonly shimBin: string | null
  readonly claudeBin: string
  readonly ghBin: string
  readonly path: string
  readonly cacheDir: string
  readonly sshConfig: string | null
  readonly codexBin: string
  readonly antigravityBin: string
  readonly noAgents: boolean
  readonly exe: string | null
  readonly agentEnv: Readonly<Record<string, string | undefined>>
  readonly tmpDir: string
  readonly taskTmpRoot: string | null
  readonly hubs: ReadonlyArray<string>
  readonly hubToken: Redacted.Redacted | null
  readonly noDiscovery: boolean
  readonly sshBin: string
  readonly sourceDir: string | null
  readonly updateFrom: string | null
  readonly releaseRepo: string | null
  readonly releaseApi: string
  readonly platform: string
  readonly nodeBin: string
  readonly desktopVersion: string | null
  readonly desktopShell: string | null
  readonly desktopInstall: string | null
  readonly bundledServer: string | null
  readonly release: boolean
  readonly supervisor: { readonly file: string; readonly pid: number } | null
  readonly args: ReadonlyArray<string>
  readonly huntawayEnv: ReadonlyArray<readonly [string, string]>
  readonly loginShell: string
  readonly user: string
  readonly cwd: string
  readonly configHome: string
  readonly runtimeDir: string | null
  readonly asanaUrl: string
  readonly cuaDriver: string | null
  readonly cuaRelease: CuaReleaseConfig | null
  readonly dockerBin: string
  readonly tailcatBin: string
  readonly securityBin: string
  readonly spacesImage: string
  readonly chromeBin: string | null
  readonly chromeRelease: ChromeReleaseConfig | null
  readonly chromeSandbox: boolean
  readonly desktopLocked: boolean | null
  readonly telemetryUrl: string | null
  readonly ownTelemetryEnv: boolean
  readonly claudeConfigDir: string | null
  readonly codexHome: string | null
  readonly lagLogMs: number
}

const ReleaseBuild = Schema.fromJsonString(Schema.Struct({ version: Schema.String, commit: Schema.optional(Schema.NullOr(Schema.String)) }))

export const releaseBuild = (exe: string | null) =>
  Effect.gen(function* () {
    if (exe === null) return null
    const fs = yield* FileSystem.FileSystem
    const text = yield* fs.readFileString(`${exe.slice(0, Math.max(0, exe.lastIndexOf("/")))}/build.json`).pipe(Effect.option)
    if (Option.isNone(text)) return null
    return yield* Schema.decodeEffect(ReleaseBuild)(text.value).pipe(
      Effect.mapError((e) => new StartupError({ reason: `can't read the build.json beside ${exe}: ${e.message}` })),
    )
  })

const nonBlank = (c: string | null) => (c !== null && c.trim() !== "" ? c.trim() : null)
export const pickCommit = (built: string | null, deployed: string | null, isRelease: boolean): string | null =>
  nonBlank(built) ?? (isRelease ? null : nonBlank(deployed))

const envText = (name: string) =>
  Config.String(name).pipe(
    Config.option,
    Config.map((v) => nonBlank(Option.getOrNull(v))),
  )
const envStr = (name: string, def = "") => Config.String(name).pipe(Config.withDefault(def))
const envOpt = (name: string) => Config.String(name).pipe(Config.option)

export const ownerRepo = (repo: string): string | null => {
  const trimmed = repo.trim()
  return /^[A-Za-z0-9_.-]+\/[A-Za-z0-9_.-]+$/.test(trimmed) ? trimmed : null
}

const thisCheckout = new URL("../../../..", import.meta.url)

/** Remove supervisor vars from env so children never see them; keep only when launcher is our parent. */
function takeSupervisor(): { readonly file: string; readonly pid: number } | null {
  const file = process.env["HUNTAWAY_RESTART_FILE"]
  const pid = Number(process.env["HUNTAWAY_SUPERVISOR_PID"])
  delete process.env["HUNTAWAY_RESTART_FILE"]
  delete process.env["HUNTAWAY_SUPERVISOR_PID"]
  return file !== undefined && file !== "" && pid > 1 && process.ppid === pid ? { file, pid } : null
}

const huntawayVariables = (): ReadonlyArray<readonly [string, string]> =>
  Object.entries(process.env)
    .flatMap(([name, value]): ReadonlyArray<readonly [string, string]> => (name.startsWith("HUNTAWAY_") && value !== undefined ? [[name, value]] : []))
    .toSorted(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))

const updateConfig = (args: ServeArgs, home: string, exe: string | null, expand: (path: string) => string) =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const supervisor = yield* Effect.sync(takeSupervisor)
    const build = yield* releaseBuild(exe)
    const isFile = (path: string) =>
      fs.stat(path).pipe(
        Effect.map((i) => i.type === "File"),
        Effect.orElseSucceed(() => false),
      )
    const given = args.sourceDir === undefined ? Option.none<string>() : Option.map(args.sourceDir, expand)
    const candidate = Option.isSome(given) ? given.value : build === null ? decodeURIComponent(thisCheckout.pathname).replace(/\/$/, "") : null
    const real = candidate === null ? null : yield* fs.realPath(candidate).pipe(Effect.orElseSucceed(() => null))
    const sourceDir = real !== null && (yield* isFile(`${real}/Cargo.toml`)) && (yield* isFile(`${real}/apps/web/package.json`)) ? real : null
    const repo = args.releaseUpdates === undefined ? null : Option.getOrNull(args.releaseUpdates)
    const releaseRepo = repo === null || repo.trim() === "" ? null : ownerRepo(repo)
    if (repo !== null && repo.trim() !== "" && releaseRepo === null) return yield* new StartupError({ reason: `--release-updates "${repo}" isn't OWNER/REPO` })
    const updateFrom = args.updateFrom === undefined ? null : Option.getOrNull(Option.map(args.updateFrom, (u) => u.trim().replace(/\/+$/, "")))
    const deployed = yield* envText("HUNTAWAY_COMMIT")
    const uid = typeof process.getuid === "function" ? process.getuid() : null
    const exeDir = exe !== null ? exe.slice(0, exe.lastIndexOf("/")) : null
    return {
      sourceDir,
      updateFrom: updateFrom === "" ? null : updateFrom,
      releaseRepo,
      releaseApi: ((yield* envText("HUNTAWAY_RELEASE_API")) ?? "https://api.github.com").replace(/\/+$/, ""),
      platform: `${process.platform === "darwin" ? "mac" : process.platform}-${process.arch}`,
      nodeBin: process.execPath,
      desktopVersion: yield* envText("HUNTAWAY_DESKTOP_VERSION"),
      desktopShell: yield* envText("HUNTAWAY_DESKTOP_SHELL"),
      desktopInstall: yield* envText("HUNTAWAY_DESKTOP_INSTALL"),
      bundledServer: yield* envText("HUNTAWAY_BUNDLED_SERVER"),
      release: build !== null,
      supervisor,
      args: process.argv.slice(2),
      huntawayEnv: yield* Effect.sync(huntawayVariables),
      loginShell: (yield* envText("SHELL")) ?? "/bin/sh",
      user: (yield* envText("USER")) ?? userInfo().username,
      cwd: process.cwd(),
      configHome: (yield* envText("XDG_CONFIG_HOME")) ?? `${home}/.config`,
      runtimeDir: (yield* envText("XDG_RUNTIME_DIR")) ?? (uid === null ? null : `/run/user/${uid}`),
      ...(build === null
        ? { commit: pickCommit(null, deployed, false) }
        : {
            version: build.version,
            commit: pickCommit(build.commit ?? null, deployed, true),
            ...(exeDir !== null && Option.isNone(args.uiDir) ? { uiDir: `${exeDir}/ui` } : {}),
            ...(exeDir !== null ? { skillsDir: `${exeDir}/skills` } : {}),
          }),
    } satisfies Partial<ServerConfigShape>
  })

export const VERSION = "0.1.0"
export const SPACES_IMAGE = "ghcr.io/trycua/linux:24.04"

export class ServerConfig extends Context.Service<ServerConfig, ServerConfigShape>()("huntaway-server/platform/ServerConfig") {
  static readonly layerFrom = (args: ServeArgs) =>
    Layer.effect(
      ServerConfig,
      Effect.gen(function* () {
        const home = yield* envStr("HOME", "/")
        const dataHome = yield* envStr("XDG_DATA_HOME", `${home}/.local/share`)
        const exe = Option.getOrNull(yield* envOpt("HUNTAWAY_EXE"))
        const tmpDir = yield* envStr("TMPDIR", "/tmp")
        const cacheHome = yield* envStr("XDG_CACHE_HOME")
        const cuaDriver = yield* envOpt("HUNTAWAY_CUA_DRIVER")
        const cuaRelease = yield* Config.schema(Schema.fromJsonString(CuaReleaseConfig), "HUNTAWAY_CUA_DRIVER_RELEASE").pipe(Config.option)
        const desktopLocked = yield* envOpt("HUNTAWAY_DESKTOP_LOCKED")
        const dockerBin = yield* envStr("HUNTAWAY_DOCKER")
        const spacesImage = yield* envStr("HUNTAWAY_SPACES_IMAGE")
        const tailcatBin = yield* envStr("HUNTAWAY_TAILCAT")
        const securityBin = yield* envStr("HUNTAWAY_SECURITY")
        const chromeBin = yield* envStr("HUNTAWAY_CHROME")
        const chromeRelease = yield* Config.schema(Schema.fromJsonString(ChromeReleaseConfig), "HUNTAWAY_CHROME_RELEASE").pipe(Config.option)
        const lagLogMs = yield* Config.Number("HUNTAWAY_LAG_LOG_MS").pipe(Config.withDefault(250))
        const expand = (path: string) => (path === "~" ? home : path.startsWith("~/") ? `${home}${path.slice(1)}` : path)
        const optBin = (opt: Option.Option<string> | undefined, def: string) => (opt === undefined ? def : Option.getOrElse(Option.map(opt, expand), () => def))
        const profiles = args.profiles.flatMap((pair) => {
          const at = pair.indexOf("=")
          return at > 0 ? [{ name: pair.slice(0, at), dir: expand(pair.slice(at + 1)) }] : []
        })
        return ServerConfig.of({
          host: args.host,
          port: args.port,
          dataDir: expand(Option.getOrElse(args.dataDir, () => `${dataHome}/huntaway-effect`)),
          uiDir: Option.getOrNull(Option.map(args.uiDir, expand)),
          skillsDir: null,
          name: Option.getOrNull(args.name),
          token: Option.getOrNull(args.token),
          demo: args.demo,
          openToken: args.openToken,
          profiles,
          skipDbBackup: args.skipDbBackup,
          version: VERSION,
          home,
          shimBin: args.shimBin === undefined ? null : Option.getOrNull(Option.map(args.shimBin, expand)),
          claudeBin: optBin(args.claudeBin, "claude"),
          ghBin: optBin(args.ghBin, "gh"),
          path: yield* envStr("PATH"),
          cacheDir: cacheHome.startsWith("/") ? cacheHome : `${home}/.cache`,
          sshConfig: null,
          antigravityBin: expand(yield* envStr("HUNTAWAY_ANTIGRAVITY_BIN", "agy")),
          codexBin: optBin(args.codexBin, "codex"),
          noAgents: args.noAgents ?? false,
          exe,
          agentEnv: AGENT_ENV,
          tmpDir: tmpDir.length > 1 && tmpDir.endsWith("/") ? tmpDir.slice(0, -1) : tmpDir,
          taskTmpRoot: null,
          asanaUrl: yield* envStr("HUNTAWAY_ASANA_URL", "https://app.asana.com/api/1.0"),
          cuaDriver: Option.getOrNull(
            Option.map(
              Option.filter(cuaDriver, (p) => p !== ""),
              expand,
            ),
          ),
          cuaRelease: Option.getOrNull(cuaRelease),
          desktopLocked: Option.getOrNull(
            Option.map(
              Option.filter(desktopLocked, (v) => v !== ""),
              (v) => v === "1",
            ),
          ),
          dockerBin: dockerBin === "" ? "docker" : expand(dockerBin),
          tailcatBin: tailcatBin === "" ? "tailcat" : expand(tailcatBin),
          securityBin: securityBin === "" ? "/usr/bin/security" : expand(securityBin),
          spacesImage: spacesImage === "" ? SPACES_IMAGE : spacesImage,
          chromeBin: chromeBin === "" ? null : expand(chromeBin),
          chromeRelease: Option.getOrNull(chromeRelease),
          chromeSandbox: (yield* envStr("HUNTAWAY_CHROME_SANDBOX", "1")) !== "0",
          hubs: Option.match(args.hub ?? Option.none(), {
            onNone: () => [],
            onSome: (list) =>
              list
                .split(",")
                .map((u) => u.trim().replace(/\/+$/, ""))
                .filter((u) => u !== ""),
          }),
          hubToken: Option.getOrNull(args.hubToken ?? Option.none()),
          noDiscovery: args.noDiscovery ?? false,
          sshBin: Option.getOrElse(yield* envOpt("HUNTAWAY_SSH_BIN"), () => "ssh"),
          ...(yield* updateConfig(args, home, exe, expand)),
          telemetryUrl: args.telemetryUrl === undefined ? null : Option.getOrNull(args.telemetryUrl),
          ownTelemetryEnv: Object.entries(process.env).some(
            ([k, v]) => (k === "CLAUDE_CODE_ENABLE_TELEMETRY" || k.startsWith("OTEL_")) && v !== undefined && v !== "",
          ),
          claudeConfigDir: Option.getOrNull(Option.map(yield* envOpt("CLAUDE_CONFIG_DIR"), expand)),
          codexHome: Option.getOrNull(Option.map(yield* envOpt("CODEX_HOME"), expand)),
          lagLogMs: Number.isFinite(lagLogMs) && lagLogMs >= 0 ? lagLogMs : 250,
        })
      }),
    )

  static readonly layerTest = (config: Partial<ServerConfigShape> & { readonly dataDir: string }) => {
    const d = config.dataDir
    return Layer.succeed(
      ServerConfig,
      ServerConfig.of({
        host: "127.0.0.1",
        port: 0,
        uiDir: null,
        skillsDir: `${d}/no-builtin-skills`,
        name: "test",
        token: Redacted.make("test-token"),
        demo: false,
        openToken: false,
        profiles: [],
        skipDbBackup: false,
        version: VERSION,
        commit: null,
        home: d,
        shimBin: "/nonexistent/ia-shim",
        claudeBin: `${d}/no-claude-in-tests`,
        ghBin: `${d}/no-gh-in-tests`,
        path: process.env["PATH"] ?? "",
        cacheDir: `${d}/cache`,
        sshConfig: "/dev/null",
        codexBin: `${d}/no-codex-in-tests`,
        antigravityBin: `${d}/no-antigravity-in-tests`,
        noAgents: false,
        exe: null,
        agentEnv: AGENT_ENV,
        tmpDir: d,
        taskTmpRoot: `${d}/task-tmp`,
        asanaUrl: "http://127.0.0.1:9/no-asana-in-tests",
        cuaDriver: `${d}/no-cua-driver-in-tests`,
        cuaRelease: { version: "0.0.0-none", url: "http://127.0.0.1:1/no-downloads-in-tests", bytes: 1, sha256: "0".repeat(64) },
        desktopLocked: false,
        dockerBin: `${d}/no-docker-in-tests`,
        tailcatBin: `${d}/no-tailcat-in-tests`,
        securityBin: `${d}/no-security-in-tests`,
        spacesImage: SPACES_IMAGE,
        chromeBin: `${d}/no-chrome-in-tests`,
        chromeRelease: null,
        chromeSandbox: false,
        hubs: [],
        hubToken: null,
        noDiscovery: true,
        sshBin: "ssh",
        sourceDir: null,
        updateFrom: null,
        releaseRepo: null,
        releaseApi: "http://127.0.0.1:1",
        platform: "linux-x64",
        nodeBin: process.execPath,
        desktopVersion: null,
        desktopShell: null,
        desktopInstall: null,
        bundledServer: null,
        release: false,
        supervisor: null,
        args: ["serve"],
        huntawayEnv: [],
        loginShell: "/bin/sh",
        user: "test",
        cwd: d,
        configHome: `${d}/config`,
        runtimeDir: null,
        telemetryUrl: null,
        ownTelemetryEnv: false,
        claudeConfigDir: null,
        codexHome: null,
        lagLogMs: 250,
        ...config,
      }),
    )
  }
}
