import { Context, Effect, FileSystem, Layer, Option, Schema } from "effect"
import type { PlatformError } from "effect"
import type { RunId } from "@huntaway/contracts"
import type { LaunchSpec, McpRunSettings } from "../agents/AgentDriver.ts"
import { specFromJson as acpSpecFromJson } from "../agents/acp/spec.ts"
import { specFromJson } from "../agents/codex/spec.ts"
import { DataDir } from "../platform/DataDir.ts"
import { Proc } from "../platform/Proc.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"

export const RUN_FORMAT = 6
export const OLDEST_RUN_FORMAT = 5
export const OUTPUT_CHUNK = 1 << 20
export const ERROR_TAIL = 4000

export const RunHeader = Schema.Struct({
  boot: Schema.optional(Schema.NullOr(Schema.String)),
  format: Schema.optional(Schema.Unknown),
  version: Schema.optional(Schema.String),
})
export type RunHeader = typeof RunHeader.Type

export const headerFormat = (header: RunHeader | null): number => {
  const format = header?.format
  return typeof format === "number" && Number.isInteger(format) && format >= 0 ? format : 1
}

export const formatSupport = (header: RunHeader | null): "supported" | "newer" | "older" => {
  const format = headerFormat(header)
  return format > RUN_FORMAT ? "newer" : format < OLDEST_RUN_FORMAT ? "older" : "supported"
}

export const RunExit = Schema.Struct({ code: Schema.NullOr(Schema.Int), signal: Schema.NullOr(Schema.Int), error: Schema.optional(Schema.String) })
export type RunExit = typeof RunExit.Type

const ExitFile = Schema.fromJsonString(
  Schema.Struct({ code: Schema.optional(Schema.Unknown), signal: Schema.optional(Schema.Unknown), error: Schema.optional(Schema.Unknown) }),
)

export const RunSpec = Schema.Struct({ args: Schema.Array(Schema.String), config_dir: Schema.NullOr(Schema.String), cwd: Schema.String })
export type RunSpec = typeof RunSpec.Type

const McpRunFile = Schema.Struct({
  cwd: Schema.optional(Schema.Unknown),
  github_account: Schema.optional(Schema.Unknown),
  review: Schema.optional(Schema.Unknown),
  in_process: Schema.optional(Schema.Unknown),
  desktop: Schema.optional(Schema.Unknown),
  spaces: Schema.optional(Schema.Unknown),
  browser: Schema.optional(Schema.Unknown),
  learning: Schema.optional(Schema.Unknown),
  assistant: Schema.optional(Schema.Unknown),
  settings: Schema.optional(Schema.Unknown),
})

const McpRunStrict = Schema.Struct({
  cwd: Schema.String,
  github_account: Schema.NullOr(Schema.String),
  review: Schema.Boolean,
  in_process: Schema.Boolean,
  desktop: Schema.Boolean,
  spaces: Schema.optional(Schema.Boolean),
  browser: Schema.optional(Schema.Boolean),
  learning: Schema.optional(Schema.Boolean),
  assistant: Schema.optional(Schema.Boolean),
  settings: Schema.optional(Schema.Boolean),
})

export type RunMarker = "reap" | "orphan"
export type RunFile = "background" | "background-waited" | "background-killed" | "background-ended" | "background-calls" | "background-detached"

export interface OutputChunk {
  readonly lines: ReadonlyArray<string>
  readonly ends: ReadonlyArray<number>
  readonly end: number
  readonly exit: RunExit | null
  readonly drained: boolean
}

export class RunFileError extends Schema.TaggedError<RunFileError, { readonly brand: unique symbol }>()("RunFileError", {
  run: Schema.String,
  file: Schema.String,
  reason: Schema.String,
}) {}

const textDecoder = new TextDecoder()

const splitLines = (bytes: Uint8Array, offset: number): { readonly lines: ReadonlyArray<string>; readonly ends: ReadonlyArray<number> } => {
  const lines: Array<string> = []
  const ends: Array<number> = []
  let start = 0
  while (start < bytes.length) {
    const newline = bytes.indexOf(0x0a, start)
    const stop = newline < 0 ? bytes.length : newline
    const line = textDecoder.decode(bytes.subarray(start, stop))
    lines.push(line.endsWith("\r") ? line.slice(0, -1) : line)
    start = newline < 0 ? bytes.length : newline + 1
    ends.push(offset + start)
  }
  return { lines, ends }
}

