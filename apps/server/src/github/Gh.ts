import { Clock, Context, Duration, Effect, FileSystem, Layer, Option, Ref, Result, Schema, Stream } from "effect"
import type { PlatformError, Scope } from "effect"
import { SecureRandom } from "effect/crypto"
import { ChildProcess, ChildProcessSpawner } from "effect/process"
import {
  ACCOUNT_ENV,
  accountEnv,
  accountName,
  asciiLower,
  checkGitUrls,
  checkTargets,
  dashC,
  extraHeaderResets,
  GH_BIN_ENV,
  GH_CONFIG_ROOT_ENV,
  GH_FIXED_ENV,
  GIT_TOKEN_ENV,
  gitCredentialConfig,
  HELP_ENV,
  helpCommand,
  hostsYml,
  noRepoCommands,
  notSignedIn,
  parseAccount,
  parseHelp,
  repoCommands,
  repoCommandsRefusal,
  shimScript,
  STALE_CONFIG_MS,
  tokenArgs,
  urlHost,
  withGitConfig,
  withoutTokens,
} from "@huntaway/shared"
import type { CommandHelp, GhAccount } from "@huntaway/shared"
import { Git } from "../git/Git.ts"
import { expandHome } from "../git/paths.ts"
import { toJson } from "../platform/columns.ts"
import { DataDir } from "../platform/DataDir.ts"
import { decodeJson } from "../platform/json.ts"
import { ServerConfig } from "../platform/ServerConfig.ts"
import { clip, command, exitStatus, merges, prFromUrl, trimmedArg } from "./gh/commands.ts"
import type { Command, ToolArgs } from "./gh/commands.ts"

export class GhRefused extends Schema.TaggedError<GhRefused, { readonly brand: unique symbol }>()("GhRefused", { message: Schema.String }) {}

export interface GhRun {
  readonly cwd: string | null
  readonly account: GhAccount | null
  readonly mergeGate: Effect.Effect<string | null>
}

export interface GhOutput {
  readonly text: string
  readonly failed: boolean
}

export interface GhCallOptions {
  readonly cwd?: string | undefined
  readonly account: string | null
  readonly repo?: string | null | undefined
  readonly timeout?: Duration.Input | undefined
  readonly plain?: boolean | undefined
  readonly env?: Readonly<Record<string, string>> | undefined
}

export interface GhResult {
  readonly code: number | null
  readonly stdout: string
  readonly stderr: string
}

export const MergePoll = Context.Reference<{ readonly every: Duration.Input; readonly for: Duration.Input }>("huntaway-server/github/Gh/MergePoll", {
  defaultValue: () => ({ every: "2 seconds", for: "10 minutes" }),
})

export const TIMEOUT = "600 seconds"
const MAX_BYTES = 16 * 1024 * 1024

interface Ran {
  readonly code: number | null
  readonly signal: string | null
  readonly stdout: string
  readonly stderr: string
}

const decoder = new TextDecoder()

const collect = (stream: Stream.Stream<Uint8Array, PlatformError.PlatformError>) =>
  stream.pipe(
    Stream.runFold(
      () => ({ chunks: [] as Array<Uint8Array>, size: 0 }),
      (acc, chunk) => {
        if (acc.size < MAX_BYTES) acc.chunks.push(chunk)
        return { chunks: acc.chunks, size: acc.size + chunk.length }
      },
    ),
    Effect.map(({ chunks }) => {
      const out = new Uint8Array(chunks.reduce((n, c) => n + c.length, 0))
      let at = 0
      for (const c of chunks) {
        out.set(c, at)
        at += c.length
      }
      return decoder.decode(out)
    }),
  )

const StackedPr = Schema.Struct({ stack: Schema.optional(Schema.NullOr(Schema.Struct({ number: Schema.Finite }))) })
const Stack = Schema.Struct({
  pull_requests: Schema.optional(Schema.Array(Schema.Struct({ number: Schema.optional(Schema.Unknown), merged_at: Schema.optional(Schema.Unknown) }))),
})
const MergeAsync = Schema.Struct({
  status: Schema.optional(Schema.Unknown),
  details: Schema.optional(Schema.Struct({ uuid: Schema.optional(Schema.Unknown), message: Schema.optional(Schema.Unknown) })),
})

const refused = (message: string) => new GhRefused({ message })
const done = (text: string, failed: boolean): GhOutput => ({ text, failed })
const read = (v: unknown) => Option.getOrUndefined(Schema.decodeUnknownOption(MergeAsync)(v))

const accountOf = (name: string) => {
  const a = parseAccount(name)
  return a === null ? Effect.fail(refused(`the GitHub account ${name} isn't one gh can use`)) : Effect.succeed(a)
}

export class Gh extends Context.Service<Gh>()("huntaway-server/github/Gh", {
  make: Effect.gen(function* () {
    const config = yield* ServerConfig
    const dataDir = yield* DataDir
    const git = yield* Git
    const fs = yield* FileSystem.FileSystem
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner
    const random = yield* SecureRandom.SecureRandom
    const help = yield* Ref.make<ReadonlyMap<string, CommandHelp | null>>(new Map())
    const linux = process.platform === "linux"
    const configRoot = `${config.cacheDir}/huntaway/gh-account`
    const shimDir = `${dataDir.root}/gh-shim`

    const execute = (
      program: string,
      args: ReadonlyArray<string>,
      options: { readonly cwd?: string | null | undefined; readonly env: Readonly<Record<string, string | undefined>>; readonly timeout: Duration.Input },
    ) => {
      const once: Effect.Effect<Ran, PlatformError.PlatformError, Scope.Scope> = Effect.gen(function* () {
        const handle = yield* spawner.spawn(
          ChildProcess.make(program, args, {
            ...(options.cwd === null || options.cwd === undefined ? {} : { cwd: options.cwd }),
            env: options.env,
            extendEnv: true,
            stdin: "ignore",
          }),
        )
        const [stdout, stderr, exit] = yield* Effect.all([collect(handle.stdout), collect(handle.stderr), Effect.result(handle.exitCode)], { concurrency: 3 })
        if (Result.isSuccess(exit)) return { code: Number(exit.success), signal: null, stdout, stderr }
        const signal = /signal: '(\w+)'/.exec(exit.failure.message)?.[1] ?? null
        if (signal === null) return yield* exit.failure
        return { code: null, signal, stdout, stderr }
      })
      return once.pipe(
        Effect.scoped,
        Effect.map((ran): Ran | "timeout" => ran),
        Effect.timeoutOrElse({ duration: options.timeout, orElse: () => Effect.succeed("timeout" as const) }),
      )
    }

    const envWith = (extra: Readonly<Record<string, string | undefined>>) => ({ ...config.agentEnv, ...extra })

    const token = Effect.fn("Gh.token")(function* (a: GhAccount): Effect.fn.Return<string, GhRefused> {
      const name = accountName(a)
      const out = yield* execute(config.ghBin, tokenArgs(a), { env: envWith(withoutTokens), timeout: "30 seconds" }).pipe(
        Effect.mapError((e) => refused(`couldn't get a token for the GitHub account ${name}: couldn't run gh (${e.message})`)),
      )
      if (out === "timeout") return yield* refused(`couldn't get a token for the GitHub account ${name}: gh auth token timed out`)
      const tok = out.stdout.trim()
      if (out.code !== 0 || tok === "") return yield* refused(notSignedIn(a, out.stderr))
      return tok
    })

    const sweptRoot = Effect.gen(function* () {
      yield* fs.makeDirectory(configRoot, { recursive: true }).pipe(Effect.mapError((e) => refused(`couldn't create ${configRoot}: ${e.message}`)))
      const stale = (yield* Clock.currentTimeMillis) - STALE_CONFIG_MS
      const entries = yield* fs.readDirectory(configRoot).pipe(Effect.orElseSucceed((): ReadonlyArray<string> => []))
      yield* Effect.forEach(
        entries,
        (entry) =>
          fs.stat(`${configRoot}/${entry}`).pipe(
            Effect.flatMap((info) =>
              Option.isSome(info.mtime) && info.mtime.value.getTime() < stale ? fs.remove(`${configRoot}/${entry}`, { recursive: true }) : Effect.void,
            ),
            Effect.ignore,
          ),
        { concurrency: 1, discard: true },
      )
    })

    const accountConfig = Effect.fnUntraced(function* (a: GhAccount, tok: string) {
      yield* sweptRoot
      const dir = `${configRoot}/${yield* random.uuidV4().pipe(Effect.orDie)}`
      yield* Effect.acquireRelease(fs.makeDirectory(dir, { mode: 0o700 }).pipe(Effect.mapError((e) => refused(`couldn't create ${dir}: ${e.message}`))), () =>
        fs.remove(dir, { recursive: true }).pipe(Effect.ignore),
      )
      yield* fs
        .writeFileString(`${dir}/hosts.yml`, hostsYml(a, tok), { flag: "wx", mode: 0o600 })
        .pipe(Effect.mapError((e) => refused(`couldn't write ${dir}/hosts.yml: ${e.message}`)))
      return accountEnv(a, dir, linux)
    })

    const helpFor = Effect.fnUntraced(function* (args: ReadonlyArray<string>) {
      const c = helpCommand(args)
      if (c === null) return null
      const known = (yield* Ref.get(help)).get(c.key)
      if (known !== undefined) return known
      const out = yield* execute(config.ghBin, c.argv, { env: envWith(HELP_ENV), timeout: "30 seconds" }).pipe(Effect.orElseSucceed(() => "timeout" as const))
      const parsed = out !== "timeout" && out.code === 0 ? parseHelp(out.stdout) : null
      yield* Ref.update(help, (all) => new Map([...all, [c.key, parsed]]))
      return parsed
    })

    const isDir = (path: string) =>
      fs.stat(path).pipe(
        Effect.map((info) => info.type === "Directory"),
        Effect.orElseSucceed(() => false),
      )

    const pushUrls = Effect.fnUntraced(function* (dir: string, remote: string) {
      const out = yield* git.run(dir, ["remote", "get-url", "--push", "--all", "--", remote]).pipe(Effect.orElseSucceed(() => null))
      if (out === null || !out.ok) return null
      const urls = out.stdout
        .split("\n")
        .map((l) => l.trim())
        .filter((l) => l !== "")
      return urls.length > 0 ? urls : null
    })

    const headerResets = (dir: string) =>
      git.run(dir, ["config", "--get-regexp", "^http\\..*extraheader$"]).pipe(
        Effect.map((o) => extraHeaderResets(o.stdout)),
        Effect.orElseSucceed(() => extraHeaderResets("")),
      )

    const workDir = (a: ToolArgs, r: GhRun): string | null => {
      const given = a["dir"]
      const d = typeof given === "string" && given.trim() !== "" ? given : r.cwd
      return d === null ? null : expandHome(d, config.home)
    }

    const exec = (c: Command, a: ToolArgs, r: GhRun) =>
      Effect.scoped(
        Effect.gen(function* () {
          const program = c.program === "gh" ? config.ghBin : "git"
          const d = workDir(a, r)
          let env: Record<string, string | undefined> = envWith({})
          const pre: Array<string> = []
          const account = r.account
          if (account !== null) {
            if (c.program === "git") {
              const u = c.args.indexOf("-u")
              const remote = u >= 0 && c.args[u + 1] !== undefined ? (c.args[u + 1] ?? "origin") : "origin"
              const urls = yield* pushUrls(d ?? ".", remote)
              if (urls === null) {
                return yield* refused(
                  `there's no remote named ${remote}: with a GitHub account set, git_push takes a remote's name (add one with git remote add)`,
                )
              }
              const elsewhere = checkGitUrls(account, urls)
              if (elsewhere !== null) return yield* refused(elsewhere)
              pre.push(...dashC([...(yield* headerResets(d ?? ".")), ...gitCredentialConfig(account)]))
              if (urls.some((url) => /^https:\/\//i.test(url))) env[GIT_TOKEN_ENV] = yield* token(account)
            } else {
              const elsewhere = checkTargets(account, c.args, c.repo, yield* helpFor(c.args))
              if (elsewhere !== null) return yield* refused(elsewhere)
              env = { ...env, ...(yield* accountConfig(account, yield* token(account))) }
            }
          }
          env = noRepoCommands({ ...env, ...GH_FIXED_ENV })
          env["GH_REPO"] = c.repo ?? undefined
          if (d !== null && !(yield* isDir(d))) return yield* refused(`${d} is not a directory`)
          if (d !== null) {
            const list = yield* git.run(d, ["config", "--show-scope", "--list"]).pipe(
              Effect.map((o) => o.stdout),
              Effect.orElseSucceed(() => ""),
            )
            const why = repoCommandsRefusal(repoCommands(list))
            if (why !== null) return yield* refused(why)
          }
          const out = yield* execute(program, [...pre, ...c.args], { cwd: d, env, timeout: TIMEOUT }).pipe(
            Effect.mapError((e) => refused(`couldn't run ${c.program}: ${e.message}`)),
          )
          if (out === "timeout") return yield* refused(`${c.program} timed out after ${Duration.toSeconds(Duration.fromInputUnsafe(TIMEOUT))} seconds`)
          const failed = out.code === null || !c.okCodes.includes(out.code)
          let text = out.stdout.trimEnd()
          if (out.stderr.trim() !== "") text = text === "" ? out.stderr.trimEnd() : `${text}\n\n${out.stderr.trimEnd()}`
          if (failed) text += `\n\n(${c.program} exited with ${exitStatus(out.code, out.signal)})`
          else if (text === "") text = "Done."
          return { text: clip(text.trimStart()), failed } satisfies GhOutput
        }),
      )

    const resolvePr = Effect.fnUntraced(function* (a: ToolArgs, r: GhRun) {
      const args = ["pr", "view"]
      const pr = typeof a["pr"] === "string" ? a["pr"].trim() : ""
      if (pr !== "") {
        if (pr.startsWith("-")) return yield* refused(`bad pr: ${pr}`)
        args.push(pr)
      }
      args.push("--json=url", "--jq=.url")
      const out = yield* exec({ program: "gh", args, okCodes: [0], repo: trimmedArg(a, "repo") }, a, r)
      if (out.failed) return yield* refused(`couldn't find the pull request: ${out.text}`)
      const found = prFromUrl(out.text)
      if (found === null) return yield* refused(`unexpected pull request URL ${out.text}`)
      return { ...a, pr: found[0], repo: found[1] } satisfies ToolArgs
    })

    const mergeStacked = Effect.fnUntraced(function* (a: ToolArgs, r: GhRun) {
      const repo = typeof a["repo"] === "string" ? a["repo"] : ""
      const number = typeof a["pr"] === "string" ? a["pr"] : ""
      const parts = repo.split("/")
      const host = parts.length === 3 ? (parts[0] ?? null) : null
      const path = `repos/${parts.slice(-2).join("/")}`
      const api = (args: ReadonlyArray<string>) =>
        Effect.map(
          exec({ program: "gh", args: ["api", ...(host === null ? [] : ["--hostname", host]), ...args], okCodes: [0], repo: null }, a, r),
          (out): Result.Result<unknown, string> => {
            if (out.failed) return Result.fail(out.text)
            if (out.text.trim() === "" || out.text === "Done.") return Result.succeed(null)
            return Option.match(decodeJson(out.text), {
              onNone: () => Result.fail(`unexpected answer from GitHub: ${out.text}`),
              onSome: Result.succeed,
            })
          },
        )
      const pr = yield* api([`${path}/pulls/${number}`])
      const stack = Result.isFailure(pr) ? null : (Option.getOrUndefined(Schema.decodeUnknownOption(StackedPr)(pr.success))?.stack ?? null)
      if (stack === null) return null
      if (a["auto"] === true) {
        return done(`#${number} is in a stack on GitHub (#${stack.number}), and GitHub doesn't auto-merge those yet: merge it once its checks pass`, true)
      }
      const whole = yield* api([`${path}/stacks/${stack.number}`])
      if (Result.isFailure(whole)) return done(`couldn't read #${number}'s stack on GitHub (#${stack.number}): ${whole.failure}`, true)
      const prs = Option.getOrUndefined(Schema.decodeUnknownOption(Stack)(whole.success))?.pull_requests ?? []
      const at = prs.findIndex((p) => String(p.number) === number)
      const openBelow = prs.slice(0, Math.max(at, 0)).filter((p) => p.merged_at === null || p.merged_at === undefined)
      if (openBelow.length > 0) {
        const one = openBelow.length === 1
        return done(
          `${openBelow.map((p) => `#${String(p.number)}`).join(", ")}, below #${number} in its stack on GitHub, ${one ? "isn't" : "aren't"} merged yet, and GitHub would merge ${one ? "it" : "them"} with it: merge ${one ? "that" : "those"} first`,
          true,
        )
      }
      const method = typeof a["method"] === "string" ? a["method"] : "merge"
      const sent = yield* api(["-X", "PUT", `${path}/pulls/${number}/merge-async`, "-f", `merge_method=${method}`])
      if (Result.isFailure(sent)) return done(`GitHub didn't take the merge of #${number} (in a stack there, #${stack.number}): ${sent.failure}`, true)
      let res = sent.success
      const uuid = read(res)?.details?.uuid
      const poll = yield* MergePoll
      const deadline = (yield* Clock.currentTimeMillis) + Duration.toMillis(Duration.fromInputUnsafe(poll.for))
      if (typeof uuid === "string") {
        while (read(res)?.status === "pending") {
          if ((yield* Clock.currentTimeMillis) > deadline) {
            return done(`#${number}'s merge (in a stack on GitHub, #${stack.number}) is still pending: look at it again later`, true)
          }
          yield* Effect.sleep(poll.every)
          const now = yield* api([`${path}/pulls/${number}/merge-async/${uuid}`])
          if (Result.isFailure(now)) return done(`couldn't read how #${number}'s merge went: ${now.failure}`, true)
          res = now.success
        }
      }
      const kept = a["delete_branch"] === true ? " Its branch was kept: GitHub retargets the pull requests stacked on it." : ""
      const status = read(res)?.status
      if (status === "merged") return done(`Merged #${number} (in a stack on GitHub, #${stack.number}, with its merge-async API).${kept}`, false)
      if (status === "enqueued") return done(`#${number} (in a stack on GitHub, #${stack.number}) was added to the merge queue.${kept}`, false)
      const message = read(res)?.details?.message
      return done(`GitHub couldn't merge #${number} (in a stack there, #${stack.number}): ${typeof message === "string" ? message : yield* toJson(res)}`, true)
    })

    const run = Effect.fn("Gh.run")(function* (tool: string, a: ToolArgs, r: GhRun): Effect.fn.Return<GhOutput, GhRefused> {
      if (merges(tool, a, yield* toJson(a))) {
        const why = yield* r.mergeGate
        if (why !== null) return { text: why, failed: true }
      }
      const args = tool === "pr_merge" ? yield* resolvePr(a, r) : a
      if (tool === "pr_merge") {
        const stacked = yield* mergeStacked(args, r)
        if (stacked !== null) return stacked
      }
      const c = command(tool, args)
      if (Result.isFailure(c)) return yield* refused(c.failure)
      return yield* exec(c.success, args, r)
    })

    const gh = Effect.fn("Gh.gh")(function* (args: ReadonlyArray<string>, options: GhCallOptions): Effect.fn.Return<GhResult, GhRefused> {
      return yield* Effect.scoped(
        Effect.gen(function* () {
          let env: Record<string, string | undefined> = envWith(GH_FIXED_ENV)
          if (options.account !== null) {
            const a = yield* accountOf(options.account)
            env = { ...env, ...(yield* accountConfig(a, yield* token(a))) }
          }
          env = options.plain === true ? { ...env, ...options.env } : noRepoCommands({ ...env, ...options.env })
          env["GH_REPO"] = options.repo ?? undefined
          const timeout = options.timeout ?? "60 seconds"
          const out = yield* execute(config.ghBin, args, { cwd: options.cwd, env, timeout }).pipe(
            Effect.mapError((e) => refused(`couldn't run gh: ${e.message}`)),
          )
          if (out === "timeout") {
            return yield* refused(`gh ${args.slice(0, 2).join(" ")} timed out after ${Duration.format(Duration.fromInputUnsafe(timeout))}`)
          }
          return { code: out.code, stdout: out.stdout, stderr: out.stderr }
        }),
      )
    })

    const realGh = Effect.fnUntraced(function* () {
      if (config.ghBin.includes("/")) return config.ghBin
      for (const d of config.path.split(":")) {
        if (d === "" || d === shimDir) continue
        const found = yield* fs.stat(`${d}/${config.ghBin}`).pipe(
          Effect.map((info) => info.type === "File"),
          Effect.orElseSucceed(() => false),
        )
        if (found) return `${d}/${config.ghBin}`
      }
      return yield* refused("gh isn't installed")
    })

    const writeShim = Effect.fnUntraced(function* (exe: string) {
      const shim = `${shimDir}/gh`
      const script = shimScript(exe)
      if ((yield* fs.readFileString(shim).pipe(Effect.orElseSucceed(() => null))) === script) return
      const tmp = `${shimDir}/.gh-${yield* random.uuidV4().pipe(Effect.orDie)}`
      yield* Effect.gen(function* () {
        yield* fs.makeDirectory(shimDir, { recursive: true })
        yield* fs.writeFileString(tmp, script)
        yield* fs.chmod(tmp, 0o755)
        yield* fs.rename(tmp, shim)
      }).pipe(Effect.mapError((e) => refused(`couldn't write ${shim}: ${e.message}`)))
    })

    const shellEnv = Effect.fn("Gh.shellEnv")(function* (name: string | null): Effect.fn.Return<Readonly<Record<string, string>>, GhRefused> {
      if (name === null) return {}
      const a = yield* accountOf(name)
      yield* token(a)
      const real = yield* realGh()
      if (config.exe === null) return yield* refused("gh can't be given to the command as the GitHub account: this server wasn't started by bin/huntaway")
      yield* writeShim(config.exe)
      return {
        PATH: [shimDir, ...config.path.split(":").filter((d) => d !== shimDir && d !== "")].join(":"),
        [ACCOUNT_ENV]: accountName(a),
        [GH_BIN_ENV]: real,
        [GH_CONFIG_ROOT_ENV]: configRoot,
      }
    })

    const fetchEnv = Effect.fn("Gh.fetchEnv")(function* (cwd: string, name: string | null, remoteUrl: string) {
      const a = name === null ? null : parseAccount(name)
      const url = remoteUrl.trim()
      if (a === null || !asciiLower(url).startsWith("https://") || urlHost(url) !== a.host) return {}
      const none = withGitConfig({}, [...(yield* headerResets(cwd)), `credential.https://${a.host}.helper=`])
      const elsewhere = checkGitUrls(a, [url])
      if (elsewhere !== null) {
        yield* Effect.logWarning(`a fetch from ${url} as ${accountName(a)} gets no credentials: ${elsewhere}`)
        return none
      }
      const tok = yield* Effect.result(token(a))
      if (Result.isFailure(tok)) {
        yield* Effect.logWarning(`a fetch from ${url} gets no credentials: ${tok.failure.message}`)
        return none
      }
      return { ...withGitConfig({}, [...(yield* headerResets(cwd)), ...gitCredentialConfig(a)]), [GIT_TOKEN_ENV]: tok.success }
    })

    return { run, gh, token, shellEnv, fetchEnv }
  }),
}) {
  static readonly layer = Layer.effect(this, this.make)
}

export type GhShape = (typeof Gh)["Service"]