export const sortKeys = (value: unknown): unknown => {
  if (Array.isArray(value)) return value.map(sortKeys)
  if (value !== null && typeof value === "object") {
    return Object.fromEntries(
      Object.entries(value)
        .toSorted(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
        .map(([key, inner]) => [key, sortKeys(inner)]),
    )
  }
  return value
}

const failed = (run: RunId, name: string) => (e: PlatformError.PlatformError | Schema.SchemaError) => new RunFileError({ run, file: name, reason: e.message })
const integer = (value: unknown) => (typeof value === "number" && Number.isInteger(value) ? value : null)
const encodeJson = <S extends Schema.Codec<unknown, unknown>>(schema: S, pretty = false) =>
  Schema.encodeEffect(Schema.fromJsonString(Schema.toType(schema), pretty ? { space: 2 } : {}))
const decodeJson = <S extends Schema.Codec<unknown, unknown>>(schema: S) => Schema.decodeUnknownEffect(Schema.fromJsonString(schema))

const parsePid = (text: string): number | null => {
  const trimmed = text.trim()
  if (!/^[+-]?\d+$/.test(trimmed)) return null
  const n = Number(trimmed)
  return n >= -2147483648 && n <= 2147483647 ? n : null
}

export class RunDir extends Context.Service<RunDir>()("huntaway-server/runs/RunDir", {
  make: Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem
    const dataDir = yield* DataDir
    const config = yield* ServerConfig
    const proc = yield* Proc

    const linuxBoot = yield* fs.readFileString("/proc/sys/kernel/random/boot_id").pipe(Effect.option)
    const boot = Option.isSome(linuxBoot)
      ? linuxBoot.value.trim() || null
      : yield* proc.run("sysctl", ["-n", "kern.bootsessionuuid"], { timeout: "5 seconds" }).pipe(
          Effect.map((r) => (r.code === 0 ? r.stdout.trim() || null : null)),
          Effect.orElseSucceed(() => null),
        )

    const path = (run: RunId) => dataDir.runDir(run)
    const file = (run: RunId, name: string) => `${dataDir.runDir(run)}/${name}`
    const has = (run: RunId, name: string) => fs.exists(file(run, name)).pipe(Effect.orElseSucceed(() => false))
    const rmFile = (run: RunId, name: string) => fs.remove(file(run, name), { force: true }).pipe(Effect.mapError(failed(run, name)))
    const write = (run: RunId, name: string, text: string) => fs.writeFileString(file(run, name), text).pipe(Effect.mapError(failed(run, name)))
    const readText = (run: RunId, name: string) => fs.readFileString(file(run, name)).pipe(Effect.option)
    const readJson = <S extends Schema.Codec<unknown, unknown>>(run: RunId, name: string, schema: S) =>
      readText(run, name).pipe(
        Effect.flatMap(Option.match({ onNone: () => Effect.succeed(null), onSome: (text) => decodeJson(schema)(text).pipe(Effect.orElseSucceed(() => null)) })),
      )
    const writeJson = <S extends Schema.Codec<unknown, unknown>>(run: RunId, name: string, schema: S, value: S["Type"], pretty = false) =>
      encodeJson(
        schema,
        pretty,
      )(value).pipe(
        Effect.mapError(failed(run, name)),
        Effect.flatMap((text) => write(run, name, text)),
      )

    const make = (run: RunId) => fs.makeDirectory(path(run), { recursive: true }).pipe(Effect.mapError(failed(run, ".")))
    const header = (run: RunId) => readJson(run, "run.json", RunHeader)
    const writeHeader = (run: RunId) => writeJson(run, "run.json", RunHeader, { boot, format: RUN_FORMAT, version: config.version })

    const exit = (run: RunId) =>
      Effect.gen(function* () {
        if (!(yield* has(run, "exit"))) return null
        const text = yield* readText(run, "exit")
        const parsed = Option.isSome(text) ? yield* Schema.decodeEffect(ExitFile)(text.value).pipe(Effect.option) : Option.none()
        if (Option.isNone(parsed)) return { code: null, signal: null } satisfies RunExit
        const { code, signal, error } = parsed.value
        return { code: integer(code), signal: integer(signal), ...(typeof error === "string" ? { error } : {}) } satisfies RunExit
      })

    const acceptsInput = (run: RunId) =>
      Effect.gen(function* () {
        return (yield* has(run, "input.jsonl")) && !(yield* has(run, "input.closed")) && !(yield* has(run, "exit"))
      })

    const readFrom = (run: RunId, name: string, offset: number, max: number) =>
      Effect.gen(function* () {
        const handle = yield* fs.open(file(run, name), { flag: "r" })
        const size = Number(yield* handle.stat.pipe(Effect.map((info) => info.size)))
        const n = Math.max(0, Math.min(max, size - offset))
        if (n === 0) return { bytes: new Uint8Array(0), size }
        const bytes = new Uint8Array(n)
        let got = 0
        while (got < n) {
          const read = yield* handle.read(bytes.subarray(got), { position: BigInt(offset + got) })
          if (read === 0) break
          got += read
        }
        return { bytes: bytes.subarray(0, got), size }
      }).pipe(
        Effect.scoped,
        Effect.orElseSucceed(() => ({ bytes: new Uint8Array(0), size: 0 })),
      )

    const pid = (run: RunId, name: string) => readText(run, name).pipe(Effect.map(Option.match({ onNone: () => null, onSome: parsePid })))
    const writeMcpConfig = (run: RunId, servers: Readonly<Record<string, unknown>>) =>
      writeJson(run, "mcp.json", Schema.Unknown, sortKeys({ mcpServers: servers }), true)
    const writeMcpRun = (run: RunId, settings: McpRunSettings) => writeJson(run, "mcp-run.json", McpRunStrict, settings)
    const setAwaited = (run: RunId, id: string | null) => (id === null ? rmFile(run, "awaited") : write(run, "awaited", id))

    return {
      root: dataDir.runs,
      path,
      boot,
      list: fs.readDirectory(dataDir.runs).pipe(Effect.orElseSucceed((): ReadonlyArray<string> => [])),
      exists: (run: RunId) => fs.exists(path(run)).pipe(Effect.orElseSucceed(() => false)),
      started: (run: RunId) => Effect.map(Effect.all([has(run, "out.jsonl"), has(run, "exit")], { concurrency: 1 }), ([out, ended]) => out || ended),
      remove: (run: RunId) => fs.remove(path(run), { recursive: true, force: true }).pipe(Effect.mapError(failed(run, "."))),
      make,
      writeHeader,
      header,
      rebooted: (run: RunId) => header(run).pipe(Effect.map((h) => typeof h?.boot === "string" && boot !== null && h.boot !== boot)),
      prepare: (run: RunId, spec: LaunchSpec) =>
        Effect.gen(function* () {
          yield* make(run)
          yield* writeHeader(run)
          yield* write(run, "prompt", spec.prompt)
          if (spec.input) yield* write(run, "input.jsonl", "")
          if (spec.promptId !== null) yield* setAwaited(run, spec.promptId)
          if (spec.mcpRun !== null) yield* writeMcpRun(run, spec.mcpRun)
          if (spec.mcpServers !== null) yield* writeMcpConfig(run, spec.mcpServers)
          if (spec.systemPrompt !== null) yield* write(run, "system-prompt.md", spec.systemPrompt)
          if (spec.codex !== undefined && spec.codex !== null) yield* writeJson(run, "codex.json", Schema.Unknown, spec.codex, true)
          if (spec.acp !== undefined && spec.acp !== null) yield* writeJson(run, "acp.json", Schema.Unknown, spec.acp, true)
          yield* writeJson(run, "spec.json", RunSpec, { args: [...spec.args], config_dir: spec.configDir, cwd: spec.cwd }, true)
        }),
      writePrompt: (run: RunId, prompt: string) => write(run, "prompt", prompt),
      createInput: (run: RunId) => write(run, "input.jsonl", ""),
      appendInput: (run: RunId, line: string) =>
        Effect.gen(function* () {
          if (!(yield* acceptsInput(run))) return false
          yield* fs.writeFileString(file(run, "input.jsonl"), `${line.trimEnd()}\n`, { flag: "a" }).pipe(Effect.mapError(failed(run, "input.jsonl")))
          return true
        }),
      closeInput: (run: RunId) =>
        Effect.gen(function* () {
          if ((yield* has(run, "input.jsonl")) && !(yield* has(run, "input.closed"))) yield* write(run, "input.closed", "")
        }),
      inputClosed: (run: RunId) => has(run, "input.closed"),
      acceptsInput,
      input: (run: RunId) => readText(run, "input.jsonl").pipe(Effect.map(Option.getOrElse(() => ""))),
      readOutput: (run: RunId, offset: number, max = OUTPUT_CHUNK) =>
        Effect.gen(function* () {
          const exited = yield* exit(run)
          let want = max
          while (true) {
            const { bytes, size } = yield* readFrom(run, "out.jsonl", offset, want)
            const newline = bytes.lastIndexOf(0x0a)
            if (newline < 0 && bytes.length === want) {
              want *= 2
              continue
            }
            const take = newline >= 0 ? newline + 1 : exited !== null ? bytes.length : 0
            return {
              ...splitLines(bytes.subarray(0, take), offset),
              end: offset + take,
              exit: exited,
              drained: exited !== null && offset + take >= size,
            } satisfies OutputChunk
          }
        }),
      errorTail: (run: RunId) =>
        Effect.gen(function* () {
          const info = yield* fs.stat(file(run, "err.log")).pipe(Effect.option)
          const size = Option.isSome(info) ? Number(info.value.size) : 0
          return textDecoder.decode((yield* readFrom(run, "err.log", Math.max(0, size - ERROR_TAIL), ERROR_TAIL)).bytes)
        }),
      pids: (run: RunId) => Effect.map(Effect.all([pid(run, "shim.pid"), pid(run, "pid")], { concurrency: 1 }), ([shim, agent]) => ({ shim, agent })),
      exit,
      writeExit: (run: RunId, value: RunExit) => writeJson(run, "exit", RunExit, value),
      writeSpec: (run: RunId, value: RunSpec) => writeJson(run, "spec.json", RunSpec, value, true),
      spec: (run: RunId) => readJson(run, "spec.json", RunSpec),
      mcpConfigPath: (run: RunId) => file(run, "mcp.json"),
      writeMcpConfig,
      writeMcpRun,
      mcpRun: (run: RunId) =>
        readJson(run, "mcp-run.json", McpRunFile).pipe(
          Effect.map((v): McpRunSettings | null =>
            v === null
              ? null
              : {
                  cwd: typeof v.cwd === "string" ? v.cwd : "",
                  github_account: typeof v.github_account === "string" ? v.github_account : null,
                  review: v.review === true,
                  in_process: v.in_process === true,
                  desktop: v.desktop === true,
                  ...(v.spaces === true ? { spaces: true } : {}),
                  ...(v.browser === true ? { browser: true } : {}),
                  ...(v.learning === true ? { learning: true } : {}),
                  ...(v.assistant === true ? { assistant: true } : {}),
                  ...(v.settings === true ? { settings: true } : {}),
                },
          ),
        ),
      systemPromptPath: (run: RunId) => file(run, "system-prompt.md"),
      writeSystemPrompt: (run: RunId, text: string) => write(run, "system-prompt.md", text),
      awaited: (run: RunId) => readText(run, "awaited").pipe(Effect.map(Option.match({ onNone: () => null, onSome: (text) => text.trim() || null }))),
      setAwaited,
      marker: (run: RunId, name: RunMarker) => has(run, name),
      setMarker: (run: RunId, name: RunMarker, on: boolean) => (on ? write(run, name, "") : rmFile(run, name)),
      readFile: (run: RunId, name: RunFile) => readText(run, name).pipe(Effect.map(Option.getOrNull)),
      writeFile: (run: RunId, name: RunFile, text: string | null) =>
        text === null
          ? rmFile(run, name)
          : write(run, `.${name}.tmp`, text).pipe(
              Effect.andThen(fs.rename(file(run, `.${name}.tmp`), file(run, name)).pipe(Effect.mapError(failed(run, name)))),
            ),
      codexSpec: (run: RunId) => readJson(run, "codex.json", Schema.Unknown).pipe(Effect.map((v) => (v === null ? null : specFromJson(v)))),
      isCodex: (run: RunId) => has(run, "codex.json"),
      acpSpec: (run: RunId) => readJson(run, "acp.json", Schema.Unknown).pipe(Effect.map((v) => (v === null ? null : acpSpecFromJson(v)))),
      isAcp: (run: RunId) => has(run, "acp.json"),
      backgroundWaited: (run: RunId) =>
        readJson(run, "background-waited", Schema.Array(Schema.Unknown)).pipe(
          Effect.map((ids) => (ids ?? []).filter((id): id is string => typeof id === "string")),
        ),
      setBackgroundWaited: (run: RunId, ids: ReadonlyArray<string>) =>
        ids.length > 0 ? writeJson(run, "background-waited", Schema.Array(Schema.String), ids) : rmFile(run, "background-waited"),
    }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}
